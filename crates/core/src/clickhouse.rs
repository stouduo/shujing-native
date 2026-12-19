//! ClickHouse 连接器(HTTP 接口 8123):查询 JSONCompact / 结构 system.columns +
//! system.tables(键)/ system.data_skipping_indices(跳数索引)/ SHOW CREATE TABLE /
//! 计数 / 建库表清单。reqwest 复用(与 ai.rs 同依赖),无专用驱动。
//! 事务语义缺失:回写按顺序逐条执行(CH 无 BEGIN;ALTER 变更是异步 mutation)。

use crate::model::{Backend, ColumnDef, IndexDef, TableStructure};
use serde_json::Value;

fn state_of(b: &mut Backend) -> Result<&mut crate::model::ClickHouseState, String> {
    match b {
        Backend::ClickHouse(st) => Ok(st),
        _ => Err(i18n::t!("Not a ClickHouse connection", "非 ClickHouse 连接").into()),
    }
}

/// 字符串字面量转义(' 与 \)
pub fn ch_quote(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

/// 标识符反引号引注(防关键字/特殊字符)
pub fn ch_ident(s: &str) -> String {
    format!("`{}`", s.replace('`', "\\`"))
}

/// 首个 SQL 关键字(大写);-- 与 /* */ 注释剥除后取词
fn first_keyword(sql: &str) -> String {
    let mut s = sql.trim().to_string();
    loop {
        if let Some(rest) = s.strip_prefix("--") {
            s = match rest.find('\n') {
                Some(i) => rest[i + 1..].to_string(),
                None => String::new(),
            };
            continue;
        }
        if let Some(rest) = s.strip_prefix("/*") {
            s = match rest.find("*/") {
                Some(i) => rest[i + 2..].to_string(),
                None => String::new(),
            };
            continue;
        }
        break;
    }
    s.split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase()
}

fn is_select_kw(kw: &str) -> bool {
    matches!(kw, "SELECT" | "WITH" | "SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN")
}

/// JSONCompact 单元格值 → 网格文本(NULL→None;嵌套/数组走紧凑 JSON)
pub fn cell_text(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        other => serde_json::to_string(other).ok(),
    }
}

/// JSONCompact 响应 → (列名, 列类型, 行, 是否超出 max);meta.name / meta.type / data[[...]]
pub fn parse_json_compact(
    body: &str,
    max: usize,
) -> Result<(Vec<String>, Vec<String>, Vec<Vec<Option<String>>>, bool), String> {
    let v: Value = serde_json::from_str(body).map_err(|e| i18n::tf!("Failed to parse the ClickHouse response: {e}", "ClickHouse 响应解析失败: {e}"))?;
    let meta: Vec<&Value> = v["meta"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    let columns: Vec<String> = meta
        .iter()
        .map(|m| m["name"].as_str().unwrap_or("").to_string())
        .collect();
    let column_types: Vec<String> = meta
        .iter()
        .map(|m| m["type"].as_str().unwrap_or("").to_string())
        .collect();
    let all = v["data"].as_array().cloned().unwrap_or_default();
    let truncated = all.len() > max;
    let rows = all
        .into_iter()
        .take(max)
        .map(|r| {
            r.as_array()
                .map(|cells| cells.iter().map(cell_text).collect())
                .unwrap_or_default()
        })
        .collect();
    Ok((columns, column_types, rows, truncated))
}

async fn exec_text(
    st: &crate::model::ClickHouseState,
    sql: &str,
    database: Option<&str>,
) -> Result<String, String> {
    let mut url = st.base.clone();
    if let Some(d) = database.map(str::trim).filter(|s| !s.is_empty()) {
        url = with_database_param(&url, d);
    }
    let mut req = st.http.post(url);
    if let Some((u, p)) = &st.auth {
        req = req.header("X-ClickHouse-User", u).header("X-ClickHouse-Key", p);
    }
    let resp = req
        .body(sql.to_string())
        .send()
        .await
        .map_err(|e| format!("ClickHouse: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| format!("ClickHouse: {e}"))?;
    if !status.is_success() {
        return Err(format!("ClickHouse: {}", text.trim()));
    }
    Ok(text)
}

/// base URL 上追加 database 参数(兼容 base 已带 query 的情况)
pub fn with_database_param(base: &str, db: &str) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}database={}", urlencode(db))
}

fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 查询/执行:SELECT 族追加 FORMAT JSONCompact 解析;其余语句按文本执行
pub async fn query(
    st: &crate::model::ClickHouseState,
    sql: &str,
    database: Option<&str>,
    max: usize,
) -> Result<crate::model::ExecResult, String> {
    let started = std::time::Instant::now();
    let kw = first_keyword(sql);
    if is_select_kw(&kw) {
        let body = exec_text(st, &format!("{sql}\nFORMAT JSONCompact"), database).await?;
        let (columns, column_types, rows, truncated) = parse_json_compact(&body, max)?;
        Ok(crate::model::ExecResult {
            columns,
            rows: std::sync::Arc::new(rows.into()),
            affected: 0,
            truncated,
            elapsed_ms: started.elapsed().as_millis() as u64,
            column_types,
        })
    } else {
        exec_text(st, sql, database).await?;
        Ok(crate::model::ExecResult {
            columns: vec![],
            rows: std::sync::Arc::new(Default::default()),
            affected: 0,
            truncated: false,
            elapsed_ms: started.elapsed().as_millis() as u64,
            column_types: vec![],
        })
    }
}

pub async fn list_databases(
    st: &crate::model::ClickHouseState,
) -> Result<Vec<String>, String> {
    let body = exec_text(
        st,
        "SELECT name FROM system.databases WHERE name NOT IN ('system','information_schema','INFORMATION_SCHEMA') ORDER BY name FORMAT JSONCompact",
        None,
    )
    .await?;
    let (_, _, rows, _) = parse_json_compact(&body, 10_000)?;
    Ok(rows.into_iter().flatten().flatten().collect())
}

pub async fn list_tables(
    st: &crate::model::ClickHouseState,
    database: &str,
) -> Result<Vec<crate::model::TableMeta>, String> {
    let body = exec_text(
        st,
        &format!(
            "SELECT name, engine FROM system.tables WHERE database = '{}' ORDER BY name FORMAT JSONCompact",
            ch_quote(database)
        ),
        None,
    )
    .await?;
    let (_, _, rows, _) = parse_json_compact(&body, 10_000)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let name = r.first().cloned().flatten().unwrap_or_default();
            let is_view = r
                .get(1)
                .and_then(|c| c.as_ref())
                .map(|e| e.to_lowercase().contains("view"))
                .unwrap_or(false);
            crate::model::TableMeta {
                name,
                kind: if is_view { "view" } else { "table" }.into(),
                owner: None,
            }
        })
        .collect())
}

pub async fn structure(
    st: &crate::model::ClickHouseState,
    database: Option<&str>,
    table: &str,
) -> Result<TableStructure, String> {
    let db = database
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| i18n::t!("No database specified", "未指定数据库").to_string())?;
    let sql = format!(
        "SELECT name, type, is_in_primary_key, comment, default_kind, default_expression \
         FROM system.columns WHERE database = '{}' AND table = '{}' ORDER BY position FORMAT JSONCompact",
        ch_quote(db),
        ch_quote(table)
    );
    let body = exec_text(st, &sql, None).await?;
    let (_, _, rows, _) = parse_json_compact(&body, 5_000)?;
    let mut columns = Vec::with_capacity(rows.len());
    for r in rows {
        let get = |i: usize| -> Option<String> { r.get(i).cloned().flatten() };
        let name = get(0).unwrap_or_default();
        let data_type = get(1).unwrap_or_default();
        // Nullable(…) 类型 + 默认表达式 DEFAULT/MATERIALIZED/ALIAS 语义收敛
        let nullable = data_type.starts_with("Nullable(")
            || get(4).as_deref().map(|k| k == "ALIAS").unwrap_or(false);
        let default = get(5).filter(|e| !e.is_empty()).map(|e| {
            format!("{} {}", get(4).unwrap_or_default(), e)
        });
        columns.push(ColumnDef {
            name,
            data_type,
            nullable,
            key: if get(2).as_deref() == Some("1") {
                "PRI".into()
            } else {
                String::new()
            },
            default,
            extra: String::new(),
            comment: get(3).unwrap_or_default(),
        });
    }
    // 索引列表与建表语句。表不存在时列查询只是空集(system.columns 没有行),
    // SHOW CREATE TABLE 才会报错——结构页因此报"不存在"而不是给一份空列清单
    let (sorting_key, primary_key, partition_key) = key_row(st, db, table).await?;
    let skips = skip_indexes(st, db, table).await?;
    let ddl = show_create(st, db, table).await?;
    Ok(TableStructure {
        columns,
        indexes: assemble_indexes(&primary_key, &sorting_key, &partition_key, &skips),
        ddl,
    })
}

/// 跳数索引行(system.data_skipping_indices):type_full 带参数(bloom_filter(0.01)),
/// type 只是裸名;22.x 之前的服务器没有 type_full 列,退回裸名
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkipIndex {
    pub name: String,
    pub type_full: String,
    pub expr: String,
    pub granularity: String,
}

/// 键与跳数索引 → 结构页的索引列表:主键 / 排序键(与主键不同才单列) / 分区键 /
/// 跳数索引(按传入顺序)。MergeTree 没有唯一约束,unique 一律 false。
/// system.tables 里的键是不带括号的逗号串(建表写 ORDER BY (id, name) 存成 "id, name");
/// 跳数索引排成「表达式 · 完整类型 · GRANULARITY 粒度」,与建表语句的
/// INDEX name expr TYPE type GRANULARITY n 同序
pub fn assemble_indexes(
    primary_key: &str,
    sorting_key: &str,
    partition_key: &str,
    skips: &[SkipIndex],
) -> Vec<IndexDef> {
    let row = |name: &str, columns: &str| IndexDef {
        name: name.into(),
        columns: columns.trim().to_string(),
        unique: false,
    };
    let mut out = Vec::new();
    if !primary_key.trim().is_empty() {
        out.push(row("PRIMARY KEY", primary_key));
    }
    if !sorting_key.trim().is_empty() && sorting_key.trim() != primary_key.trim() {
        out.push(row("ORDER BY", sorting_key));
    }
    if !partition_key.trim().is_empty() {
        out.push(row("PARTITION BY", partition_key));
    }
    for s in skips {
        out.push(IndexDef {
            name: s.name.clone(),
            columns: format!(
                "{} · {} · GRANULARITY {}",
                s.expr, s.type_full, s.granularity
            ),
            unique: false,
        });
    }
    out
}

fn cell(r: &[Option<String>], i: usize) -> String {
    r.get(i).cloned().flatten().unwrap_or_default()
}

/// system.tables 一行(name, engine, sorting_key, primary_key, partition_key)
/// → (sorting_key, primary_key, partition_key);没有行(或没有键的引擎)全是空串
pub(crate) fn parse_key_row(body: &str) -> Result<(String, String, String), String> {
    let (_, _, rows, _) = parse_json_compact(body, 5)?;
    Ok(rows
        .first()
        .map(|r| (cell(r, 2), cell(r, 3), cell(r, 4)))
        .unwrap_or_default())
}

/// system.data_skipping_indices 行(name, type_full, expr, granularity)→ 跳数索引
pub(crate) fn parse_skip_rows(body: &str) -> Result<Vec<SkipIndex>, String> {
    let (_, _, rows, _) = parse_json_compact(body, 10_000)?;
    Ok(rows
        .iter()
        .map(|r| SkipIndex {
            name: cell(r, 0),
            type_full: cell(r, 1),
            expr: cell(r, 2),
            granularity: cell(r, 3),
        })
        .collect())
}

/// 表的排序键 / 主键 / 分区键(system.tables;没有键的引擎给空串)
async fn key_row(
    st: &crate::model::ClickHouseState,
    database: &str,
    table: &str,
) -> Result<(String, String, String), String> {
    let sql = format!(
        "SELECT name, engine, sorting_key, primary_key, partition_key \
         FROM system.tables WHERE database = '{}' AND name = '{}' FORMAT JSONCompact",
        ch_quote(database),
        ch_quote(table)
    );
    parse_key_row(&exec_text(st, &sql, None).await?)
}

/// 表的跳数索引(INDEX … TYPE … GRANULARITY …)。type_full 带参数(bloom_filter(0.01)),
/// 但 22.x 之前的服务器没有这一列:报「未知标识符」就退回裸名 type
async fn skip_indexes(
    st: &crate::model::ClickHouseState,
    database: &str,
    table: &str,
) -> Result<Vec<SkipIndex>, String> {
    match skip_index_rows(st, database, table, "type_full").await {
        Ok(rows) => Ok(rows),
        Err(e) if is_unknown_identifier(&e) => skip_index_rows(st, database, table, "type").await,
        Err(e) => Err(e),
    }
}

/// 跳数索引查询本体:`type_col` 是类型列名(type_full 或退回的 type)
async fn skip_index_rows(
    st: &crate::model::ClickHouseState,
    database: &str,
    table: &str,
    type_col: &str,
) -> Result<Vec<SkipIndex>, String> {
    let sql = format!(
        "SELECT name, {type_col}, expr, granularity \
         FROM system.data_skipping_indices WHERE database = '{}' AND table = '{}' ORDER BY name FORMAT JSONCompact",
        ch_quote(database),
        ch_quote(table)
    );
    parse_skip_rows(&exec_text(st, &sql, None).await?)
}

/// ClickHouse 的「未知标识符」报错(HTTP 接口原文:
/// "Code: 47. DB::Exception: Unknown expression identifier … (UNKNOWN_IDENTIFIER)")
pub(crate) fn is_unknown_identifier(err: &str) -> bool {
    err.contains("UNKNOWN_IDENTIFIER")
}

/// SHOW CREATE TABLE:服务器给的原始语句(视图返回 CREATE VIEW),可直接执行。
/// 单列 statement,一行
pub async fn show_create(
    st: &crate::model::ClickHouseState,
    database: &str,
    table: &str,
) -> Result<String, String> {
    let sql = format!(
        "SHOW CREATE TABLE {}.{} FORMAT JSONCompact",
        ch_ident(database),
        ch_ident(table)
    );
    let body = exec_text(st, &sql, None).await?;
    let (_, _, rows, _) = parse_json_compact(&body, 2)?;
    rows.first()
        .and_then(|r| r.first())
        .cloned()
        .flatten()
        .ok_or_else(|| {
            i18n::tf!(
                "{database}.{table} has no create statement",
                "{database}.{table} 没有建表语句"
            )
        })
}

pub async fn count(
    st: &crate::model::ClickHouseState,
    database: Option<&str>,
    table: &str,
) -> Result<u64, String> {
    // 无显式库时依赖连接 URL 上的默认库参数
    let full = match database.map(str::trim).filter(|s| !s.is_empty()) {
        Some(db) => format!("{}.{}", ch_ident(db), ch_ident(table)),
        None => ch_ident(table),
    };
    let body = exec_text(
        st,
        &format!("SELECT count() FROM {full} FORMAT JSONCompact"),
        None,
    )
    .await?;
    let (_, _, rows, _) = parse_json_compact(&body, 10)?;
    Ok(rows
        .first()
        .and_then(|r| r.first())
        .and_then(|c| c.as_ref())
        .and_then(|s| s.replace(',', "").parse().ok())
        .unwrap_or(0))
}

#[cfg(test)]
mod ch_tests {
    use super::*;

    #[test]
    fn keyword_detection() {
        assert_eq!(first_keyword("  select 1"), "SELECT");
        assert_eq!(first_keyword("-- c\nINSERT INTO t"), "INSERT");
        assert_eq!(first_keyword("/* x */ SHOW TABLES"), "SHOW");
        assert_eq!(first_keyword("WITH t AS (SELECT 1) SELECT * FROM t"), "WITH");
        assert!(is_select_kw("DESCRIBE"));
        assert!(!is_select_kw("ALTER"));
    }

    #[test]
    fn quote_and_ident() {
        assert_eq!(ch_quote("a'b\\c"), "a\\'b\\\\c");
        assert_eq!(ch_ident("or`der"), "`or\\`der`");
    }

    #[test]
    fn cell_mapping() {
        assert_eq!(cell_text(&Value::Null), None);
        assert_eq!(cell_text(&serde_json::json!("张三")), Some("张三".into()));
        assert_eq!(cell_text(&serde_json::json!(42)), Some("42".into()));
        assert_eq!(cell_text(&serde_json::json!(1.5)), Some("1.5".into()));
        assert_eq!(
            cell_text(&serde_json::json!([1, "a"])),
            Some("[1,\"a\"]".into())
        );
    }

    #[test]
    fn parse_compact_response() {
        let body = r#"{"meta":[{"name":"id","type":"UInt32"},{"name":"name","type":"String"}],
            "data":[[1,"张三"],[2,null],[3,"李四"],[4,"王五"]],"rows":4,"statistics":{}}"#;
        let (cols, types, rows, truncated) = parse_json_compact(body, 3).unwrap();
        assert_eq!(cols, vec!["id".to_string(), "name".to_string()]);
        assert_eq!(types, vec!["UInt32".to_string(), "String".to_string()]);
        assert_eq!(rows.len(), 3);
        assert!(truncated);
        assert_eq!(rows[1][1], None);
        assert_eq!(rows[0][1].as_deref(), Some("张三"));
    }

    #[test]
    fn parse_compact_bad_json() {
        assert!(parse_json_compact("boom", 10).is_err());
    }

    #[test]
    fn urlencode_basic() {
        assert_eq!(urlencode("a b&c"), "a%20b%26c");
        assert_eq!(urlencode("数据库"), "%E6%95%B0%E6%8D%AE%E5%BA%93");
    }

    fn skip(name: &str, type_full: &str, expr: &str, g: &str) -> SkipIndex {
        SkipIndex {
            name: name.into(),
            type_full: type_full.into(),
            expr: expr.into(),
            granularity: g.into(),
        }
    }

    /// 索引列表的拼装:主键 / 排序键(与主键相同时不重复列) / 分区键 / 跳数索引;
    /// 没有键的引擎给空列表。键文本取 system.tables 原样(不带括号的逗号串)
    #[test]
    fn assemble_index_rows() {
        let skips = [
            skip("idx_brand", "bloom_filter(0.01)", "brand", "2"),
            skip("idx_d", "minmax", "d", "1"),
        ];
        let ix = assemble_indexes("id, name", "id, name, ts", "toYYYYMM(d)", &skips);
        let names: Vec<&str> = ix.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["PRIMARY KEY", "ORDER BY", "PARTITION BY", "idx_brand", "idx_d"]);
        assert_eq!(ix[0].columns, "id, name");
        assert_eq!(ix[1].columns, "id, name, ts");
        assert_eq!(ix[2].columns, "toYYYYMM(d)");
        assert_eq!(ix[3].columns, "brand · bloom_filter(0.01) · GRANULARITY 2");
        assert_eq!(ix[4].columns, "d · minmax · GRANULARITY 1");
        assert!(ix.iter().all(|i| !i.unique), "MergeTree 没有唯一约束");

        // 只写 ORDER BY id:主键就是排序键,只出一行 PRIMARY KEY;无分区键
        let ix = assemble_indexes("id", "id", "", &[]);
        assert_eq!(ix.len(), 1, "{ix:?}");
        assert_eq!((ix[0].name.as_str(), ix[0].columns.as_str()), ("PRIMARY KEY", "id"));
        // 显式不分区也是声明:PARTITION BY tuple() 照列
        let ix = assemble_indexes("id", "id", "tuple()", &[]);
        assert_eq!(ix[1].name, "PARTITION BY");
        // 没有键的引擎(Memory / 视图)
        assert!(assemble_indexes("", "", "", &[]).is_empty());
        // 首尾空白不该漏进展示文本
        let ix = assemble_indexes(" id ", "", "", &[]);
        assert_eq!(ix[0].columns, "id");
    }

    /// 系统表 JSONCompact 行 → 键与跳数索引。夹具取自 24.8 容器原文:type_full 带参数、
    /// granularity 是 UInt64;空表 / 无行全是空值
    #[test]
    fn parse_key_and_skip_rows() {
        let key = r#"{"meta":[{"name":"name","type":"String"},{"name":"engine","type":"String"},{"name":"sorting_key","type":"String"},{"name":"primary_key","type":"String"},{"name":"partition_key","type":"String"}],"data":[["sj_probe","MergeTree","id, name, ts","id, name","toYYYYMM(d)"]],"rows":1}"#;
        assert_eq!(parse_key_row(key).unwrap(), ("id, name, ts".to_string(), "id, name".to_string(), "toYYYYMM(d)".to_string()));
        let none = r#"{"meta":[],"data":[],"rows":0}"#;
        assert_eq!(parse_key_row(none).unwrap(), Default::default());
        assert!(parse_key_row("boom").is_err());

        let skip_body = r#"{"meta":[{"name":"name","type":"String"},{"name":"type_full","type":"String"},{"name":"expr","type":"String"},{"name":"granularity","type":"UInt64"}],"data":[["idx_brand","bloom_filter(0.01)","brand","2"],["idx_d","minmax","d","1"]]}"#;
        assert_eq!(
            parse_skip_rows(skip_body).unwrap(),
            [
                skip("idx_brand", "bloom_filter(0.01)", "brand", "2"),
                skip("idx_d", "minmax", "d", "1"),
            ]
        );
        assert!(parse_skip_rows(r#"{"meta":[],"data":[],"rows":0}"#).unwrap().is_empty());
        // 老服务器退回 type 列时位置一样,只是类型不带参数
        let bare = r#"{"meta":[],"data":[["idx_brand","bloom_filter","brand","2"]]}"#;
        assert_eq!(parse_skip_rows(bare).unwrap(), [skip("idx_brand", "bloom_filter", "brand", "2")]);
    }

    /// 「未知标识符」判定只认 ClickHouse 自己的符号名:别的错误(权限/语法/连接)
    /// 不能触发退回查询,否则会把真错误吞成"没有跳数索引"
    #[test]
    fn unknown_identifier_detection() {
        assert!(is_unknown_identifier(
            "Code: 47. DB::Exception: Unknown expression identifier 'type_full' in scope SELECT ... (UNKNOWN_IDENTIFIER) (version 24.8.14.39 (official build))"
        ));
        assert!(!is_unknown_identifier("Code: 497. DB::Exception: Not enough privileges (ACCESS_DENIED)"));
        assert!(!is_unknown_identifier("Code: 62. DB::Exception: Syntax error (SYNTAX_ERROR)"));
        assert!(!is_unknown_identifier("error sending request"));
        assert!(!is_unknown_identifier(""));
    }

    /// ClickHouse 实连:结构页的索引列表(主键 / 排序键 / 分区键 / 跳数索引)与
    /// SHOW CREATE TABLE。键与索引的真实存储形态(不带括号的逗号串、type_full 带参数)
    /// 只有真库说得清。需本机容器:podman start shujing-clickhouse
    /// `SHUJING_LIVE_DB=1 cargo test -p shujing-core -- --ignored live_clickhouse`
    #[tokio::test]
    #[ignore]
    async fn live_clickhouse_structure_indexes_and_ddl() {
        if std::env::var("SHUJING_LIVE_DB").is_err() {
            return;
        }
        let st = crate::model::ClickHouseState {
            base: "http://127.0.0.1:8124".into(),
            auth: Some(("default".into(), "clickhouse-test-1234".into())),
            http: reqwest::Client::new(),
        };
        let run = |sql: String| {
            let st = &st;
            async move { query(st, &sql, None, 10).await }
        };
        for t in ["sj_idx", "sj_idx_copy", "sj_mem", "sj_v"] {
            let _ = run(format!("DROP TABLE IF EXISTS {t}")).await;
        }
        run("CREATE TABLE sj_idx (\
             id UInt32, name String, brand String, d Date, ts DateTime, \
             INDEX idx_brand brand TYPE bloom_filter(0.01) GRANULARITY 2, \
             INDEX idx_d d TYPE minmax GRANULARITY 1) \
             ENGINE = MergeTree PARTITION BY toYYYYMM(d) \
             PRIMARY KEY (id, name) ORDER BY (id, name, ts) SETTINGS index_granularity = 8192"
            .into())
            .await
            .unwrap();
        run("CREATE TABLE sj_mem (id UInt32) ENGINE = Memory".into()).await.unwrap();

        let s = structure(&st, Some("default"), "sj_idx").await.unwrap();
        let names: Vec<&str> = s.indexes.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["PRIMARY KEY", "ORDER BY", "PARTITION BY", "idx_brand", "idx_d"], "索引行顺序:键在前、跳数索引按名序");
        let cols: Vec<&str> = s.indexes.iter().map(|i| i.columns.as_str()).collect();
        assert_eq!(
            cols,
            [
                "id, name",
                "id, name, ts",
                "toYYYYMM(d)",
                "brand · bloom_filter(0.01) · GRANULARITY 2",
                "d · minmax · GRANULARITY 1",
            ],
            "跳数索引:表达式 · 完整类型(含参数)· 粒度"
        );
        assert!(s.indexes.iter().all(|i| !i.unique), "MergeTree 没有唯一约束");
        assert!(s.ddl.starts_with("CREATE TABLE default.sj_idx\n"), "{}", s.ddl);
        assert!(s.ddl.contains("INDEX idx_brand brand TYPE bloom_filter(0.01) GRANULARITY 2"), "{}", s.ddl);
        assert!(s.ddl.contains("ORDER BY (id, name, ts)"), "{}", s.ddl);
        // 列上的主键标记照旧:PRIMARY KEY 子句里的两列
        let pri: Vec<&str> = s.columns.iter().filter(|c| c.key == "PRI").map(|c| c.name.as_str()).collect();
        assert_eq!(pri, ["id", "name"]);

        // 建表语句可直接执行:改名回建,结构与语句逐项一致
        let ddl_copy = s.ddl.replacen("CREATE TABLE default.sj_idx", "CREATE TABLE default.sj_idx_copy", 1);
        assert_ne!(ddl_copy, s.ddl, "改名必须命中");
        run(ddl_copy).await.unwrap();
        let c = structure(&st, Some("default"), "sj_idx_copy").await.unwrap();
        assert_eq!(c.columns.len(), s.columns.len());
        assert_eq!(c.indexes.len(), s.indexes.len());
        assert_eq!(c.ddl, s.ddl.replacen("default.sj_idx", "default.sj_idx_copy", 1), "{}", c.ddl);

        // 无键无索引的引擎:空列表(界面说"没有索引"),建表语句照常
        let m = structure(&st, Some("default"), "sj_mem").await.unwrap();
        assert!(m.indexes.is_empty(), "{:?}", m.indexes);
        assert!(m.ddl.contains("ENGINE = Memory"), "{}", m.ddl);
        // 视图:SHOW CREATE TABLE 返回 CREATE VIEW,没有索引
        run("CREATE VIEW sj_v AS SELECT * FROM sj_mem".into()).await.unwrap();
        let v = structure(&st, Some("default"), "sj_v").await.unwrap();
        assert!(v.indexes.is_empty(), "{:?}", v.indexes);
        assert!(v.ddl.starts_with("CREATE VIEW default.sj_v"), "{}", v.ddl);
        // 不存在的表:建表语句报错而不是悄悄给空串
        let miss = structure(&st, Some("default"), "sj_nope").await;
        assert!(miss.is_err(), "{miss:?}");

        // 老服务器的退回路径:24.8 有 type_full 列,触发不了退回条件,只能把退回用的
        // 那条查询(裸名 type 列)原样跑真;再查一个不存在的列,确认报错形态真被
        // is_unknown_identifier 认出来,而语法错误不会被当成"该退回了"
        let bare = skip_index_rows(&st, "default", "sj_idx", "type").await.unwrap();
        assert_eq!(
            bare,
            [
                skip("idx_brand", "bloom_filter", "brand", "2"),
                skip("idx_d", "minmax", "d", "1"),
            ]
        );
        let err = skip_index_rows(&st, "default", "sj_idx", "no_such_col").await.unwrap_err();
        assert!(is_unknown_identifier(&err), "{err}");
        // 语法错误(不是"缺列")原样报出,不触发退回
        let err = skip_index_rows(&st, "default", "sj_idx", "name FROM").await.unwrap_err();
        assert!(!is_unknown_identifier(&err), "{err}");

        for t in ["sj_idx", "sj_idx_copy", "sj_mem", "sj_v"] {
            run(format!("DROP TABLE IF EXISTS {t}")).await.unwrap();
        }
    }
}