//! SQL Server(tiberius):通用查询/结构/计数。所有方法持有 mssql_client
//! 返回的互斥锁守卫(与 PG 同一并发纪律)。

use crate::model::Backend;
use futures_util::TryStreamExt;
use tiberius::{ColumnData, FromSql, QueryItem};

/// 单元格 → 显示文本。按驱动的值变体逐类渲染:驱动的 `Row::get` 遇到类型不匹配
/// 会 panic(内部是 `try_get(..).unwrap()`),`cells()` 不做转换。
fn cell_text(data: &ColumnData<'static>) -> Option<String> {
    use ColumnData as D;
    Some(match data {
        D::U8(v) => v.as_ref()?.to_string(),
        D::I16(v) => v.as_ref()?.to_string(),
        D::I32(v) => v.as_ref()?.to_string(),
        D::I64(v) => v.as_ref()?.to_string(),
        // real 先 widening 成 f64 再打印会把 0.1 写成 0.10000000149011612
        D::F32(v) => {
            let v = *v.as_ref()?;
            format!("{v:?}")
        }
        D::F64(v) => crate::exec::fmt_f64(*v.as_ref()?),
        D::Bit(v) => u8::from(*v.as_ref()?).to_string(),
        D::String(s) => return s.as_ref().map(|s| s.to_string()),
        D::Guid(v) => v.as_ref()?.to_string(),
        D::Binary(b) => format!("<BLOB {} B>", b.as_ref()?.len()),
        D::Numeric(v) => v.as_ref()?.to_string(),
        D::Xml(x) => return x.as_ref().map(|x| x.as_ref().to_string()),
        D::DateTime(_) | D::SmallDateTime(_) | D::DateTime2(_) => {
            time_text::<chrono::NaiveDateTime>(data)?
        }
        D::Time(_) => time_text::<chrono::NaiveTime>(data)?,
        D::Date(_) => time_text::<chrono::NaiveDate>(data)?,
        D::DateTimeOffset(_) => time_text::<chrono::DateTime<chrono::FixedOffset>>(data)?,
    })
}

/// 驱动的时间类型 → chrono → 文本(`YYYY-MM-DD[ HH:MM:SS[.小数秒]]`,带时区的
/// 末尾追加时差)。越界的值驱动报错而不 panic,兜底显示原始值,不当作 NULL
fn time_text<'a, T: FromSql<'a> + std::fmt::Display>(
    data: &'a ColumnData<'static>,
) -> Option<String> {
    match T::from_sql(data) {
        Ok(v) => v.map(|v| v.to_string()),
        Err(_) => Some(format!("{data:?}")),
    }
}

/// 通用查询:取第一个结果集,最多 `max_rows` 行(多出的行读完丢弃并置 `truncated`)。
/// 文本含独立 GO 行(sqlcmd/SSMS 的批分隔符,备份文件的对象间分隔)时,客户端
/// 切批逐批执行——同一连接同一会话,IDENTITY_INSERT 等会话态跨批延续;tiberius
/// 不识别 GO,整段直发会把 GO 当语法错
pub async fn query(
    st: &mut crate::model::MssqlState,
    sql: &str,
    max_rows: usize,
) -> Result<crate::model::ExecResult, String> {
    let batches = split_go_batches(sql);
    if batches.len() > 1 {
        return query_batches(st, &batches, max_rows).await;
    }
    query_single(st, sql, max_rows).await
}

/// 按独立的 GO 行切批(大小写不敏感;GO 后允许行尾注释)。空批丢弃
fn split_go_batches(sql: &str) -> Vec<String> {
    let mut batches: Vec<String> = Vec::new();
    let mut cur = String::new();
    for line in sql.lines() {
        if line.trim().split("--").next().unwrap_or("").trim().eq_ignore_ascii_case("GO") {
            if !cur.trim().is_empty() {
                batches.push(std::mem::take(&mut cur));
            }
            continue;
        }
        cur.push_str(line);
        cur.push('\n');
    }
    if !cur.trim().is_empty() {
        batches.push(cur);
    }
    batches
}

/// 多批执行:逐批跑在同一连接上(取用 mssql_client 一次,守卫跨批持有);
/// 返回最后一个有结果集的批;全是写语句时合计 affected
async fn query_batches(
    st: &mut crate::model::MssqlState,
    batches: &[String],
    max_rows: usize,
) -> Result<crate::model::ExecResult, String> {
    let started = std::time::Instant::now();
    let mut client = Backend::mssql_client(st).await?;
    let mut last: Option<crate::model::ExecResult> = None;
    let mut affected_total: u64 = 0;
    for b in batches {
        let r = exec_one(&mut client, b, max_rows).await?;
        affected_total += r.affected;
        last = Some(if r.columns.is_empty() {
            crate::model::ExecResult { affected: 0, ..r }
        } else {
            r
        });
    }
    let mut out = last.unwrap_or(crate::model::ExecResult {
        columns: vec![],
        rows: Default::default(),
        affected: 0,
        truncated: false,
        elapsed_ms: 0,
        column_types: vec![],
    });
    if out.columns.is_empty() {
        out.affected = affected_total;
    }
    out.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(out)
}

/// 单批执行(已有连接)
async fn exec_one(
    client: &mut crate::model::MssqlClient,
    sql: &str,
    max_rows: usize,
) -> Result<crate::model::ExecResult, String> {
    let mut rs = client
        .simple_query(sql)
        .await
        .map_err(|e| format!("SQL Server: {e}"))?;
    let mut columns: Vec<String> = Vec::new();
    let mut column_types: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    let mut truncated = false;
    while let Some(item) = rs.try_next().await.map_err(|e| format!("SQL Server: {e}"))? {
        match item {
            QueryItem::Metadata(meta) if meta.result_index() == 0 => {
                columns = meta.columns().iter().map(|c| c.name().to_string()).collect();
                column_types = meta
                    .columns()
                    .iter()
                    .map(|c| mssql_type_name(c.column_type()).to_string())
                    .collect();
            }
            QueryItem::Row(row) if row.result_index() == 0 => {
                if rows.len() >= max_rows {
                    truncated = true;
                    continue;
                }
                let cells: Vec<_> = row.cells().collect();
                if rows.is_empty() {
                    column_types = cells
                        .iter()
                        .map(|(c, d)| refine(c.column_type(), d).to_string())
                        .collect();
                    if columns.is_empty() {
                        columns = cells.iter().map(|(c, _)| c.name().to_string()).collect();
                    }
                }
                rows.push(cells.iter().map(|(_, d)| cell_text(d)).collect());
            }
            _ => {}
        }
    }
    drop(rs);
    let affected = if columns.is_empty() { rowcount(client).await? } else { 0 };
    Ok(crate::model::ExecResult {
        columns,
        rows: std::sync::Arc::new(rows.into()),
        affected,
        truncated,
        elapsed_ms: 0,
        column_types,
    })
}

/// 单批路径(无 GO):原实现
async fn query_single(
    st: &mut crate::model::MssqlState,
    sql: &str,
    max_rows: usize,
) -> Result<crate::model::ExecResult, String> {
    let started = std::time::Instant::now();
    let mut client = Backend::mssql_client(st).await?;
    let mut rs = client
        .simple_query(sql)
        .await
        .map_err(|e| format!("SQL Server: {e}"))?;
    // 列名/类型取自结果集元数据(空结果集也有列头)
    let mut columns: Vec<String> = Vec::new();
    let mut column_types: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    let mut truncated = false;
    while let Some(item) = rs.try_next().await.map_err(|e| format!("SQL Server: {e}"))? {
        match item {
            QueryItem::Metadata(meta) if meta.result_index() == 0 => {
                columns = meta.columns().iter().map(|c| c.name().to_string()).collect();
                column_types = meta
                    .columns()
                    .iter()
                    .map(|c| mssql_type_name(c.column_type()).to_string())
                    .collect();
            }
            QueryItem::Row(row) if row.result_index() == 0 => {
                if rows.len() >= max_rows {
                    truncated = true;
                    continue;
                }
                let cells: Vec<_> = row.cells().collect();
                if rows.is_empty() {
                    column_types = cells
                        .iter()
                        .map(|(c, d)| refine(c.column_type(), d).to_string())
                        .collect();
                    if columns.is_empty() {
                        columns = cells.iter().map(|(c, _)| c.name().to_string()).collect();
                    }
                }
                rows.push(cells.iter().map(|(_, d)| cell_text(d)).collect());
            }
            _ => {}
        }
    }
    // 流借着 client,读完先放手
    drop(rs);
    // 没有结果集 = 写语句:报最后一条语句的影响行数
    let affected = if columns.is_empty() { rowcount(&mut client).await? } else { 0 };
    Ok(crate::model::ExecResult {
        columns,
        rows: std::sync::Arc::new(rows.into()),
        affected,
        truncated,
        elapsed_ms: started.elapsed().as_millis() as u64,
        column_types,
    })
}

/// 执行非查询语句,返回影响行数。响应流读完:出错时驱动在取流那一步就报,
/// 但流里后续的错不读就不报;读完也免得驱动在下一条语句前替我们丢弃残留回包
pub(crate) async fn exec(client: &mut crate::model::MssqlClient, sql: &str) -> Result<u64, String> {
    let mut rs = client
        .simple_query(sql)
        .await
        .map_err(|e| format!("SQL Server: {e}"))?;
    while rs.try_next().await.map_err(|e| format!("SQL Server: {e}"))?.is_some() {}
    drop(rs);
    rowcount(client).await
}

/// 上一条语句的影响行数。simple_query 的流不暴露 DONE 计数,只能紧跟在同一个
/// 连接上问 `@@ROWCOUNT`:多语句批次只有最后一条语句的数,非写语句为 0
async fn rowcount(client: &mut crate::model::MssqlClient) -> Result<u64, String> {
    let row = client
        .simple_query("SELECT @@ROWCOUNT")
        .await
        .map_err(|e| format!("SQL Server: {e}"))?
        .into_row()
        .await
        .map_err(|e| format!("SQL Server: {e}"))?;
    let n = row
        .as_ref()
        .and_then(|r| cell_text(r.get_column_data(0).ok()?))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Ok(n)
}

/// 这条连接当前的默认库
pub(crate) async fn current_database(
    client: &mut crate::model::MssqlClient,
) -> Result<String, String> {
    let row = client
        .simple_query("SELECT DB_NAME()")
        .await
        .map_err(|e| format!("SQL Server: {e}"))?
        .into_row()
        .await
        .map_err(|e| format!("SQL Server: {e}"))?;
    Ok(row
        .as_ref()
        .and_then(|r| cell_text(r.get_column_data(0).ok()?))
        .unwrap_or_default())
}

/// 切换连接的默认库
pub(crate) async fn switch_database(
    client: &mut crate::model::MssqlClient,
    db: &str,
) -> Result<(), String> {
    exec(client, &format!("USE {}", crate::edits::quote(db, false))).await.map(|_| ())
}

/// 列类型:类型码 → 类型名。datetime / smalldatetime 共用类型码 Datetimen
/// (宽度不体现在类型码里),按值的变体细分
fn refine(ct: tiberius::ColumnType, data: &ColumnData<'_>) -> &'static str {
    match (ct, data) {
        (tiberius::ColumnType::Datetimen, ColumnData::SmallDateTime(_)) => "smalldatetime",
        _ => mssql_type_name(ct),
    }
}

/// SQL Server 列类型(TDS 类型码)→ 类型名。驱动已按线上的字节宽度把 Intn/Floatn
/// 归到具体宽度(可空的 int/bigint/real/float…);仍分不出的只有可空 smallmoney
/// (与 money 同码,报成 money)。
pub(crate) fn mssql_type_name(ct: tiberius::ColumnType) -> &'static str {
    use tiberius::ColumnType as CT;
    match ct {
        CT::Null => "",
        CT::Bit | CT::Bitn => "bit",
        CT::Int1 => "tinyint",
        CT::Int2 => "smallint",
        CT::Int4 | CT::Intn => "int",
        CT::Int8 => "bigint",
        CT::Datetime4 => "smalldatetime",
        CT::Datetime | CT::Datetimen => "datetime",
        CT::Datetime2 => "datetime2",
        CT::DatetimeOffsetn => "datetimeoffset",
        CT::Daten => "date",
        CT::Timen => "time",
        CT::Float4 => "real",
        CT::Float8 | CT::Floatn => "float",
        CT::Money => "money",
        CT::Money4 => "smallmoney",
        CT::Decimaln | CT::Numericn => "decimal",
        CT::Guid => "uniqueidentifier",
        CT::BigVarBin => "varbinary",
        CT::BigBinary => "binary",
        CT::BigVarChar => "varchar",
        CT::BigChar => "char",
        CT::NVarchar => "nvarchar",
        CT::NChar => "nchar",
        CT::Xml => "xml",
        CT::Udt => "udt",
        CT::Text => "text",
        CT::Image => "image",
        CT::NText => "ntext",
        CT::SSVariant => "sql_variant",
    }
}

/// 内部索引行。公开的 IndexDef 只有 名称/列/唯一性;拼 DDL 还要 主键/聚集 两个标记
#[derive(Clone)]
pub(crate) struct IdxRow {
    pub name: String,
    pub columns: String,
    pub unique: bool,
    pub pk: bool,
    pub clustered: bool,
}

/// 表结构(sys.columns + sys.indexes;类型含长度)。目标库用三段式名指过去,不发
/// USE:连接是池化轮发的,改了某条连接的默认库会串到之后的查询上
pub async fn structure(
    st: &mut crate::model::MssqlState,
    database: Option<&str>,
    table: &str,
) -> Result<crate::model::TableStructure, String> {
    let mut client = Backend::mssql_client(st).await?;
    let db_name = database.map(str::trim).filter(|s| !s.is_empty());
    // cat = "db".(视图前缀;引注只给标识符位置)/ obj = OBJECT_ID 的字符串参数
    // ——里面是裸库名,引注不能进字符串字面量:OBJECT_ID('"db"..t') 会被解析成
    // 别的对象(批次78 起的既有 bug:跨库结构的主键全标错)
    let cat = db_name
        .map(|d| format!("{}.", crate::edits::quote(d, false)))
        .unwrap_or_default();
    let obj = db_name.map(|d| format!("{d}..")).unwrap_or_default();
    let qt = table.replace('\'', "''");
    // 列进多个索引也不重复、只有主键索引的列算主键:主键判定用 EXISTS,
    // 直接 JOIN sys.index_columns 会按索引行展开
    // 长度:nchar/nvarchar 的 max_length 是字节数,换成字符数
    let sql = format!(
        "SELECT c.name, CAST(t.name AS NVARCHAR(60)) + \
         CASE WHEN t.name IN ('nvarchar','nchar') \
         THEN '(' + IIF(c.max_length = -1, 'MAX', CAST(c.max_length / 2 AS NVARCHAR(10))) + ')' \
         WHEN t.name IN ('varchar','char','varbinary','binary') \
         THEN '(' + IIF(c.max_length = -1, 'MAX', CAST(c.max_length AS NVARCHAR(10))) + ')' \
         WHEN t.name IN ('decimal','numeric') \
         THEN '(' + CAST(c.precision AS NVARCHAR(10)) + ',' + CAST(c.scale AS NVARCHAR(10)) + ')' \
         ELSE '' END AS full_type, \
         c.is_nullable, \
         ISNULL(dc.definition, '') AS def, \
         CAST(ISNULL(ep.value, '') AS NVARCHAR(4000)) AS comment, \
         CAST(IIF(EXISTS (SELECT 1 FROM {cat}sys.index_columns ic \
         JOIN {cat}sys.indexes i ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
         WHERE ic.object_id = c.object_id AND ic.column_id = c.column_id AND i.is_primary_key = 1), 1, 0) AS bit) AS is_pk, \
         (SELECT o.type_desc FROM {cat}sys.objects o WHERE o.object_id = OBJECT_ID('{obj}{qt}')) AS obj_type, \
         CAST(c.is_identity AS bit) AS is_identity \
         FROM {cat}sys.columns c \
         JOIN {cat}sys.types t ON c.user_type_id = t.user_type_id \
         LEFT JOIN {cat}sys.default_constraints dc ON c.default_object_id = dc.object_id \
         LEFT JOIN {cat}sys.extended_properties ep ON ep.major_id = c.object_id AND ep.minor_id = c.column_id AND ep.name = 'MS_Description' \
         WHERE c.object_id = OBJECT_ID('{obj}{qt}') \
         ORDER BY c.column_id"
    );
    let rows = client
        .simple_query(&sql)
        .await
        .map_err(|e| format!("SQL Server: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("SQL Server: {e}"))?;
    let mut columns = Vec::new();
    let mut obj_type = String::new();
    for r in &rows {
        let name = r.get::<&str, _>(0).unwrap_or_default().to_string();
        let full_type = r.get::<&str, _>(1).unwrap_or_default().to_string();
        let nullable = r.get::<bool, _>(2).unwrap_or(true);
        let def = r.get::<&str, _>(3).unwrap_or_default().to_string();
        let comment = r.get::<&str, _>(4).unwrap_or_default().to_string();
        let is_pk = r.get::<bool, _>(5).unwrap_or(false);
        if obj_type.is_empty() {
            obj_type = r.get::<&str, _>(6).unwrap_or_default().to_string();
        }
        let is_identity = r.try_get::<bool, _>(7).ok().flatten().unwrap_or(false);
        columns.push(crate::model::ColumnDef {
            name,
            data_type: full_type,
            nullable,
            key: if is_pk { "PRI".into() } else { String::new() },
            default: (!def.is_empty()).then(|| def),
            // 自增列:与 MySQL 的 extra="auto_increment" 同一口径
            // (备份/传输据此开 IDENTITY_INSERT 回填原值)
            extra: if is_identity { "auto_increment".into() } else { String::new() },
            comment,
        });
    }

    // 索引:键列按 key_ordinal 序拼一行(FOR XML PATH 字符串聚合),INCLUDED 列不算键列;
    // 堆表没有索引名(name 为 NULL),过滤掉。type_desc = 聚集/非聚集
    let idx_sql = format!(
        "SELECT i.name, CAST(i.is_unique AS bit) AS uq, CAST(i.is_primary_key AS bit) AS pk, i.type_desc, \
         STUFF((SELECT ',' + c.name FROM {cat}sys.index_columns ic \
         JOIN {cat}sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
         WHERE ic.object_id = i.object_id AND ic.index_id = i.index_id AND ic.is_included_column = 0 \
         ORDER BY ic.key_ordinal FOR XML PATH('')), 1, 1, '') AS cols \
         FROM {cat}sys.indexes i \
         WHERE i.object_id = OBJECT_ID('{obj}{qt}') AND i.name IS NOT NULL \
         ORDER BY i.index_id"
    );
    let idx_rows_raw = client
        .simple_query(&idx_sql)
        .await
        .map_err(|e| format!("SQL Server: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("SQL Server: {e}"))?;
    let idx_rows: Vec<IdxRow> = idx_rows_raw
        .iter()
        .map(|r| {
            let cols = r.get::<&str, _>(4).unwrap_or_default().replace(',', ", ");
            IdxRow {
                name: r.get::<&str, _>(0).unwrap_or_default().to_string(),
                columns: cols,
                unique: r.get::<bool, _>(1).unwrap_or(false),
                pk: r.get::<bool, _>(2).unwrap_or(false),
                clustered: r.get::<&str, _>(3).unwrap_or_default() == "CLUSTERED",
            }
        })
        .collect();
    let indexes = idx_rows
        .iter()
        .map(|ix| crate::model::IndexDef {
            name: ix.name.clone(),
            columns: ix.columns.clone(),
            unique: ix.unique,
        })
        .collect();
    // 建表语句只对表拼(视图也有列,拼 CREATE TABLE 是错的);没有列时同样不拼
    let ddl = if obj_type == "USER_TABLE" && !columns.is_empty() {
        let pk = idx_rows.iter().find(|ix| ix.pk);
        // 结构页展示用裸表名(与 MySQL SHOW CREATE 一致);备份回灌到别的库
        // 需要限定名时由 object_ddl 的 for_backup 分支另拼
        assemble_ddl(table, &columns, pk, &idx_rows)
    } else {
        String::new()
    };

    Ok(crate::model::TableStructure {
        columns,
        indexes,
        ddl,
    })
}

/// 方括号引注(右中括号双写)
pub fn quote_bracket(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

/// T-SQL 建表语句拼装(SQL Server 没有 SHOW CREATE TABLE,SSMS 的脚本本质也是
/// 元数据拼的)。与 PG 的拼装同一套边界:不含计算列/检查约束等高级属性;
/// 自增列按 extra 标记出 IDENTITY(1,1)。
/// 方括号引注(不看 QUOTED_IDENTIFIER);可空列显式写 NULL——T-SQL 不写时按会话
/// ANSI 默认走,可能变成 NOT NULL;默认值取约束定义原文(`((1))` 这种);主键约束
/// 按真实索引的名称与聚集性;其余索引跟 CREATE INDEX(非主键的聚集索引同样可建)
pub fn assemble_ddl(
    table: &str,
    columns: &[crate::model::ColumnDef],
    pk: Option<&IdxRow>,
    indexes: &[IdxRow],
) -> String {
    let qi = quote_bracket;
    let cols_of = |c: &str| {
        c.split(", ")
            .filter(|s| !s.is_empty())
            .map(qi)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut lines: Vec<String> = columns
        .iter()
        .map(|c| {
            let mut seg = format!("  {} {}", qi(&c.name), c.data_type);
            // 自增列(extra 与 MySQL 的 auto_increment 同口径):IDENTITY(1,1),
            // 不写回灌后自增列会变普通列
            if c.extra == "auto_increment" {
                seg.push_str(" IDENTITY(1,1)");
            }
            seg.push_str(if c.nullable { " NULL" } else { " NOT NULL" });
            if let Some(d) = &c.default {
                if !d.is_empty() {
                    seg.push_str(&format!(" DEFAULT {d}"));
                }
            }
            seg
        })
        .collect();
    if let Some(pk) = pk {
        lines.push(format!(
            "  CONSTRAINT {} PRIMARY KEY {} ({})",
            qi(&pk.name),
            if pk.clustered { "CLUSTERED" } else { "NONCLUSTERED" },
            cols_of(&pk.columns)
        ));
    }
    let mut out = i18n::tf!(
        "-- Assembled from column metadata (SQL Server has no SHOW CREATE TABLE; excludes computed columns/check constraints)
CREATE TABLE {} (
{}
);", "-- 由列信息拼装(SQL Server 无 SHOW CREATE TABLE;不含计算列/检查约束等)\nCREATE TABLE {} (\n{}\n);",
        qi(table),
        lines.join(",\n")
    );
    for ix in indexes.iter().filter(|ix| !ix.pk) {
        out.push_str(&format!(
            "\nCREATE {}{}INDEX {} ON {} ({});",
            if ix.unique { "UNIQUE " } else { "" },
            if ix.clustered { "CLUSTERED " } else { "" },
            qi(&ix.name),
            qi(table),
            cols_of(&ix.columns)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(
        name: &str,
        ty: &str,
        nullable: bool,
        pk: bool,
        def: Option<&str>,
    ) -> crate::model::ColumnDef {
        crate::model::ColumnDef {
            name: name.into(),
            data_type: ty.into(),
            nullable,
            key: if pk { "PRI".into() } else { String::new() },
            default: def.map(str::to_string),
            extra: String::new(),
            comment: String::new(),
        }
    }

    fn idx(name: &str, columns: &str, unique: bool, pk: bool, clustered: bool) -> IdxRow {
        IdxRow {
            name: name.into(),
            columns: columns.into(),
            unique,
            pk,
            clustered,
        }
    }

    /// 拼出来的 DDL:列(类型/NULL 性/默认值)+ 主键约束(真实名称与聚集性)+ 其余索引;
    /// 名字里的右中括号要双写;可空列显式 NULL
    #[test]
    fn ddl_assembles_bracketed_tsql() {
        let cols = [
            col("id", "int", false, true, None),
            col("name", "nvarchar(64)", true, false, None),
            col("active", "bit", false, false, Some("((1))")),
            col("we]ird", "varchar(10)", true, false, None),
        ];
        let pk = idx("PK__users__3214EC", "id", true, true, true);
        let indexes = [idx("ix_users_age", "age", false, false, false), pk.clone()];
        let ddl = assemble_ddl("users", &cols, Some(&pk), &indexes);
        assert!(ddl.starts_with("-- 由列信息拼装"), "{ddl}");
        assert!(ddl.contains("CREATE TABLE [users] ("), "{ddl}");
        assert!(ddl.contains("  [id] int NOT NULL,"), "{ddl}");
        assert!(ddl.contains("  [name] nvarchar(64) NULL,"), "{ddl}");
        assert!(ddl.contains("  [active] bit NOT NULL DEFAULT ((1)),"), "{ddl}");
        assert!(ddl.contains("  [we]]ird] varchar(10) NULL,"), "{ddl}");
        assert!(
            ddl.contains("  CONSTRAINT [PK__users__3214EC] PRIMARY KEY CLUSTERED ([id])"),
            "{ddl}"
        );
        assert!(
            ddl.contains("\nCREATE INDEX [ix_users_age] ON [users] ([age]);"),
            "{ddl}"
        );
        assert!(!ddl.contains("CREATE UNIQUE"), "{ddl}");
        // 主键索引本身不再重复出 CREATE INDEX:只有 CREATE TABLE + 一条 CREATE INDEX
        assert_eq!(ddl.matches("\nCREATE ").count(), 2, "{ddl}");
        // 非聚集主键
        let ncpk = idx("pk_t", "a, b", true, true, false);
        let ddl = assemble_ddl("t", &cols[..1], Some(&ncpk), &[]);
        assert!(ddl.contains("PRIMARY KEY NONCLUSTERED ([a], [b])"), "{ddl}");
        // 非主键的聚集索引带 CLUSTERED 标记
        let ddl = assemble_ddl("t", &cols[..1], None, &[idx("cx", "id", false, false, true)]);
        assert!(ddl.contains("CREATE CLUSTERED INDEX [cx]"), "{ddl}");
        // 可空列必须显式 NULL:T-SQL 不写时按会话 ANSI 默认,可能变 NOT NULL
        let ddl = assemble_ddl("t", &[col("x", "int", true, false, None)], None, &[]);
        assert!(ddl.contains("[x] int NULL\n"), "{ddl}");
    }
}

/// 对象的 DDL 文本:视图/存储过程/函数/触发器(有 SQL 模块定义的对象)取
/// OBJECT_DEFINITION 服务器原文;表没有模块定义(OBJECT_DEFINITION 对表返回
/// NULL——这是 SQL Server 的语义不是故障),走 structure 的元数据拼装。
/// 备份/传输/侧栏「查看 DDL」共用这一入口
pub async fn object_ddl(
    st: &mut crate::model::MssqlState,
    database: Option<&str>,
    table: &str,
) -> Result<String, String> {
    object_ddl_ex(st, database, table, false).await
}

/// `qualified`:表名带库名限定([db].dbo.[t])。备份文件回灌到另一个库时,
/// 拼装 DDL 里的 CREATE INDEX 才找得到刚建的表;结构页/侧栏展示用裸名
pub async fn object_ddl_ex(
    st: &mut crate::model::MssqlState,
    database: Option<&str>,
    table: &str,
    qualified: bool,
) -> Result<String, String> {
    let dbn = database.map(str::trim).filter(|s| !s.is_empty());
    // OBJECT_ID 的参数是裸名字符串(引注进字面量会让它解析到别的对象/NULL)
    let obj = match dbn {
        Some(d) => format!("{}..{}", d.replace('\'', "''"), table.replace('\'', "''")),
        None => table.replace('\'', "''"),
    };
    let st_struct = structure(st, database, table).await?;
    let mut client = Backend::mssql_client(st).await?;
    let sql = format!(
        "SELECT LEN(OBJECT_DEFINITION(OBJECT_ID('{obj}'))) AS n, \
         CAST(OBJECT_DEFINITION(OBJECT_ID('{obj}')) AS NVARCHAR(4000)) AS d"
    );
    let rows = client
        .simple_query(&sql)
        .await
        .map_err(|e| format!("SQL Server: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("SQL Server: {e}"))?;
    let module: Option<String> = rows
        .first()
        .and_then(|r| r.try_get::<&str, _>(1).ok().flatten().map(str::to_string));
    if let Some(d) = module.filter(|d| !d.trim().is_empty()) {
        return Ok(d);
    }
    // 表:结构页同一份拼装。没有列 = 对象不存在
    if st_struct.columns.is_empty() {
        return Err(i18n::tf!(
            "{table} has no definition (not found, or no permission)",
            "{table} 没有定义(对象不存在或无权限)"
        ));
    }
    if !qualified {
        return Ok(st_struct.ddl);
    }
    // 备份回灌:结构页的 DDL 只换表名(列/索引不变)
    let table_ref = match dbn {
        Some(d) => format!("{}.dbo.{}", quote_bracket(d), quote_bracket(table)),
        None => quote_bracket(table),
    };
    // 结构页的 ddl 里表名出现在 CREATE TABLE [t] ( 与 CREATE … INDEX [i] ON [t] (,
    // 把 "[t]" 整体替换成限定名(t 已是方括号引注形态,不会误伤列名)
    let bare = quote_bracket(table);
    Ok(st_struct.ddl.replace(&format!("CREATE TABLE {bare} ("), &format!("CREATE TABLE {table_ref} ("))
        .replace(&format!(" ON {bare} ("), &format!(" ON {table_ref} (")))
}

/// 本库全部外键(一列一行,复合外键按 constraint_column_id 顺序展开)。
/// 结构页 FK 区自己按表过滤。跨库走三段式名前缀,与 structure 同一纪律
pub async fn foreign_keys(
    st: &mut crate::model::MssqlState,
    database: Option<&str>,
) -> Result<Vec<crate::schema::FkMeta>, String> {
    let mut client = Backend::mssql_client(st).await?;
    let db = database
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|d| crate::edits::quote(d, false));
    let cat = db.as_ref().map(|d| format!("{d}.")).unwrap_or_default();
    let sql = format!(
        "SELECT OBJECT_NAME(fkc.parent_object_id) AS pt, pc.name AS pcol, \
         OBJECT_NAME(fkc.referenced_object_id) AS rt, rc.name AS rcol \
         FROM {cat}sys.foreign_keys fk \
         JOIN {cat}sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
         JOIN {cat}sys.columns pc ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id \
         JOIN {cat}sys.columns rc ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id \
         ORDER BY fk.name, fkc.constraint_column_id"
    );
    let rows = client
        .simple_query(&sql)
        .await
        .map_err(|e| format!("SQL Server: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("SQL Server: {e}"))?;
    Ok(rows
        .iter()
        .map(|r| crate::schema::FkMeta {
            table: r.get::<&str, _>(0).unwrap_or_default().to_string(),
            column: r.get::<&str, _>(1).unwrap_or_default().to_string(),
            ref_table: r.get::<&str, _>(2).unwrap_or_default().to_string(),
            ref_column: r.get::<&str, _>(3).unwrap_or_default().to_string(),
        })
        .collect())
}

pub async fn count(
    st: &mut crate::model::MssqlState,
    table: &str,
) -> Result<u64, String> {
    let mut client = Backend::mssql_client(st).await?;
    let qt = table.replace('\'', "''");
    let sql = format!(
        "SELECT SUM(p.rows) FROM sys.partitions p WHERE p.object_id = OBJECT_ID('{qt}') AND p.index_id IN (0,1)"
    );
    let rows = client
        .simple_query(&sql)
        .await
        .map_err(|e| format!("SQL Server: {e}"))?
        .into_first_result()
        .await
        .map_err(|e| format!("SQL Server: {e}"))?;
    Ok(rows
        .first()
        .and_then(|r| r.get::<i64, _>(0))
        .map(|n| n.max(0) as u64)
        .unwrap_or(0))
}

/// 会话面板的 DMV 查询:sys.dm_exec_sessions ⋈ sys.dm_exec_requests ⋈ 当前语句文本。
/// 列位置与 [`session_from_row`] 的取值一一对应;数值列一律 CAST 成文本——整型列的
/// 宽度随引擎版本变(实测 blocking_session_id 是 INT、session_id 是 SMALLINT),
/// 驱动按类型取值,宽度对不上会出错。
///
/// - command:有请求 = 请求状态(running / suspended),没有 = 会话状态(sleeping)
/// - secs:有请求 = 已运行秒数,否则 = 上次请求结束以来的空闲秒数(与 MySQL
///   processlist 的 Time 同义)
/// - stmt:批次里的当前语句(按偏移取;statement_end_offset = -1 表示到批末)
/// - 系统会话(is_user_process = 0)与这条控制连接自己不列
pub const SESSIONS_SQL: &str = "SELECT CAST(s.session_id AS NVARCHAR(32)) AS session_id, \
 s.login_name, COALESCE(s.host_name, '') AS host_name, \
 COALESCE(DB_NAME(s.database_id), '') AS db, COALESCE(r.status, s.status) AS status, \
 CAST(COALESCE(DATEDIFF(SECOND, r.start_time, GETDATE()), \
 DATEDIFF(SECOND, s.last_request_end_time, GETDATE())) AS NVARCHAR(32)) AS secs, \
 COALESCE(r.wait_type, '') AS wait_type, \
 CAST(COALESCE(CAST(r.blocking_session_id AS INT), 0) AS NVARCHAR(32)) AS blocking, \
 CAST(CASE WHEN t.text IS NULL THEN '' ELSE \
 SUBSTRING(t.text, r.statement_start_offset / 2 + 1, \
 ((CASE r.statement_end_offset WHEN -1 THEN DATALENGTH(t.text) ELSE r.statement_end_offset END) \
 - r.statement_start_offset) / 2 + 1) END AS NVARCHAR(4000)) AS stmt \
 FROM sys.dm_exec_sessions s \
 LEFT JOIN sys.dm_exec_requests r ON r.session_id = s.session_id \
 OUTER APPLY sys.dm_exec_sql_text(r.sql_handle) t \
 WHERE s.is_user_process = 1 AND s.session_id <> @@SPID \
 ORDER BY COALESCE(CAST(r.start_time AS DATE), '19000101') DESC, s.session_id";

/// 没有 VIEW SERVER STATE 权限时,上面的 DMV 不报错、只是静默只剩自己的会话
/// (实测低权限登录返回 0 行)——面板会显示"没有其他活动会话",是假话。
/// 列表前先问这一句,为 0 就如实报权限不足
pub(crate) const SESSIONS_PERM_SQL: &str =
    "SELECT HAS_PERMS_BY_NAME(NULL, NULL, 'VIEW SERVER STATE')";

/// DMV 行 → SessionInfo。`get` 按列下标取文本(调用方包驱动的 Row);
/// state = 等待类型,被别的会话阻塞时附上阻塞者
pub(crate) fn session_from_row(get: impl Fn(usize) -> String) -> crate::model::SessionInfo {
    let id = get(0);
    let wait = get(6);
    let blocking: i64 = get(7).parse().unwrap_or(0);
    let state = match (wait.is_empty(), blocking > 0) {
        (false, false) => wait,
        (true, false) => String::new(),
        (true, true) => i18n::tf!("blocked by {blocking}", "被 {blocking} 阻塞"),
        (false, true) => i18n::tf!("{wait} · blocked by {blocking}", "{wait} · 被 {blocking} 阻塞"),
    };
    crate::model::SessionInfo {
        db: Some(get(3)).filter(|s| !s.is_empty()),
        id,
        user: get(1),
        host: get(2),
        command: get(4),
        time_secs: get(5).parse().unwrap_or(0),
        state,
        query: get(8),
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;

    fn get<'a>(values: &'a [&'a str]) -> impl Fn(usize) -> String + 'a {
        move |i| values.get(i).copied().unwrap_or("").to_string()
    }

    /// 行映射取自 24.11 实测形态:运行中的 WAITFOR 会话(请求 suspended、等待类型
    /// WAITFOR)、空闲会话(sleeping,耗时 = 空闲秒数、无语句)、被阻塞的请求
    #[test]
    fn dmv_row_maps_to_session() {
        let busy = [
            "54", "sa", "box.local", "sj_sess", "suspended", "2", "WAITFOR", "0",
            "WAITFOR DELAY '0:00:40'",
        ];
        let s = session_from_row(get(&busy));
        assert_eq!(s.id, "54");
        assert_eq!(s.user, "sa");
        assert_eq!(s.host, "box.local");
        assert_eq!(s.db.as_deref(), Some("sj_sess"));
        assert_eq!(s.command, "suspended");
        assert_eq!(s.time_secs, 2);
        assert_eq!(s.state, "WAITFOR");
        assert_eq!(s.query, "WAITFOR DELAY '0:00:40'");

        let idle = ["51", "sa", "box.local", "master", "sleeping", "350", "", "0", ""];
        let s = session_from_row(get(&idle));
        assert_eq!(s.command, "sleeping");
        assert_eq!(s.time_secs, 350, "空闲会话的耗时 = 空闲秒数");
        assert!(s.state.is_empty());
        assert!(s.query.is_empty());

        // 被阻塞:等待类型 + 阻塞者
        let blocked = ["61", "app", "web01", "", "suspended", "12", "LCK_M_S", "57", "UPDATE t SET a = 1"];
        let s = session_from_row(get(&blocked));
        assert_eq!(s.state, "LCK_M_S · 被 57 阻塞");
        assert!(s.db.is_none(), "没有库上下文 → None");
        // 解析不出的耗时/阻塞者按 0,不 panic
        let junk = ["x", "", "", "", "running", "abc", "", "", ""];
        let s = session_from_row(get(&junk));
        assert_eq!(s.time_secs, 0);
        assert!(s.state.is_empty());
    }

    /// 查询文本里三处实测得来的硬要求:排除控制连接自己、系统会话不列、
    /// 单语句批的 end_offset = -1 要按 DATALENGTH 收尾;权限探针问的是
    /// VIEW SERVER STATE
    #[test]
    fn sessions_sql_shape() {
        assert!(SESSIONS_SQL.contains("s.session_id <> @@SPID"), "必须排除控制连接自己");
        assert!(SESSIONS_SQL.contains("s.is_user_process = 1"), "系统会话不列");
        assert!(SESSIONS_SQL.contains("WHEN -1 THEN DATALENGTH(t.text)"), "单语句批 end_offset = -1");
        assert!(SESSIONS_SQL.contains("ORDER BY"), "运行中的在前");
        assert!(SESSIONS_PERM_SQL.contains("HAS_PERMS_BY_NAME(NULL, NULL, 'VIEW SERVER STATE')"));
    }
}
