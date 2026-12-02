//! 数据传输:同类型连接间整表迁移(建表[可选先删]+分批 INSERT 流式搬运)。
//! 跨类型传输涉及类型映射,留给后续版本。

use crate::model::{Backend, DbType};
use crate::Service;

/// 按方言引注标识符(dump_quote 的转发;给本文件的序列名用)
fn dump_ident(dialect: crate::edits::Dialect, name: &str) -> String {
    crate::edits::dump_quote(dialect, name)
}

/// 整表传输:返回(搬运行数, 批次数)
pub async fn transfer_table(
    service: &Service,
    src: (&str, Option<&str>, &str),
    dst: (&str, Option<&str>, &str),
    with_data: bool,
    drop_first: bool,
    // 字段映射(源列→目标列);空=同构直插(自动建表)。非空时不自动建表(目标表须已存在)
    col_map: &[(String, String)],
) -> Result<(u64, u64), String> {
    let (sc, sdb, st) = src;
    let (dc, ddb, dt) = dst;
    let infos = service.list_saved_connections();
    let src_info = infos.iter().find(|c| c.id == sc).ok_or(i18n::t!("Source connection not found", "源连接不存在"))?.clone();
    let dst_info = infos.iter().find(|c| c.id == dc).ok_or(i18n::t!("Target connection not found", "目标连接不存在"))?.clone();
    if src_info.db_type != dst_info.db_type {
        return Err(i18n::t!("Only transfers between the same database type are supported (cross-type needs type mapping)", "仅支持相同数据库类型之间的传输(跨类型需要类型映射)").into());
    }
    // 文件库的传输 = 库文件到库文件(不是网络传输),同名文件自传等于自己拷自己
    if matches!(src_info.db_type, DbType::Sqlite | DbType::DuckDB) {
        let same_file = src_info.file_path.as_deref()
            .zip(dst_info.file_path.as_deref())
            .map(|(a, b)| a == b)
            .unwrap_or(false);
        if same_file {
            return Err(i18n::t!("Source and target are the same database file", "源与目标是同一个数据库文件").into());
        }
    }
    // 能力矩阵统一判定(Mongo 走 transfer_collection 文档通道,不经这里)
    if !src_info.db_type.caps().transfer {
        return match src_info.db_type {
            DbType::ClickHouse => {
                Err(i18n::t!("Transfer is not supported for this type yet (export SQL and import instead)", "该类型传输暂不支持(建议导出 SQL + 导入)").into())
            }
            _ => Err(i18n::t!("Middleware data sources do not support SQL transfer", "中间件数据源不支持 SQL 传输").into()),
        };
    }
    service.connect_by_id(sc).await?;
    service.connect_by_id(dc).await?;

    let mysql = dst_info.db_type == DbType::MySql;
    let dialect = crate::edits::Dialect::of(dst_info.db_type);
    let mssql = dialect.is_mssql();
    let dst_full = crate::edits::dump_table_ref(ddb, dt, dialect);
    let mapped = !col_map.is_empty();

    // DuckDB 的自增是序列引用(DEFAULT nextval('seq')),建表原文复制到另一个
    // 文件后序列不跟着走——先把源库的序列建到目标(START 取 last_value+1,
    // 续号不冲突);SQLite 的 AUTOINCREMENT 是 rowid 别名,无独立对象不用管
    if dst_info.db_type == DbType::DuckDB {
        let seq_sql = "SELECT sequence_name, last_value FROM duckdb_sequences() WHERE database_name = current_database()";
        let rs = service.run_sql_db(sc, seq_sql.to_string(), Some(500), sdb).await?;
        if let Some(r) = rs.first() {
            for row in &r.rows {
                let name = row.first().cloned().flatten().unwrap_or_default();
                let last = row.get(1).cloned().flatten().unwrap_or_default();
                if name.is_empty() {
                    continue;
                }
                let start = last.parse::<i64>().map(|v| v + 1).unwrap_or(1);
                let _ = service.run_sql_db(
                    dc,
                    format!("CREATE SEQUENCE IF NOT EXISTS {} START {start}", dump_ident(dialect, &name)),
                    None,
                    ddb,
                )
                .await;
            }
        }
    }

    // 1) 建表:同构模式自动建;映射模式目标表须已存在(跳过建表/先删)
    let st_struct = service.get_table_structure(sc, st, sdb.map(str::to_string)).await?;
    let cols = crate::designer::columns_from_structure(&st_struct);
    // 自增列:与 MySQL 的 extra="auto_increment" 同口径,回填原值要开 IDENTITY_INSERT
    let has_identity = st_struct.columns.iter().any(|c| c.extra == "auto_increment");
    // 建表原文方言:Mssql(OBJECT_DEFINITION 不支持表)/SQLite(sqlite_master.sql)/
    // DuckDB(duckdb_tables().sql)——原文含自增/序列属性,设计器拼装版会丢;
    // 其余方言走设计器拼装
    let ddl_from_source = matches!(dst_info.db_type, DbType::Mssql | DbType::Sqlite | DbType::DuckDB);
    let create_sql = if ddl_from_source {
        // SQL Server 的建表走结构页同一份元数据拼装(含 IDENTITY):与目标建出
        // 的表自增属性一致;设计器拼装版对 Mssql 没有自增
        let src_obj = service
            .get_object_ddl(sc, sdb.map(str::to_string), "table", st)
            .await?;
        if src_obj.trim().is_empty() {
            return Err(i18n::t!("Cannot fetch the source table definition (OBJECT_DEFINITION returned empty)", "取不到源表定义(OBJECT_DEFINITION 返回空)").into());
        }
        src_obj
            .trim()
            .trim_end_matches(';')
            .replace(&crate::edits::dump_quote(dialect, st), &crate::edits::dump_quote(dialect, dt))
    } else {
        let create = crate::designer::designer_sql(dst_info.db_type, true, dt, &cols, &[]);
        create
            .create
            .ok_or(i18n::t!("Cannot generate the CREATE statement (schema incomplete)", "无法生成建表语句(结构不完整)"))?
            .trim_end_matches(';')
            .to_string()
    };

    if mapped {
        // 映射模式:目标表由用户准备;drop_first/建表都跳过(没有可靠的重建语义)
        if with_data {
            // 仅校验目标表存在(取不到结构即报错)
            service
                .get_table_structure(dc, dt, ddb.map(str::to_string))
                .await
                .map_err(|e| i18n::tf!("The target table is unreachable ({e}); mapping mode requires it to exist", "目标表不可达({e});映射模式要求目标表已存在"))?;
        }
    } else {
        // 目标侧可能带库限定:CREATE 生成的表名不带库,统一补。
        // SQL Server 原文是 [schema].[table] 两段式:补库要插在架构前
        // ([db]..[table] 的 "架构取默认" 写法不能用在 CREATE 里)
        let create_stmt = if mssql {
            if ddb.map(str::trim).filter(|s| !s.is_empty()).is_some() {
                // 原文首行形如 CREATE TABLE [dbo].[users] (:取架构段)
                let dq = crate::edits::dump_quote(dialect, ddb.unwrap().trim());
                let qt = crate::edits::dump_quote(dialect, dt);
                // 把 [schema].[table] 整体换成 [db].[schema].[table]
                let two_part = create_sql
                    .split_once("CREATE TABLE ")
                    .and_then(|(_, rest)| {
                        let name = rest.split_whitespace().next()?;
                        name.rsplit_once('.')
                    })
                    .map(|(schema, _)| format!("{schema}.{qt}"));
                match two_part {
                    Some(two) => create_sql.replacen(&two, &format!("{dq}.{two}"), 1),
                    None => create_sql.replacen(&qt, &dst_full, 1),
                }
                .replace(&crate::edits::dump_quote(dialect, st), &crate::edits::dump_quote(dialect, dt))
            } else {
                create_sql
            }
        } else if ddb.map(str::trim).filter(|s| !s.is_empty()).is_some() {
            // 表名出现在 "CREATE TABLE `t`" 或 "CREATE TABLE \"t\"" 首个引注处
            let qt = crate::edits::quote(dt, mysql);
            create_sql.replacen(&qt, &dst_full, 1)
        } else {
            create_sql
        };

        // 2) 先删(可选,破坏性)
        if drop_first {
            service
                .run_sql_db(dc, format!("DROP TABLE IF EXISTS {dst_full}"), None, ddb)
                .await?;
        }
        service.run_sql_db(dc, create_stmt, None, ddb).await?;
    }

    if !with_data {
        return Ok((0, 0));
    }

    // 3) 分批搬运:有主键按主键排序(offset 分页才稳定)
    let pk_cols: Vec<String> = st_struct
        .columns
        .iter()
        .filter(|c| c.key == "PRI")
        .map(|c| c.name.clone())
        .collect();
    let order = (!pk_cols.is_empty()).then(|| {
        let list: Vec<String> = pk_cols
            .iter()
            .map(|c| crate::edits::dump_quote(dialect, c))
            .collect();
        list.join(", ")
    });
    let src_full = crate::edits::dump_table_ref(sdb, st, dialect);
    let src_cols: Vec<String> = st_struct.columns.iter().map(|c| c.name.clone()).collect();
    // 列写入计划:(源值下标, 目标列名)。同构=恒等;映射=按 col_map 配对(未映射跳过)
    let plan: Vec<(usize, String)> = if mapped {
        src_cols
            .iter()
            .enumerate()
            .filter_map(|(i, sc)| {
                col_map
                    .iter()
                    .find(|(s, d)| s == sc && !d.trim().is_empty())
                    .map(|(_, d)| (i, d.trim().to_string()))
            })
            .collect()
    } else {
        src_cols
            .iter()
            .enumerate()
            .map(|(i, c)| (i, c.clone()))
            .collect()
    };
    if mapped && plan.is_empty() {
        return Err(i18n::t!("The field mapping is empty: no target columns to write", "字段映射为空:没有可写入的目标列").into());
    }
    let quoted_cols: Vec<String> = plan
        .iter()
        .map(|(_, d)| crate::edits::dump_quote(dialect, d))
        .collect();

    // SQL Server 自增列:显式回填原值要先开 IDENTITY_INSERT。它是**会话级**
    // 设置,而数镜的连接池轮发连接——ON 和 INSERT 必须同一会话,所以不能分开
    // 执行:把 ON/OFF 用 GO 分批拼进每一批的文本里,一批一次发出(mssql::query
    // 按 GO 切批逐批发送,同一连接)
    let identity_wrap = mssql && has_identity && !mapped;
    let batch = 500;
    let mut offset: u64 = 0;
    let mut total: u64 = 0;
    let mut batches: u64 = 0;
    loop {
        let sql = crate::edits::dump_page_sql(&src_full, order.as_deref(), batch, offset, dialect);
        let rs = service
            .run_sql_db(sc, sql, Some(batch), sdb)
            .await?
            .pop()
            .ok_or(i18n::t!("The source query returned no result", "源查询无结果"))?;
        if rs.rows.is_empty() {
            break;
        }
        // 行 → INSERT(多行 VALUES 一条;NULL 语义保真)
        let mut inserts: Vec<String> = Vec::new();
        for row in &rs.rows {
            let vals: Vec<String> = plan
                .iter()
                .map(|(i, _)| match row.get(*i) {
                    None | Some(None) => "NULL".to_string(),
                    Some(Some(s)) => crate::edits::dump_literal(s, dialect),
                })
                .collect();
            inserts.push(format!(
                "INSERT INTO {dst_full} ({}) VALUES ({})",
                quoted_cols.join(", "),
                vals.join(", ")
            ));
        }
        let _ = &inserts;
        // 逐条执行(多语句拼接在事务外有半提交风险;每批一个隐式事务足够,
        // 传输是幂等可重跑的操作:失败重跑先勾"先删除目标表")。
        // SQL Server + 自增列:本批 INSERT 与 IDENTITY_INSERT 的 ON/OFF 用 GO
        // 拼成一个多批文本一次发出(会话级设置跟着连接走)
        if identity_wrap {
            let mut batch_text = format!("SET IDENTITY_INSERT {dst_full} ON;\nGO\n");
            for stmt in &inserts {
                batch_text.push_str(stmt);
                batch_text.push_str("\nGO\n");
            }
            batch_text.push_str(&format!("SET IDENTITY_INSERT {dst_full} OFF;\nGO\n"));
            service.run_sql_db(dc, batch_text, None, ddb).await?;
        } else {
            for stmt in &inserts {
                service.run_sql_db(dc, stmt.clone(), None, ddb).await?;
            }
        }
        let n = rs.rows.len() as u64;
        total += n;
        batches += 1;
        if (n as usize) < batch {
            break;
        }
        offset += n;
        // 防御:PG LIMIT+OFFSET 深翻页代价高,超过 50 万行停止并提示用导出导入
        if total > 500_000 {
            return Err(i18n::tf!(
                "{total} rows transferred and still not at the end: for very large tables use the \"export SQL + import SQL file\" path", "已传输 {total} 行仍未见底:超大表请用「导出 SQL + SQL 文件导入」路径"
            ));
        }
    }
    // 空表也要保证批次计数语义
    let _ = Backend::session_db; // 引用防 unused(实际逻辑在 impl 内)
    Ok((total, batches.max(if total == 0 { 0 } else { 1 })))
}

#[cfg(test)]
mod file_transfer_tests {
    use crate::model::{ConnInfo, DbType};
    use crate::Service;

    fn file_info(id: &str, path: &str, duckdb: bool) -> ConnInfo {
        ConnInfo {
            id: id.into(),
            name: id.into(),
            db_type: if duckdb { DbType::DuckDB } else { DbType::Sqlite },
            host: None,
            port: None,
            user: None,
            password: None,
            database: None,
            file_path: Some(path.into()),
            color: None,
            read_only: false,
            perm: None,
            group: None,
            plugin: None,
            ssh: None,
        }
    }

    /// 文件库传输闭环:源文件建表灌数据(自增)→ 传输到目标文件 → 数据一致、
    /// 目标表自增属性保住(继续插入不指定 id 成功);同文件自传被拒。
    /// SQLite 与 DuckDB 各跑一遍(建表原文路径 sqlite_master.sql / duckdb_tables().sql)
    #[tokio::test]
    async fn file_db_transfer_roundtrip() {
        for duckdb in [false, true] {
            let dir = std::env::temp_dir().join(format!(
                "shujing_ft_{}_{}",
                if duckdb { "duck" } else { "lite" },
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let ext = if duckdb { "duckdb" } else { "sqlite" };
            let svc = Service::new(&dir);
            let src_path = dir.join(format!("src.{ext}"));
            let dst_path = dir.join(format!("dst.{ext}"));

            // 源库:直连建表灌数据(duckdb 空文件无效,必须由引擎创建)
            if duckdb {
                let seed = duckdb::Connection::open(&src_path).unwrap();
                // DuckDB 的自增是序列引用(独立对象);传输的序列前置段会把它
                // 一并搬到目标库(START 取 last_value+1)
                seed.execute_batch(
                    // DuckDB 自增=序列引用(DEFAULT nextval('seq'),独立对象);
                // GENERATED ... AS IDENTITY 语法 DuckDB 不支持(实测)
                "CREATE SEQUENCE seq_users START 1;
                 CREATE TABLE users (id BIGINT PRIMARY KEY DEFAULT nextval('seq_users'), name VARCHAR);",
                )
                .unwrap();
                seed.execute("INSERT INTO users (name) VALUES (?)", [&"张三"]).unwrap();
                seed.execute("INSERT INTO users (name) VALUES (?)", [&"李四"]).unwrap();
                drop(seed);
            } else {
                let seed = rusqlite::Connection::open(&src_path).unwrap();
                seed.execute_batch(
                    "CREATE TABLE users (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT);",
                )
                .unwrap();
                seed.execute("INSERT INTO users (name) VALUES (?)", ["张三"]).unwrap();
                seed.execute("INSERT INTO users (name) VALUES (?)", ["李四"]).unwrap();
                drop(seed);
            }

            let _ = svc.save_connection(file_info("ft-src", src_path.to_str().unwrap(), duckdb));
            let _ = svc.save_connection(file_info("ft-dst", dst_path.to_str().unwrap(), duckdb));
            // 目标文件先由引擎落成有效库(同款拒绝不存在文件的防护)
            if duckdb {
                duckdb::Connection::open(&dst_path).unwrap().execute_batch("SELECT 1;").unwrap();
            } else {
                std::fs::write(&dst_path, b"").unwrap();
            }
            svc.connect(file_info("ft-src", src_path.to_str().unwrap(), duckdb)).await.unwrap();
            svc.connect(file_info("ft-dst", dst_path.to_str().unwrap(), duckdb)).await.unwrap();

            // 同文件自传被拒
            let same = crate::transfer::transfer_table(
                &svc,
                ("ft-src", None, "users"),
                ("ft-src", None, "users_copy"),
                true,
                true,
                &[],
            )
            .await;
            assert!(same.is_err(), "duckdb={duckdb} 同文件自传应被拒");
            assert!(same.unwrap_err().contains("同一个数据库文件"), "duckdb={duckdb}");

            // 传输
            let (n, _b) = crate::transfer::transfer_table(
                &svc,
                ("ft-src", None, "users"),
                ("ft-dst", None, "users"),
                true,
                true,
                &[],
            )
            .await
            .unwrap_or_else(|e| panic!("duckdb={duckdb} transfer: {e}"));
            assert_eq!(n, 2, "duckdb={duckdb}");

            // 数据一致
            let names: Vec<String> = svc
                .run_sql("ft-dst", "SELECT name FROM users ORDER BY id".into(), None)
                .await
                .unwrap()
                .pop()
                .unwrap()
                .rows
                .iter()
                .map(|r| r[0].clone().unwrap_or_default())
                .collect();
            assert_eq!(names, ["张三", "李四"], "duckdb={duckdb}");

            // 目标表自增保住:继续插入不指定 id 成功且不与已有 id 冲突
            let ins2 = if duckdb {
                let c = duckdb::Connection::open(&dst_path).unwrap();
                c.execute("INSERT INTO users (name) VALUES ('迁移后新行')", []).unwrap()
            } else {
                let c = rusqlite::Connection::open(&dst_path).unwrap();
                c.execute("INSERT INTO users (name) VALUES ('迁移后新行')", []).unwrap()
            };
            let _ = ins2;
            let new_name: String = if duckdb {
                duckdb::Connection::open(&dst_path).unwrap()
                    .query_row("SELECT name FROM users WHERE name='迁移后新行'", [], |r| r.get(0))
                    .unwrap()
            } else {
                rusqlite::Connection::open(&dst_path).unwrap()
                    .query_row("SELECT name FROM users WHERE name='迁移后新行'", [], |r| r.get(0))
                    .unwrap()
            };
            assert_eq!(new_name, "迁移后新行", "duckdb={duckdb}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
