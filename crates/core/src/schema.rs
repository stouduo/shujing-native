pub use crate::model::TableMeta;
use crate::model::{es, Backend, ColumnDef, ConnInfo, IndexDef, TableStructure};

/// 外键关系(ER 图数据源)
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FkMeta {
    pub table: String,
    pub column: String,
    pub ref_table: String,
    pub ref_column: String,
}

fn fk_sqlite(conn: &rusqlite::Connection) -> Result<Vec<FkMeta>, String> {
    let tables = schema_sqlite(conn)?;
    let mut out = Vec::new();
    for t in tables {
        if t.kind != "table" {
            continue;
        }
        let sql = format!("PRAGMA foreign_key_list({})", ident(&t.name, false));
        let Ok(mut stmt) = conn.prepare(&sql) else { continue };
        let Ok(mut rows) = stmt.query([]) else { continue };
        while let Ok(Some(row)) = rows.next() {
            // (id, seq, table, from, to, on_update, on_delete, match)
            let ref_table: String = row.get(2).map_err(es)?;
            let column: String = row.get(3).map_err(es)?;
            let ref_column: Option<String> = row.get(4).map_err(es)?;
            out.push(FkMeta {
                table: t.name.clone(),
                column,
                ref_table,
                ref_column: ref_column.unwrap_or_else(|| "id".into()),
            });
        }
    }
    Ok(out)
}

async fn fk_mysql(conn: &mut mysql_async::Conn, database: &str) -> Result<Vec<FkMeta>, String> {
    use mysql_async::prelude::*;
    let sval = |v: Option<&mysql_async::Value>| -> String {
        match v {
            Some(mysql_async::Value::Bytes(b)) => String::from_utf8_lossy(b).into_owned(),
            _ => String::new(),
        }
    };
    let mut result = conn
        .exec_iter(
            "SELECT TABLE_NAME, COLUMN_NAME, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
             FROM information_schema.KEY_COLUMN_USAGE \
             WHERE TABLE_SCHEMA = ? AND REFERENCED_TABLE_NAME IS NOT NULL",
            (database,),
        )
        .await
        .map_err(es)?;
    let mut out = Vec::new();
    result
        .for_each(|row| {
            let v = row.unwrap();
            out.push(FkMeta {
                table: sval(v.get(0)),
                column: sval(v.get(1)),
                ref_table: sval(v.get(2)),
                ref_column: sval(v.get(3)),
            });
        })
        .await
        .map_err(es)?;
    Ok(out)
}

async fn fk_pg(client: &tokio_postgres::Client) -> Result<Vec<FkMeta>, String> {
    use tokio_postgres::SimpleQueryMessage;
    let messages = client
        .simple_query(
            "SELECT tc.table_name, kcu.column_name, ccu.table_name, ccu.column_name \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu \
               ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema \
               AND tc.table_name = kcu.table_name \
             JOIN information_schema.constraint_column_usage ccu \
               ON ccu.constraint_name = tc.constraint_name AND ccu.table_schema = tc.table_schema \
             WHERE tc.constraint_type = 'FOREIGN KEY' AND tc.table_schema = 'public'",
        )
        .await
        .map_err(es)?;
    let mut out = Vec::new();
    for msg in messages {
        if let SimpleQueryMessage::Row(row) = msg {
            if let (Some(t), Some(c), Some(rt), Some(rc)) =
                (row.get(0), row.get(1), row.get(2), row.get(3))
            {
                out.push(FkMeta {
                    table: t.to_string(),
                    column: c.to_string(),
                    ref_table: rt.to_string(),
                    ref_column: rc.to_string(),
                });
            }
        }
    }
    Ok(out)
}

/// 表名来自我们查出的列表,仍做标识符转义防注入
/// 列出服务器上所有数据库
/// MQTT 伪条目显示名(中文 UI 常量在 app 层;core 无 i18n 依赖)
fn ui_kit_noop() -> String {
    "Topics Console".to_string()
}

pub async fn list_databases(backend: &mut Backend, _info: &ConnInfo) -> Result<Vec<String>, String> {
    match backend {
        Backend::Plugin(s) => {
            let r = s
                .call("databases", &serde_json::json!({}))
                .await
                .map_err(|e| e.to_string())?;
            Ok(r.get("databases")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_default())
        }
        Backend::Sqlite(_) | Backend::DuckDB(_) => Ok(vec![]),
        Backend::MySql(mp) => {
            use mysql_async::prelude::*;
            let mut conn = Backend::mysql_conn(mp).await?;
            let mut result = conn
                .query_iter("SELECT SCHEMA_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME NOT IN ('information_schema','mysql','performance_schema','sys') ORDER BY SCHEMA_NAME")
                .await
                .map_err(es)?;
            let mut out = Vec::new();
            result
                .for_each(|row| {
                    let v = row.unwrap();
                    if let Some(mysql_async::Value::Bytes(b)) = v.get(0) {
                        out.push(String::from_utf8_lossy(b).into_owned());
                    }
                })
                .await
                .map_err(es)?;
            Ok(out)
        }
        Backend::Pg(mp) => {
            use tokio_postgres::SimpleQueryMessage;
            let client = Backend::pg_client(mp).await?;
            let messages = client
                .simple_query("SELECT datname FROM pg_database WHERE datallowconn ORDER BY datname")
                .await
                .map_err(es)?;
            let mut out = Vec::new();
            for msg in messages {
                if let SimpleQueryMessage::Row(row) = msg {
                    if let Some(n) = row.get(0) {
                        out.push(n.to_string());
                    }
                }
            }
            Ok(out)
        }
        Backend::Redis(_) => Ok(vec![]),
        #[cfg(feature = "heavy-mw")]
        Backend::Mongo(st) => crate::mongo::list_databases(st).await,
        Backend::ClickHouse(st) => crate::clickhouse::list_databases(st).await,
        #[cfg(feature = "heavy-mw")]
        Backend::Kafka(_) => Ok(vec![]),
        Backend::Rabbit(_) => Ok(vec![]),
        #[cfg(feature = "heavy-mw")]
        Backend::Mqtt(_) => Ok(vec![]),
        Backend::Kv(_) => Ok(vec![]),
        Backend::Mssql(st) => {
            let mut c = Backend::mssql_client(st).await?;
            let rows = c
                .simple_query(
                    "SELECT name FROM sys.databases WHERE name NOT IN ('master','tempdb','model','msdb') ORDER BY name",
                )
                .await
                .map_err(|e| format!("SQL Server: {e}"))?
                .into_first_result()
                .await
                .map_err(|e| format!("SQL Server: {e}"))?;
            Ok(rows
                .iter()
                .filter_map(|r| r.get::<&str, _>(0).map(str::to_string))
                .collect())
        }
    }
}

fn ident(name: &str, mysql: bool) -> String {
    if mysql {
        format!("`{}`", name.replace('`', "``"))
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

/// DuckDB 引擎分离后(批次126),探查 SQL 经插件 query 通道执行;
/// SQL 与解析留在宿主(方言知识不进插件)
async fn duck_rows(
    s: &crate::plugins::DriverSession,
    sql: &str,
    max: usize,
) -> Result<Vec<Vec<Option<String>>>, String> {
    let params = serde_json::json!({ "database": s.database, "sql": sql, "max": max });
    let r = s.call("query", &params).await?;
    Ok(r.get("rows")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .map(|row| {
                    row.as_array()
                        .map(|cells| cells.iter().map(|c| c.as_str().map(str::to_string)).collect())
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default())
}

async fn schema_duckdb(s: &crate::plugins::DriverSession) -> Result<Vec<TableMeta>, String> {
    let rows = duck_rows(
        s,
        "SELECT table_name, CASE table_type WHEN 'BASE TABLE' THEN 'table' WHEN 'VIEW' THEN 'view' ELSE 'table' END FROM information_schema.tables WHERE table_schema = 'main' ORDER BY table_name",
        5000,
    )
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            Some(TableMeta {
                name: r.first()?.clone().unwrap_or_default(),
                kind: r.get(1).cloned().flatten().unwrap_or_else(|| "table".into()),
                owner: None,
            })
        })
        .collect())
}

async fn struct_duckdb(
    s: &crate::plugins::DriverSession,
    table: &str,
) -> Result<TableStructure, String> {
    let mut out = TableStructure::default();
    let tq = format!("'{}'", table.replace('\'', "''"));

    // 字段:information_schema(探针验证过形状)
    let sql = format!(
        "SELECT column_name, data_type, is_nullable, column_default FROM information_schema.columns WHERE table_schema='main' AND table_name={tq} ORDER BY ordinal_position"
    );
    for r in duck_rows(s, &sql, 5000).await? {
        let name = r.first().cloned().flatten().unwrap_or_default();
        let data_type = r.get(1).cloned().flatten().unwrap_or_default();
        let nullable = r.get(2).cloned().flatten().unwrap_or_default();
        let default = r.get(3).cloned().flatten().filter(|d| !d.is_empty());
        out.columns.push(ColumnDef {
            name,
            data_type,
            nullable: nullable == "YES",
            key: String::new(),
            default,
            extra: String::new(),
            comment: String::new(),
        });
    }

    // 主键:duckdb_constraints() 的 constraint_text 形如 "PRIMARY KEY(id)"
    // (constraint_column_names 实测为空串;database_name 是库名不是空串,不过滤)
    let sql = format!(
        "SELECT constraint_text FROM duckdb_constraints() WHERE schema_name='main' AND table_name={tq} AND constraint_type='PRIMARY KEY'"
    );
    for r in duck_rows(s, &sql, 100).await? {
        let text = r.first().cloned().flatten().unwrap_or_default();
        // 括号里的列名清单(id / a, b;可能带引注)
        let inner = text
            .split_once('(')
            .map(|(_, tail)| tail.trim_end_matches(')'))
            .unwrap_or("");
        let cols: Vec<String> = inner
            .split(',')
            .map(|x| {
                x.trim()
                    .chars()
                    .filter(|c| !matches!(c, '"' | '[' | ']' | '`'))
                    .collect::<String>()
                    .trim()
                    .to_string()
            })
            .filter(|x| !x.is_empty())
            .collect();
        for c in &cols {
            if let Some(col) = out.columns.iter_mut().find(|x| &x.name == c) {
                col.key = "PRI".into();
                col.extra = "PRIMARY KEY".into();
            }
        }
    }

    // 索引:duckdb_indexes()(主键索引不重复列)
    let sql = format!(
        "SELECT index_name, is_unique, expressions FROM duckdb_indexes() WHERE schema_name='main' AND table_name={tq}"
    );
    for r in duck_rows(s, &sql, 1000).await? {
        let name = r.first().cloned().flatten().unwrap_or_default();
        let unique = r.get(1).cloned().flatten().as_deref() == Some("true");
        let exprs = r.get(2).cloned().flatten().unwrap_or_default();
        if !name.is_empty() {
            out.indexes.push(IndexDef { name, columns: exprs, unique });
        }
    }

    // DDL:duckdb_tables() 的 sql 列
    let sql = format!(
        "SELECT sql FROM duckdb_tables() WHERE schema_name='main' AND table_name={tq}"
    );
    if let Some(r) = duck_rows(s, &sql, 10).await?.into_iter().next() {
        out.ddl = r.first().cloned().flatten().unwrap_or_default();
    }
    Ok(out)
}

async fn count_duckdb(s: &crate::plugins::DriverSession, table: &str) -> Result<u64, String> {
    let sql = format!("SELECT COUNT(*) FROM {}", ident(table, false));
    let rows = duck_rows(s, &sql, 10).await?;
    let v = rows
        .first()
        .and_then(|r| r.first())
        .cloned()
        .flatten()
        .unwrap_or_default();
    let n = v.trim().parse::<i64>().unwrap_or(0);
    Ok(n.max(0) as u64)
}

async fn fk_duckdb(s: &crate::plugins::DriverSession) -> Result<Vec<FkMeta>, String> {
    let rows = duck_rows(
        s,
        "SELECT table_name, constraint_text FROM duckdb_constraints() WHERE schema_name='main' AND constraint_type='FOREIGN KEY'",
        1000,
    )
    .await?;
    let mut out = Vec::new();
    for r in rows {
        let table = r.first().cloned().flatten().unwrap_or_default();
        let constraint_text = r.get(1).cloned().flatten().unwrap_or_default();
        // constraint_text 形如 FOREIGN KEY (oid) REFERENCES orders(id)
        let ref_raw = constraint_text
            .split("REFERENCES")
            .nth(1)
            .unwrap_or("")
            .trim()
            .to_string();
        // FOREIGN KEY 后自己的列清单(与 REFERENCES 不同的括号)
        let fk_part = constraint_text.split("REFERENCES").next().unwrap_or("");
        let column = fk_part
            .split_once('(')
            .map(|(_, tail)| tail.trim_end_matches(')'))
            .unwrap_or("")
            .split(',')
            .map(|x| {
                x.trim()
                    .chars()
                    .filter(|c| !matches!(c, '"' | '[' | ']' | '`'))
                    .collect::<String>()
                    .trim()
                    .to_string()
            })
            .find(|x| !x.is_empty())
            .unwrap_or_default();
        if column.is_empty() || ref_raw.is_empty() {
            continue;
        }
        let cleaned: String = ref_raw
            .chars()
            .filter(|c| !matches!(c, '"' | '[' | ']'))
            .collect();
        let (ref_table, ref_column) = match cleaned.split_once('(') {
            Some((t, c)) => (
                t.trim().to_string(),
                c.trim_end_matches(')').trim().to_string(),
            ),
            None => (cleaned.trim().to_string(), "id".into()),
        };
        if ref_table.is_empty() {
            continue;
        }
        out.push(FkMeta { table, column, ref_table, ref_column });
    }
    Ok(out)
}
fn schema_sqlite(conn: &rusqlite::Connection) -> Result<Vec<TableMeta>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT name, type, CASE type WHEN 'trigger' THEN tbl_name ELSE NULL END \
             FROM sqlite_master \
             WHERE type IN ('table','view','trigger') AND name NOT LIKE 'sqlite_%' \
             ORDER BY name",
        )
        .map_err(es)?;
    let mut rows = stmt.query([]).map_err(es)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(es)? {
        let name: String = row.get(0).map_err(es)?;
        let kind: String = row.get(1).map_err(es)?;
        let owner: Option<String> = row.get(2).map_err(es)?;
        out.push(TableMeta { name, kind, owner });
    }
    Ok(out)
}

async fn schema_mysql(conn: &mut mysql_async::Conn, database: &str) -> Result<Vec<TableMeta>, String> {
    use mysql_async::prelude::*;
    let mut result = conn
        .exec_iter(
            "SELECT TABLE_NAME, IF(TABLE_TYPE = 'VIEW', 'view', 'table') AS kind \
             FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
            (database,),
        )
        .await
        .map_err(es)?;
    let mut out = Vec::new();
    result
        .for_each(|row| {
            let vals = row.unwrap();
            let get = |i: usize| {
                vals.get(i).and_then(|v| match v {
                    mysql_async::Value::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
                    _ => None,
                })
            };
            if let (Some(name), Some(kind)) = (get(0), get(1)) {
                out.push(TableMeta { name, kind, owner: None });
            }
        })
        .await
        .map_err(es)?;

    // 触发器与函数/过程
    let mut result = conn
        .exec_iter(
            "SELECT TRIGGER_NAME, 'trigger' FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = ? \
             UNION ALL \
             SELECT ROUTINE_NAME, LOWER(ROUTINE_TYPE) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ?",
            (database, database),
        )
        .await
        .map_err(es)?;
    result
        .for_each(|row| {
            let vals = row.unwrap();
            let get = |i: usize| {
                vals.get(i).and_then(|v| match v {
                    mysql_async::Value::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
                    _ => None,
                })
            };
            if let (Some(name), Some(kind)) = (get(0), get(1)) {
                out.push(TableMeta { name, kind, owner: None });
            }
        })
        .await
        .map_err(es)?;
    Ok(out)
}

async fn schema_pg(client: &tokio_postgres::Client) -> Result<Vec<TableMeta>, String> {
    use tokio_postgres::SimpleQueryMessage;
    let messages = client
        .simple_query(
            "SELECT c.relname, CASE c.relkind WHEN 'r' THEN 'table' ELSE 'view' END AS kind, \
                    CAST(NULL AS text) \
             FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = 'public' AND c.relkind IN ('r','v','m') \
             UNION ALL \
             SELECT t.tgname, 'trigger', c.relname FROM pg_trigger t \
             JOIN pg_class c ON c.oid = t.tgrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = 'public' AND NOT t.tgisinternal \
             UNION ALL \
             SELECT p.proname, 'function', CAST(NULL AS text) FROM pg_proc p \
             JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = 'public' \
             ORDER BY 1",
        )
        .await
        .map_err(es)?;
    let mut out = Vec::new();
    for msg in messages {
        if let SimpleQueryMessage::Row(row) = msg {
            if let (Some(name), Some(kind)) = (row.get(0), row.get(1)) {
                out.push(TableMeta {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    owner: row.get(2).map(str::to_string),
                });
            }
        }
    }
    Ok(out)
}

// ── 表结构 ──────────────────────────────────────────────

fn struct_sqlite(conn: &rusqlite::Connection, table: &str) -> Result<TableStructure, String> {
    let mut out = TableStructure::default();

    // 字段
    let sql = format!("PRAGMA table_info({})", ident(table, false));
    let mut stmt = conn.prepare(&sql).map_err(es)?;
    let mut rows = stmt.query([]).map_err(es)?;
    while let Some(row) = rows.next().map_err(es)? {
        let name: String = row.get(1).map_err(es)?;
        let data_type: String = row.get(2).map_err(es)?;
        let not_null: i64 = row.get(3).map_err(es)?;
        let default: Option<String> = row.get(4).map_err(es)?;
        let pk: i64 = row.get(5).map_err(es)?;
        out.columns.push(ColumnDef {
            name,
            data_type,
            nullable: not_null == 0,
            key: if pk > 0 { "PRI".into() } else { String::new() },
            default,
            extra: if pk > 0 { "PRIMARY KEY".into() } else { String::new() },
            comment: String::new(),
        });
    }
    drop(rows);
    drop(stmt);

    // 索引
    let sql = format!("PRAGMA index_list({})", ident(table, false));
    if let Ok(mut stmt) = conn.prepare(&sql) {
        if let Ok(mut rows) = stmt.query([]) {
            while let Ok(Some(row)) = rows.next() {
                let name: String = row.get(1).map_err(es)?;
                let unique: i64 = row.get(2).map_err(es)?;
                let mut cols = Vec::new();
                let isql = format!("PRAGMA index_info({})", ident(&name, false));
                if let Ok(mut istmt) = conn.prepare(&isql) {
                    if let Ok(mut irows) = istmt.query([]) {
                        while let Ok(Some(irow)) = irows.next() {
                            if let Ok(Some(c)) = irow.get::<_, Option<String>>(2) {
                                cols.push(c);
                            }
                        }
                    }
                }
                out.indexes.push(IndexDef {
                    name,
                    columns: cols.join(", "),
                    unique: unique == 1,
                });
            }
        }
    }

    // DDL
    let ddl: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = ?1",
            [table],
            |r| r.get(0),
        )
        .map_err(es)?;
    out.ddl = ddl.unwrap_or_default();
    Ok(out)
}

async fn struct_mysql(
    conn: &mut mysql_async::Conn,
    database: &str,
    table: &str,
) -> Result<TableStructure, String> {
    use mysql_async::prelude::*;
    let mut out = TableStructure::default();

    let sval = |v: Option<&mysql_async::Value>| -> String {
        match v {
            Some(mysql_async::Value::Bytes(b)) => String::from_utf8_lossy(b).into_owned(),
            Some(mysql_async::Value::NULL) | None => String::new(),
            Some(other) => crate::exec::fmt_mysql_value(other).unwrap_or_default(),
        }
    };

    let mut result = conn
        .exec_iter(
            "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY, COLUMN_DEFAULT, EXTRA, COLUMN_COMMENT \
             FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION",
            (database, table),
        )
        .await
        .map_err(es)?;
    result
        .for_each(|row| {
            let v = row.unwrap();
            out.columns.push(ColumnDef {
                name: sval(v.get(0)),
                data_type: sval(v.get(1)),
                nullable: sval(v.get(2)) == "YES",
                key: sval(v.get(3)),
                default: match v.get(4) {
                    Some(mysql_async::Value::NULL) | None => None,
                    Some(_) => Some(sval(v.get(4))),
                },
                extra: sval(v.get(5)),
                comment: sval(v.get(6)),
            });
        })
        .await
        .map_err(es)?;

    let mut result = conn
        .exec_iter(
            "SELECT INDEX_NAME, NON_UNIQUE, GROUP_CONCAT(COLUMN_NAME ORDER BY SEQ_IN_INDEX SEPARATOR ', ') \
             FROM information_schema.STATISTICS \
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? GROUP BY INDEX_NAME, NON_UNIQUE",
            (database, table),
        )
        .await
        .map_err(es)?;
    result
        .for_each(|row| {
            let v = row.unwrap();
            out.indexes.push(IndexDef {
                name: sval(v.get(0)),
                columns: sval(v.get(2)),
                unique: sval(v.get(1)) == "0",
            });
        })
        .await
        .map_err(es)?;

    // 带库限定:会话默认库可能不是目标库(多库连接),裸表名会 1146 表不存在
    let qualified = format!("{}.{}", ident(database, true), ident(table, true));
    let mut result = conn
        .query_iter(format!("SHOW CREATE TABLE {qualified}"))
        .await
        .map_err(es)?;
    result
        .for_each(|row| {
            if out.ddl.is_empty() {
                let v = row.unwrap();
                if let Some(d) = v.get(1) {
                    out.ddl = sval(Some(d));
                }
            }
        })
        .await
        .map_err(es)?;
    // 视图的 SHOW CREATE VIEW 定义体是一整行 SELECT(服务器不排版),把
    // AS 后的体格式化;普通表的 SHOW CREATE TABLE 本身多行,原样通过
    out.ddl = crate::sql_format::format_view_ddl(&out.ddl);
    Ok(out)
}

async fn struct_pg(client: &tokio_postgres::Client, table: &str) -> Result<TableStructure, String> {
    use tokio_postgres::SimpleQueryMessage;
    let mut out = TableStructure::default();
    let mut is_matview = false;
    let qualified = format!("public.{}", ident(table, false));

    // 字段 + 注释:改用 pg_attribute + format_type——精度/长度天然完整(numeric(10,2)/
    // varchar(255)),且物化视图(information_schema.columns 不含)也有列可查;
    // namespace 限定防跨 schema 同名表翻倍;attnum 对齐注释(DROP COLUMN 后不错位)
    let sql = format!(
        "SELECT a.attname, format_type(a.atttypid, a.atttypmod), a.attnotnull, \
                pg_get_expr(d.adbin, d.adrelid), \
                col_description(a.attrelid, a.attnum), c.relkind \
         FROM pg_catalog.pg_attribute a \
         JOIN pg_catalog.pg_class c ON c.oid = a.attrelid \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         WHERE n.nspname = 'public' AND c.relname = {q} \
           AND a.attnum > 0 AND NOT a.attisdropped \
         ORDER BY a.attnum",
        q = format!("'{}'", table.replace('\'', "''"))
    );
    for msg in client.simple_query(&sql).await.map_err(es)? {
        if let SimpleQueryMessage::Row(row) = msg {
            let data_type = row.get(1).unwrap_or_default().to_string();
            is_matview = row.get(5) == Some("m");
            out.columns.push(ColumnDef {
                name: row.get(0).unwrap_or_default().to_string(),
                // format_type 已含完整精度,无需再拼
                data_type,
                nullable: row.get(2) != Some("t"),
                key: String::new(),
                default: row.get(3).map(str::to_string),
                extra: String::new(),
                comment: row.get(4).map(str::to_string).unwrap_or_default(),
            });
        }
    }

    // 主键
    let sql = format!(
        "SELECT a.attname FROM pg_index i \
         JOIN pg_class t ON t.oid = i.indrelid \
         JOIN pg_namespace n ON n.oid = t.relnamespace AND n.nspname = 'public' \
         JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY(i.indkey) \
         WHERE i.indisprimary AND t.relname = {q}",
        q = format!("'{}'", table.replace('\'', "''"))
    );
    for msg in client.simple_query(&sql).await.map_err(es)? {
        if let SimpleQueryMessage::Row(row) = msg {
            if let Some(name) = row.get(0) {
                if let Some(c) = out.columns.iter_mut().find(|c| c.name == name) {
                    c.key = "PRI".into();
                }
            }
        }
    }

    // 索引
    let sql = format!(
        "SELECT indexname, indexdef FROM pg_indexes WHERE schemaname = 'public' AND tablename = {q}",
        q = format!("'{}'", table.replace('\'', "''"))
    );
    for msg in client.simple_query(&sql).await.map_err(es)? {
        if let SimpleQueryMessage::Row(row) = msg {
            let def = row.get(1).unwrap_or_default().to_string();
            let cols_start = def.find('(').map(|i| i + 1).unwrap_or(def.len());
            let cols_end = def.rfind(')').unwrap_or(def.len());
            out.indexes.push(IndexDef {
                name: row.get(0).unwrap_or_default().to_string(),
                columns: def[cols_start..cols_end].to_string(),
                unique: def.contains("UNIQUE"),
            });
        }
    }

    // DDL:pg 无 SHOW CREATE,由列/主键/索引拼装
    let _ = qualified;
    let qi = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let mut lines: Vec<String> = out
        .columns
        .iter()
        .map(|c| {
            let mut seg = format!("  {} {}", qi(&c.name), c.data_type);
            if !c.nullable {
                seg.push_str(" NOT NULL");
            }
            if let Some(d) = &c.default {
                if !d.is_empty() {
                    seg.push_str(&format!(" DEFAULT {d}"));
                }
            }
            if !c.comment.is_empty() {
                seg.push_str(&format!(" -- {}", c.comment));
            }
            seg
        })
        .collect();
    let pks: Vec<String> = out
        .columns
        .iter()
        .filter(|c| c.key == "PRI")
        .map(|c| qi(&c.name))
        .collect();
    if !pks.is_empty() {
        lines.push(format!("  PRIMARY KEY ({})", pks.join(", ")));
    }
    let head = if is_matview { "CREATE MATERIALIZED VIEW" } else { "CREATE TABLE" };
    out.ddl = i18n::tf!(
        "-- Assembled from column metadata (Postgres has no SHOW CREATE TABLE)
{} {} (
{}
);", "-- 由列信息拼装(pg 无 SHOW CREATE TABLE)\n{} {} (\n{}\n);",
        head,
        qi(table),
        lines.join(",\n")
    );
    for idx in &out.indexes {
        if idx.name.eq_ignore_ascii_case("primary") || idx.name.starts_with("pg_") {
            continue;
        }
        out.ddl.push_str(&format!(
            "\nCREATE {}INDEX {} ON {} ({});",
            if idx.unique { "UNIQUE " } else { "" },
            qi(&idx.name),
            qi(table),
            idx.columns
        ));
    }
    Ok(out)
}

fn count_sqlite(conn: &rusqlite::Connection, table: &str) -> Result<u64, String> {
    conn.query_row(
        &format!("SELECT COUNT(*) FROM {}", ident(table, false)),
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n as u64)
    .map_err(es)
}

async fn count_mysql(conn: &mut mysql_async::Conn, table: &str) -> Result<u64, String> {
    use mysql_async::prelude::*;
    let mut result = conn
        .query_iter(format!("SELECT COUNT(*) FROM {}", ident(table, true)))
        .await
        .map_err(es)?;
    let mut n: u64 = 0;
    result
        .for_each(|row| {
            if n == 0 {
                if let Some(v) = row.unwrap().first() {
                    n = crate::exec::fmt_mysql_value(v)
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                }
            }
        })
        .await
        .map_err(es)?;
    Ok(n)
}

async fn count_pg(client: &tokio_postgres::Client, table: &str) -> Result<u64, String> {
    let row = client
        .query_one(
            &format!("SELECT COUNT(*) FROM public.{}", ident(table, false)),
            &[],
        )
        .await
        .map_err(|e| e.to_string())?;
    let n: i64 = row.try_get(0).map_err(|e| e.to_string())?;
    Ok(n as u64)
}

/// 提取触发器/函数/过程的 DDL
pub async fn object_ddl(
    backend: &mut Backend,
    info: &ConnInfo,
    database: Option<&str>,
    kind: &str,
    name: &str,
) -> Result<String, String> {
    object_ddl_ex(backend, info, database, kind, name, false).await
}

/// `with_db`:DDL 里的表名带库名限定(备份文件回灌到别的库时用);
/// 目前只有 SQL Server 的拼装 DDL 需要区分,其余方言的服务器原文自带限定
pub async fn object_ddl_ex(
    backend: &mut Backend,
    info: &ConnInfo,
    database: Option<&str>,
    kind: &str,
    name: &str,
    with_db: bool,
) -> Result<String, String> {
    let mysql = info.db_type == crate::model::DbType::MySql;
    // MySQL 对象限定库名:会话默认库可能与对象所在库不一致
    let qualified = |n: &str| -> String {
        if mysql {
            let db = database
                .map(str::to_string)
                .or_else(|| info.database.clone())
                .unwrap_or_default();
            if db.is_empty() {
                ident(n, true)
            } else {
                format!("{}.{}", ident(&db, true), ident(n, true))
            }
        } else {
            ident(n, false)
        }
    };
    // SQL Server:视图/模块取 OBJECT_DEFINITION 原文,表走元数据拼装(与结构页同一份)
    if let Backend::Mssql(st) = backend {
        return crate::mssql::object_ddl_ex(st, database, name, with_db).await;
    }
    let sql = match (&info.db_type, kind) {
        (crate::model::DbType::Mongo, _)
        | (crate::model::DbType::Mssql, _) // 上面已提前返回,补全穷尽
        | (crate::model::DbType::Plugin, _)
        | (crate::model::DbType::Kafka, _)
        | (crate::model::DbType::Rabbit, _)
        | (crate::model::DbType::Mqtt, _)
        | (crate::model::DbType::Nacos, _)
        | (crate::model::DbType::Consul, _)
        | (crate::model::DbType::Etcd, _) => String::new(),
        // ClickHouse:SHOW CREATE TABLE 对表/视图/物化视图都给完整语句。库名优先取
        // 参数,没有再退连接默认库;结果列名 statement 落到下面"取最后一列"
        (crate::model::DbType::ClickHouse, _) => {
            let db = database
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(info.database.as_deref().map(str::trim))
                .filter(|s| !s.is_empty())
                .ok_or_else(|| i18n::t!("No database specified", "未指定数据库"))?;
            format!(
                "SHOW CREATE TABLE {}.{}",
                crate::clickhouse::ch_ident(db),
                crate::clickhouse::ch_ident(name)
            )
        }
        (crate::model::DbType::Sqlite, _) => format!(
            "SELECT sql FROM sqlite_master WHERE name = {}",
            format!("'{}'", name.replace('\'', "''"))
        ),
        (crate::model::DbType::DuckDB, _) => format!(
            "SELECT sql FROM duckdb_tables() WHERE table_name = {} AND schema_name = 'main'",
            format!("'{}'", name.replace('\'', "''"))
        ),
        // MySQL:带库限定,避免会话默认库与对象所在库不一致时找不到
        (crate::model::DbType::MySql, "trigger") => {
            format!("SHOW CREATE TRIGGER {}", qualified(name))
        }
        (crate::model::DbType::MySql, "procedure") => {
            format!("SHOW CREATE PROCEDURE {}", qualified(name))
        }
        (crate::model::DbType::MySql, _) => {
            format!("SHOW CREATE FUNCTION {}", qualified(name))
        }
        (crate::model::DbType::Redis, _) => return Err(i18n::t!("Redis does not support this operation", "Redis 不支持该操作").into()),
        (crate::model::DbType::Postgres, "trigger") => format!(
            "SELECT pg_get_triggerdef(t.oid) FROM pg_trigger t \
             JOIN pg_class c ON c.oid = t.tgrelid WHERE t.tgname = {}",
            format!("'{}'", name.replace('\'', "''"))
        ),
        (crate::model::DbType::Postgres, _) => format!(
            "SELECT pg_get_functiondef(p.oid) FROM pg_proc p \
             JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = 'public' AND p.proname = {} LIMIT 1",
            format!("'{}'", name.replace('\'', "''"))
        ),
    };
    let _ = mysql;
    let r = backend.run_one(&sql, 2).await?;
    if r.rows.is_empty() {
        return Err(i18n::tf!("{kind} {name} does not exist", "{kind} {name} 不存在"));
    }
    // SHOW CREATE XXX 的定义列名各异(Create Trigger / Create Procedure / Create Function),
    // 统一取行中列名含 "create" 的第一列;sqlite 为 sql 列
    let idx = r
        .columns
        .iter()
        .position(|c| c.to_ascii_lowercase().contains("create") || c.eq_ignore_ascii_case("sql"))
        .unwrap_or(r.columns.len().saturating_sub(1));
    Ok(r.rows[0].get(idx).cloned().unwrap_or_default().unwrap_or_default())
}

impl Backend {
    pub async fn list_tables(&mut self, info: &crate::model::ConnInfo) -> Result<Vec<TableMeta>, String> {
        self.list_tables_in(info, info.database.as_deref()).await
    }

    pub async fn list_tables_in(&mut self, _info: &crate::model::ConnInfo, database: Option<&str>) -> Result<Vec<TableMeta>, String> {
        match self {
            Backend::Plugin(s) => {
                let r = s
                    .call("tables", &serde_json::json!({ "database": s.database }))
                    .await
                    .map_err(|e| e.to_string())?;
                let tables: Vec<TableMeta> = r
                    .get("tables")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|t| {
                                let name = t.get("name")?.as_str()?.to_string();
                                let kind = t
                                    .get("kind")
                                    .and_then(|k| k.as_str())
                                    .unwrap_or("table")
                                    .to_string();
                                Some(TableMeta {
                                    name,
                                    kind,
                                    owner: None,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(tables)
            }
            Backend::Sqlite(conn) => schema_sqlite(conn),
            Backend::DuckDB(s) => schema_duckdb(s).await,
            Backend::MySql(mp) => {
                let mut conn = Backend::mysql_conn(mp).await?;
                let db = database.map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| i18n::t!("No database specified", "未指定数据库").to_string())?;
                schema_mysql(&mut conn, db).await
            }
            Backend::Pg(mp) => {
                let client = Backend::pg_client(mp).await?;
                schema_pg(&client).await
            }
            Backend::Redis(_) => crate::redis_ops::databases(self).await.map(|dbs| {
                dbs.into_iter()
                    .map(|(idx, keys)| TableMeta {
                        name: format!("db{idx}"),
                        kind: format!("redis-db:{idx}:{keys}"),
                        owner: None,
                    })
                    .collect()
            }),
            #[cfg(feature = "heavy-mw")]
            Backend::Mongo(st) => {
                let cur_db = st.cur_db.try_lock().ok().and_then(|g| g.clone());
                let db = database
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .map(str::to_string)
                    .or(cur_db.filter(|d| !d.trim().is_empty()));
                Ok(crate::mongo::list_collections(st, db.as_deref())
                    .await?
                    .into_iter()
                    .map(|name| TableMeta { name, kind: "table".into(), owner: None })
                    .collect())
            }

            Backend::ClickHouse(st) => {
                let db = database
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| i18n::t!("No database specified", "未指定数据库").to_string())?;
                crate::clickhouse::list_tables(st, db).await
            }
            #[cfg(feature = "heavy-mw")]
            Backend::Kafka(st) => {
                // 单个伪条目:点击打开 Kafka 控制台(topic 浏览在 tab 内,树过滤 kind=="table"
                // 不认识 kafka-console 前缀会滤掉——sidebar 三处过滤条件同步放行)
                let topics = crate::kafka::list_topics(st).await?;
                Ok(vec![crate::model::TableMeta {
                    name: format!("Topics ({})", topics.len()),
                    kind: format!("kafka-console:{}", topics.len()),
                    owner: None,
                }])
            }
            Backend::Rabbit(st) => {
                let o = crate::rabbit::overview(st).await?;
                Ok(vec![crate::model::TableMeta {
                    name: format!("Queues ({})", o.queue_count),
                    kind: format!("rabbit-console:{}", o.queue_count),
                    owner: None,
                }])
            }
            #[cfg(feature = "heavy-mw")]
            Backend::Mqtt(_) => {
                // MQTT 无主题枚举语义:伪条目进控制台(浏览=订阅 # 采样)
                Ok(vec![crate::model::TableMeta {
                    name: ui_kit_noop(),
                    kind: "mqtt-console".into(),
                    owner: None,
                }])
            }
            Backend::Kv(st) => {
                let entries = crate::kv::list(st, "").await?;
                Ok(vec![crate::model::TableMeta {
                    name: format!("Keys ({})", entries.len()),
                    kind: format!("kv-console:{}", entries.len()),
                    owner: None,
                }])
            }
            Backend::Mssql(st) => {
                let db = database
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| i18n::t!("No database specified", "未指定数据库").to_string())?;
                let mut c = Backend::mssql_client(st).await?;
                let sql = format!(
                    "SELECT name, CASE WHEN type='U' THEN 'table' ELSE 'view' END AS kind FROM {}.sys.objects WHERE type IN ('U','V') ORDER BY name",
                    crate::edits::quote(db, false)
                );
                let rows = c
                    .simple_query(&sql)
                    .await
                    .map_err(|e| format!("SQL Server: {e}"))?
                    .into_first_result()
                    .await
                    .map_err(|e| format!("SQL Server: {e}"))?;
                Ok(rows
                    .iter()
                    .map(|r| TableMeta {
                        name: r.get::<&str, _>(0).unwrap_or_default().to_string(),
                        kind: r.get::<&str, _>(1).unwrap_or("table").to_string(),
                        owner: None,
                    })
                    .collect())
            }
        }
    }

/// 解析 MySQL 目标库:显式指定的 > 连接配置的 > 当前会话 USE 的(SELECT DATABASE())
async fn resolve_mysql_db(
    conn: &mut mysql_async::Conn,
    info: &ConnInfo,
    explicit: Option<&str>,
) -> Result<String, String> {
    use mysql_async::prelude::*;
    if let Some(d) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(d.to_string());
    }
    if let Some(d) = info.database.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(d.to_string());
    }
    let mut result = conn
        .query_iter("SELECT DATABASE()")
        .await
        .map_err(es)?;
    let mut cur: Option<String> = None;
    result
        .for_each(|row| {
            if cur.is_none() {
                if let Some(mysql_async::Value::Bytes(b)) = row.unwrap().first() {
                    let s = String::from_utf8_lossy(b).into_owned();
                    if !s.is_empty() {
                        cur = Some(s);
                    }
                }
            }
        })
        .await
        .map_err(es)?;
    cur.ok_or_else(|| i18n::t!("The connection has no database; pick one in the sidebar first", "连接未指定数据库,请先在左侧选择要操作的库").to_string())
}

    pub async fn get_table_structure(
        &mut self,
        info: &ConnInfo,
        table: &str,
        database: Option<&str>,
    ) -> Result<TableStructure, String> {
        match self {
            Backend::Plugin(s) => {
                let r = s
                    .call(
                        "structure",
                        &serde_json::json!({ "database": s.database, "table": table }),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                let columns: Vec<crate::model::ColumnDef> = r
                    .get("columns")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|c| {
                                let name = c.get("name")?.as_str()?.to_string();
                                Some(crate::model::ColumnDef {
                                    name,
                                    data_type: c
                                        .get("type")
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                    nullable: c.get("nullable").and_then(|x| x.as_bool()).unwrap_or(true),
                                    key: if c.get("pk").and_then(|x| x.as_bool()).unwrap_or(false) {
                                        "PRI".to_string()
                                    } else {
                                        String::new()
                                    },
                                    default: c.get("default").and_then(|x| x.as_str()).map(str::to_string),
                                    extra: String::new(),
                                    comment: c
                                        .get("comment")
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                return Ok(crate::model::TableStructure {
                    columns,
                    indexes: vec![],
                    ddl: String::new(),
                });
            }
            Backend::Sqlite(conn) => struct_sqlite(conn, table),
            Backend::DuckDB(s) => struct_duckdb(s, table).await,
            Backend::MySql(mp) => {
                let mut conn = Backend::mysql_conn(mp).await?;
                // 显式 database 最高优先:多库连接下表可能不在连接配置的默认库
                let db = Self::resolve_mysql_db(&mut conn, info, database).await?;
                struct_mysql(&mut conn, &db, table).await
            }
            Backend::Pg(mp) => {
                let client = Backend::pg_client(mp).await?;
                struct_pg(&client, table).await
            }
            #[cfg(feature = "heavy-mw")]
            Backend::Mongo(st) => {
                let cur_db = st.cur_db.try_lock().ok().and_then(|g| g.clone());
                let db = database
                    .filter(|d| !d.trim().is_empty())
                    .or(cur_db.as_deref());
                crate::mongo::structure(st, db, table).await
            }
            Backend::Mssql(st) => crate::mssql::structure(st, database, table).await,
            Backend::ClickHouse(st) => crate::clickhouse::structure(st, database, table).await,
            // 中间件族无表结构语义(能力位 schema=false)
            Backend::Redis(_)
            | Backend::Rabbit(_)
            | Backend::Kv(_) => Err(i18n::t!("This data source has no schema", "该数据源无表结构").into()),
            #[cfg(feature = "heavy-mw")]
            Backend::Kafka(_) | Backend::Mqtt(_) => Err(i18n::t!("This data source has no schema", "该数据源无表结构").into()),
        }
    }

    pub async fn count_rows(&mut self, table: &str) -> Result<u64, String> {
        match self {
            Backend::Plugin(s) => {
                let r = s
                    .call("count", &serde_json::json!({ "database": s.database, "table": table }))
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(r.get("count").and_then(|v| v.as_u64()).unwrap_or(0))
            }
            Backend::Sqlite(conn) => count_sqlite(conn, table),
            Backend::DuckDB(s) => count_duckdb(s, table).await,
            Backend::MySql(mp) => {
                let mut conn = Backend::mysql_conn(mp).await?;
                count_mysql(&mut conn, table).await
            }
            Backend::Pg(mp) => {
                let client = Backend::pg_client(mp).await?;
                count_pg(&client, table).await
            }
            #[cfg(feature = "heavy-mw")]
            Backend::Mongo(st) => crate::mongo::backend_count(st, table).await,
            Backend::Mssql(st) => crate::mssql::count(st, table).await,
            Backend::ClickHouse(st) => crate::clickhouse::count(st, None, table).await,
            Backend::Redis(_)
            | Backend::Rabbit(_)
            | Backend::Kv(_) => Err(i18n::t!("This data source has no table counts (use the middleware console)", "该数据源无表计数(中间件请用专属控制台)").into()),
            #[cfg(feature = "heavy-mw")]
            Backend::Kafka(_) | Backend::Mqtt(_) => {
                Err(i18n::t!("This data source has no table counts (use the middleware console)", "该数据源无表计数(中间件请用专属控制台)").into())
            }
        }
    }

    pub async fn list_foreign_keys(
        &mut self,
        info: &ConnInfo,
        database: Option<&str>,
    ) -> Result<Vec<FkMeta>, String> {
        match self {
            Backend::Sqlite(conn) => fk_sqlite(conn),
            Backend::DuckDB(s) => fk_duckdb(s).await,
            Backend::MySql(mp) => {
                let mut conn = Backend::mysql_conn(mp).await?;
                let db = Self::resolve_mysql_db(&mut conn, info, database).await?;
                fk_mysql(&mut conn, &db).await
            }
            Backend::Pg(mp) => {
                let client = Backend::pg_client(mp).await?;
                fk_pg(&client).await
            }
            Backend::Redis(_) => Ok(vec![]),
            Backend::Plugin(_) => Ok(vec![]),
            #[cfg(feature = "heavy-mw")]
            Backend::Mongo(_) => Ok(vec![]),
            Backend::Mssql(st) => crate::mssql::foreign_keys(st, database).await,
            Backend::ClickHouse(_) => Ok(vec![]),
            #[cfg(feature = "heavy-mw")]
            Backend::Kafka(_) => Ok(vec![]),
            Backend::Rabbit(_) => Ok(vec![]),
            #[cfg(feature = "heavy-mw")]
            Backend::Mqtt(_) => Ok(vec![]),
            Backend::Kv(_) => Ok(vec![]),
        }
    }
}

