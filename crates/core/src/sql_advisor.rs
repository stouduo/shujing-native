//! SQL 优化建议规则引擎(纯函数,可单测)。
//! 自 dbclient sqlAdvisor.ts 移植:静态检查(不执行)+ 执行计划解析(EXPLAIN 结果)。

use crate::model::{DbType, ExecResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Danger,
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub level: Level,
    pub title: String,
    pub detail: String,
}

fn finding(level: Level, title: &str, detail: &str) -> Finding {
    Finding {
        level,
        title: title.to_string(),
        detail: detail.to_string(),
    }
}

// ── 静态检查 ────────────────────────────────────────

pub fn static_check(sql_raw: &str) -> Vec<Finding> {
    let sql = sql_raw.trim();
    let mut out = Vec::new();
    if sql.is_empty() {
        return out;
    }
    let lower = sql.to_lowercase();
    let head = lower.get(..20).unwrap_or(&lower).to_string();

    if lower.starts_with("select") && regex_like_select_star(&lower) {
        out.push(finding(
            Level::Info,
            "SELECT *",
            i18n::t!("Selecting all columns transfers extra data and cannot use covering indexes; list only the columns you need", "查询所有列会传输多余数据、无法利用覆盖索引;建议按需列出列名"),
        ));
    }
    if lower.starts_with("select")
        && lower.contains("join")
        && !contains_word(&lower, "on")
        && !contains_word(&lower, "using")
        && !contains_word(&lower, "cross join")
    {
        out.push(finding(
            Level::Danger,
            i18n::t!("JOIN without an ON condition", "JOIN 缺少 ON 条件"),
            i18n::t!("This produces a Cartesian product and row counts can explode; add a JOIN … ON … condition", "将产生笛卡尔积,行数可能爆炸;请补充 JOIN … ON … 条件"),
        ));
    }
    if lower.starts_with("update") && !contains_word(&lower, "where") {
        out.push(finding(
            Level::Danger,
            i18n::t!("UPDATE without WHERE", "UPDATE 无 WHERE"),
            i18n::t!("This updates every row in the table; confirm this is intentional", "将更新整张表的所有行,请确认是否为有意操作"),
        ));
    }
    if lower.starts_with("delete") && !contains_word(&lower, "where") {
        out.push(finding(
            Level::Danger,
            i18n::t!("DELETE without WHERE", "DELETE 无 WHERE"),
            i18n::t!("This deletes the whole table; verify the range with SELECT first or batch with LIMIT", "将删除整张表数据,建议先 SELECT 确认范围或加 LIMIT 分批"),
        ));
    }
    if lower.contains("like '%") {
        out.push(finding(
            Level::Warn,
            i18n::t!("Leading wildcard in LIKE", "LIKE 前导通配符"),
            i18n::t!("'%' patterns cannot use a B-tree index and scan the whole table; if prefix matching is required, consider full-text indexes or an inverted table", "'%xxx' 形式无法使用 B-tree 索引,将全表扫描;若必须前缀模糊,考虑全文索引或倒排表"),
        ));
    }
    let where_part = where_clause(&lower);
    if ["upper(", "lower(", "substring(", "substr(", "date(", "cast(", "convert(", "trim("]
        .iter()
        .any(|f| where_part.contains(f))
    {
        out.push(finding(
            Level::Warn,
            i18n::t!("Function applied to a column in WHERE", "WHERE 中对列使用函数"),
            i18n::t!("Functions on a column defeat the index (unless a matching expression index exists); move the computation to the constant side or rewrite the condition", "列上的函数运算会让索引失效(除非有对应表达式索引);建议把计算移到常量侧或改写条件"),
        ));
    }
    if contains_word(&lower, "union") && !contains_word(&lower, "union all") {
        out.push(finding(
            Level::Info,
            i18n::t!("UNION deduplication", "UNION 去重"),
            i18n::t!("UNION dedupes and sorts; use UNION ALL when dedup is not needed", "UNION 会做去重排序,若无需去重用 UNION ALL 更快"),
        ));
    }
    if contains_word(&lower, "not in") {
        out.push(finding(
            Level::Info,
            "NOT IN",
            i18n::t!("NOT IN has NULL pitfalls and usually cannot use an index; consider NOT EXISTS or LEFT JOIN … IS NULL instead", "NOT IN 遇 NULL 语义坑且通常无法走索引;考虑改写为 NOT EXISTS 或 LEFT JOIN … IS NULL"),
        ));
    }
    let _ = head;
    out
}

/// SELECT *(排除 select_count 之类:要求 select 后紧跟空白+*)
fn regex_like_select_star(lower: &str) -> bool {
    let rest = match lower.strip_prefix("select") {
        Some(r) => r,
        None => return false,
    };
    let trimmed = rest.trim_start();
    trimmed.starts_with('*')
}

/// 词边界包含(前后非字母数字下划线)
fn contains_word(haystack: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(word) {
        let abs = start + pos;
        let end = abs + word.len();
        let before_ok = abs == 0
            || haystack
                [..abs]
                .chars()
                .next_back()
                .map(|c| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(true);
        let after_ok = end >= haystack.len()
            || haystack[end..]
                .chars()
                .next()
                .map(|c| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        start = end;
    }
    false
}

/// WHERE 子句片段:词边界定位(排除 wherever/nowhere),剥字符串字面量,
/// 截断到下一个子句关键字(GROUP BY/ORDER BY/…里的函数不该算到 WHERE 头上)
fn where_clause(lower: &str) -> String {
    let b = lower.as_bytes();
    let mut wpos = None;
    let mut from = 0usize;
    while let Some(pos) = lower[from..].find("where") {
        let abs = from + pos;
        let end = abs + "where".len();
        let before_ok = abs == 0 || !(b[abs - 1] == b'_' || b[abs - 1].is_ascii_alphanumeric());
        let after_ok = end >= b.len() || !(b[end] == b'_' || b[end].is_ascii_alphanumeric());
        if before_ok && after_ok {
            wpos = Some(abs);
            break;
        }
        from = end;
    }
    let Some(wpos) = wpos else {
        return String::new();
    };
    let stripped = strip_literals(&lower[wpos + 5..]);
    let mut cut = stripped.len();
    for kw in [
        "group by", "order by", "limit", "having", "union", "window", "into", "for update",
    ] {
        if let Some(p) = stripped.find(kw) {
            cut = cut.min(p);
        }
    }
    stripped[..cut].to_string()
}

/// 剥掉单引号字面量内容(\' 与 '' 转义感知)
fn strip_literals(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_str = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'\'') {
            chars.next();
            continue;
        }
        if c == '\'' {
            in_str = !in_str;
            continue;
        }
        if !in_str {
            out.push(c);
        }
    }
    out
}

// ── 执行计划解析 ────────────────────────────────────

pub fn plan_check(db_type: DbType, r: &ExecResult) -> Vec<Finding> {
    let mut out = Vec::new();
    if r.columns.is_empty() {
        out.push(finding(Level::Info, i18n::t!("No execution plan", "无执行计划"), i18n::t!("This statement returns no execution plan", "该语句不返回执行计划")));
        return out;
    }
    match db_type {
        DbType::MySql => check_mysql(r, &mut out),
        DbType::Sqlite => check_sqlite(r, &mut out),
        // DuckDB 的 EXPLAIN 输出是自绘文本图,不适合逐字段分析,先如实提示
        DbType::DuckDB => {
            out.push(finding(Level::Info, i18n::t!("Not supported yet", "暂不支持"), i18n::t!("DuckDB plans do not provide per-field advice yet", "DuckDB 执行计划暂不提供逐字段建议")));
        }
        DbType::Postgres => check_pg(r, &mut out),
        DbType::Redis
        | DbType::Plugin
        | DbType::Mongo
        | DbType::Mssql
        | DbType::ClickHouse
        | DbType::Kafka
        | DbType::Rabbit
        | DbType::Mqtt
        | DbType::Nacos
        | DbType::Consul
        | DbType::Etcd => {}
    }
    out
}

fn col_idx(r: &ExecResult, names: &[&str]) -> i32 {
    let lower: Vec<String> = r.columns.iter().map(|c| c.to_lowercase()).collect();
    for n in names {
        if let Some(i) = lower.iter().position(|c| c == n) {
            return i as i32;
        }
    }
    -1
}

fn cell(row: &[Option<&str>], i: i32) -> String {
    if i < 0 {
        return String::new();
    }
    row.get(i as usize)
        .copied()
        .flatten()
        .unwrap_or_default()
        .to_string()
}

fn check_mysql(r: &ExecResult, out: &mut Vec<Finding>) {
    let it = col_idx(r, &["type"]);
    let ik = col_idx(r, &["key"]);
    let ir = col_idx(r, &["rows"]);
    let ie = col_idx(r, &["extra"]);
    let iid = col_idx(r, &["id"]);
    // 表名按列名取:真实 EXPLAIN 列序 id,select_type,table,...,"id 列-1"恒为空串
    let tbl = col_idx(r, &["table"]);
    for row in r.rows.iter() {
        let scope = if tbl >= 0 {
            i18n::tf!("(table {})", "(表 {})", cell(&row, tbl))
        } else {
            String::new()
        };
        let ty = cell(&row, it);
        let key = cell(&row, ik);
        let rows = cell(&row, ir);
        let extra = cell(&row, ie);
        let extra_l = extra.to_lowercase();
        let rows_n: i64 = rows.trim().parse().unwrap_or(-1);

        if ty == "ALL" {
            if rows_n >= 0 && rows_n < 1000 {
                // 小表/码表:建索引无收益,降到 Info 避免狼来了
                out.push(finding(
                    Level::Info,
                    &i18n::tf!("Full table scan {scope}", "全表扫描 {scope}"),
                    &i18n::tf!("type=ALL, estimated {rows} rows; the table is small, a full scan is usually optimal", "type=ALL,预估扫描 {rows} 行;表很小,全扫通常即最优"),
                ));
            } else if extra_l.contains("using where") {
                out.push(finding(
                    Level::Danger,
                    &i18n::tf!("Full table scan {scope}", "全表扫描 {scope}"),
                    &i18n::tf!("type=ALL, estimated {rows} rows; index the WHERE/JOIN columns", "type=ALL,预估扫描 {rows} 行;WHERE/JOIN 列建议建立索引"),
                ));
            } else {
                // 无过滤谓词的全表浏览,建索引无从谈起
                out.push(finding(
                    Level::Info,
                    &i18n::tf!("Full table scan {scope}", "全表扫描 {scope}"),
                    &i18n::tf!("type=ALL, estimated {rows} rows; no filter, a full browse of the table", "type=ALL,预估扫描 {rows} 行;无过滤条件,属于全表浏览"),
                ));
            }
        } else if ty == "index" && !extra_l.contains("using index") {
            // Extra=Using index 是覆盖索引扫描(优化器有意不回表),不是问题
            out.push(finding(
                Level::Warn,
                &i18n::tf!("Full index scan {scope}", "全索引扫描 {scope}"),
                i18n::t!("type=index (scans the whole index), usually slower than index lookups; check whether the condition columns form the leftmost prefix of the index", "type=index(扫描整个索引),通常比走索引定位慢;检查条件列是否为索引最左前缀"),
            ));
        }
        if key.is_empty() && ty != "const" && ty != "system" && ty != "ALL" {
            // ALL 已由上面报告,这里重复只会稀释注意力
            out.push(finding(
                Level::Warn,
                &i18n::tf!("Index not used {scope}", "未使用索引 {scope}"),
                i18n::t!("key=NULL, this access path missed the index", "key=NULL,该访问路径没有命中索引"),
            ));
        }
        if extra.to_lowercase().contains("using filesort") {
            out.push(finding(
                Level::Warn,
                &i18n::tf!("Extra sort {scope}", "额外排序 {scope}"),
                i18n::t!("Using filesort: the sort misses the index; consider indexing the ORDER BY/GROUP BY columns", "Using filesort:排序未走索引;ORDER BY/GROUP BY 列考虑加索引"),
            ));
        }
        if extra_l.contains("using temporary") && !extra_l.contains("using index for group-by") {
            if extra_l.contains("using filesort") {
                // 分组+排序都没走索引:这才是值得 Warn 的组合
                out.push(finding(
                    Level::Warn,
                    &i18n::tf!("Temp table + extra sort {scope}", "临时表+额外排序 {scope}"),
                    i18n::t!("Using temporary + filesort: indexing the GROUP BY columns removes both the temp table and the sort", "Using temporary + filesort:GROUP BY 列建索引可同时消除临时表与排序"),
                ));
            } else {
                // 纯 GROUP BY/DISTINCT 的临时表是聚合的正常代价
                out.push(finding(
                    Level::Info,
                    &i18n::tf!("Temp table {scope}", "临时表 {scope}"),
                    i18n::t!("Using temporary: common with DISTINCT/GROUP BY/UNION; negligible for small result sets", "Using temporary:常见于 DISTINCT/GROUP BY/UNION;结果集小可忽略"),
                ));
            }
        }
    }
    if out.is_empty() {
        out.push(finding(
            Level::Info,
            i18n::t!("Plan is good", "计划良好"),
            i18n::t!("No full-table-scan / temp-table / extra-sort signals found", "未发现全表扫描/临时表/额外排序等信号"),
        ));
    }
}

fn check_sqlite(r: &ExecResult, out: &mut Vec<Finding>) {
    let id = col_idx(r, &["detail"]);
    for row in r.rows.iter() {
        let detail = if id >= 0 {
            cell(&row, id)
        } else {
            row.iter()
                .map(|v| v.clone().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let dl = detail.to_lowercase();
        // SCAN 表名(无索引可用)
        if let Some(pos) = dl.find("scan ") {
            let rest = dl[pos + 5..].trim_start();
            let table: String = rest
                .chars()
                .take_while(|c| !c.is_whitespace() && *c != ',')
                .collect();
            if !table.is_empty() {
                out.push(finding(
                    Level::Danger,
                    &i18n::tf!("Full table scan {table}", "全表扫描 {table}"),
                    &i18n::tf!("SCAN {table}: no index for the filter columns; build an index or review the conditions", "SCAN {table}:过滤条件列无索引可用;建议建索引或检查条件写法"),
                ));
            }
        }
        // SEARCH … USING INDEX idx
        if let Some(pos) = dl.find("using index ") {
            let idx_name: String = dl[pos + 12..]
                .chars()
                .take_while(|c| !c.is_whitespace() && *c != ',')
                .collect();
            if let Some(spos) = dl.find("search ") {
                let rest = dl[spos + 7..].trim_start();
                let table: String = rest
                    .chars()
                    .take_while(|c| !c.is_whitespace() && *c != ',')
                    .collect();
                out.push(finding(
                    Level::Info,
                    &i18n::tf!("{table} uses index {idx_name}", "{table} 命中索引 {idx_name}"),
                    i18n::t!("SEARCH … USING INDEX, a good access path", "SEARCH … USING INDEX,访问路径良好"),
                ));
            }
        }
    }
    if out.is_empty() {
        out.push(finding(
            Level::Info,
            i18n::t!("No obvious problems", "未发现明显问题"),
            i18n::t!("No full-table-scan signal in the plan", "执行计划中没有全表扫描信号"),
        ));
    }
}

fn check_pg(r: &ExecResult, out: &mut Vec<Finding>) {
    let text = r
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|v| v.clone().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let lower = text.to_lowercase();
    let mut rest = lower.as_str();
    while let Some(pos) = rest.find("seq scan on ") {
        let after = &rest[pos + 12..];
        let table: String = after
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '(')
            .collect();
        if !table.is_empty() {
            out.push(finding(
                Level::Danger,
                &i18n::tf!("Sequential scan {table}", "顺序扫描 {table}"),
                i18n::t!("Seq Scan: the table was scanned fully; index the filter/join columns (especially for large tables)", "Seq Scan:该表走了全表扫描;过滤/连接列建议建索引(大表尤其)"),
            ));
        }
        rest = after;
    }
    let mut rest = lower.as_str();
    while let Some(pos) = rest.find("index scan using ") {
        let after = &rest[pos + 17..];
        let idx: String = after
            .chars()
            .take_while(|c| !c.is_whitespace())
            .collect();
        if !idx.is_empty() {
            out.push(finding(
                Level::Info,
                &i18n::tf!("Uses index {idx}", "命中索引 {idx}"),
                i18n::t!("Index Scan, a good access path", "Index Scan,访问路径良好"),
            ));
        }
        rest = after;
    }
    // ANALYZE 模式:rows=est..actual 偏差检测
    let mut rest = lower.as_str();
    while let Some(pos) = rest.find("rows=") {
        let after = &rest[pos + 5..];
        let seg: String = after.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '.' ).collect();
        if let Some((est_s, actual_s)) = seg.split_once("..") {
            if let (Ok(est), Ok(actual)) = (est_s.parse::<i64>(), actual_s.parse::<i64>()) {
                if actual > est * 10 && actual > 100 {
                    out.push(finding(
                        Level::Warn,
                        i18n::t!("Large statistics deviation", "统计信息偏差大"),
                        &i18n::tf!("Estimated {est} rows vs {actual} actual — off by over 10x; running ANALYZE refreshes statistics and improves plan choices", "估算 {est} 行 vs 实际 {actual} 行,偏差超 10 倍;执行 ANALYZE 更新统计信息可改善计划选择"),
                    ));
                    break;
                }
            }
        }
        rest = after;
    }
    if out.is_empty() {
        out.push(finding(
            Level::Info,
            i18n::t!("No obvious problems", "未发现明显问题"),
            i18n::t!("No sequential-scan signal in the plan", "计划中无顺序扫描信号"),
        ));
    }
}

/// EXPLAIN 语句构造(按方言)
pub fn explain_sql(db_type: DbType, sql: &str) -> String {
    let s = sql.trim();
    let s = s.strip_suffix(';').unwrap_or(s).trim_end();
    match db_type {
        DbType::Sqlite => format!("EXPLAIN QUERY PLAN {s}"),
        // 不用 ANALYZE:它真实执行语句,WITH d AS (DELETE ...) SELECT 会把 DELETE 跑掉
    DbType::Postgres => format!("EXPLAIN {s}"),
        _ => format!("EXPLAIN {s}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_danger_cases() {
        let f = static_check("UPDATE users SET a = 1");
        assert!(f.iter().any(|x| x.title == "UPDATE 无 WHERE" && x.level == Level::Danger));
        let f = static_check("DELETE FROM users");
        assert!(f.iter().any(|x| x.level == Level::Danger));
        let f = static_check("SELECT a FROM t1 JOIN t2");
        assert!(f.iter().any(|x| x.title == "JOIN 缺少 ON 条件"));
    }

    #[test]
    fn static_info_cases() {
        let f = static_check("SELECT * FROM users WHERE id = 1");
        assert!(f.iter().any(|x| x.title == "SELECT *"));
        // 静态排序规则已删:plan 层 Using filesort 才能精确判定,静态版只产噪音
        let f = static_check("SELECT a FROM t ORDER BY a");
        assert!(!f.iter().any(|x| x.title == "大结果集排序"));
        let f = static_check("SELECT a FROM t UNION SELECT b FROM u");
        assert!(f.iter().any(|x| x.title == "UNION 去重"));
    }

    #[test]
    fn static_where_clause_scoping() {
        // ORDER BY/GROUP BY 里的函数不算 WHERE 条件
        let f = static_check("SELECT a FROM t WHERE id = 1 ORDER BY upper(name)");
        assert!(!f.iter().any(|x| x.title == "WHERE 中对列使用函数"));
        let f = static_check("SELECT a FROM t WHERE x = 1 GROUP BY date(dt)");
        assert!(!f.iter().any(|x| x.title == "WHERE 中对列使用函数"));
        // 表名 wherever 不构成 where 关键字
        let f = static_check("SELECT a FROM wherever ORDER BY upper(b)");
        assert!(!f.iter().any(|x| x.title == "WHERE 中对列使用函数"));
        // 字符串字面量里的函数名不算
        let f = static_check("SELECT a FROM t WHERE remark = 'use upper(x)' AND id = 1");
        assert!(!f.iter().any(|x| x.title == "WHERE 中对列使用函数"));
        // 真命中
        let f = static_check("SELECT a FROM t WHERE substr(code, 2, 3) = 'X' ORDER BY id");
        assert!(f.iter().any(|x| x.title == "WHERE 中对列使用函数"));
    }

    #[test]
    fn static_join_using_not_cartesian() {
        // USING 与 CROSS JOIN 是合法/有意写法,不算缺连接条件
        let f = static_check("SELECT a FROM t1 JOIN t2 USING (id)");
        assert!(!f.iter().any(|x| x.title == "JOIN 缺少 ON 条件"));
        let f = static_check("SELECT a FROM t1 CROSS JOIN t2");
        assert!(!f.iter().any(|x| x.title == "JOIN 缺少 ON 条件"));
    }

    #[test]
    fn static_no_false_positive_on_column_names() {
        // 列名含 where/limit 字样不应触发
        let f = static_check("SELECT whatever FROM t1 JOIN t2 ON t1.a = t2.a LIMIT 10");
        assert!(f.is_empty(), "{f:?}");
    }

    #[test]
    fn like_and_func_rules() {
        let f = static_check("SELECT a FROM t WHERE name LIKE '%x'");
        assert!(f.iter().any(|x| x.title == "LIKE 前导通配符"));
        let f = static_check("SELECT a FROM t WHERE upper(name) = 'X'");
        assert!(f.iter().any(|x| x.title == "WHERE 中对列使用函数"));
    }

    fn exec(columns: &[&str], rows: Vec<Vec<Option<String>>>) -> ExecResult {
        ExecResult {
            columns: columns.iter().map(|s| s.to_string()).collect(),
            rows: std::sync::Arc::new(rows.into()),
            affected: 0,
            truncated: false,
            elapsed_ms: 0,
            column_types: vec![],
        }
    }

    #[test]
    fn mysql_plan_scan_and_temp() {
        let r = exec(
            &["id", "select_type", "table", "type", "key", "rows", "Extra"],
            vec![vec![
                Some("1".into()),
                Some("SIMPLE".into()),
                Some("users".into()),
                Some("ALL".into()),
                None,
                Some("83210".into()),
                Some("Using where; Using temporary".into()),
            ]],
        );
        let f = plan_check(DbType::MySql, &r);
        assert!(f.iter().any(|x| x.title.contains("全表扫描")));
        // ALL 时不再叠加"未使用索引"(重复告警稀释注意力)
        assert!(!f.iter().any(|x| x.title.contains("未使用索引")));
        // temporary 不伴 filesort:降为 Info 但标题保留
        assert!(f
            .iter()
            .any(|x| x.title.contains("临时表") && x.level == Level::Info));
    }

    #[test]
    fn mysql_plan_noise_narrowed() {
        // 小表全表扫描:Info 而非 Danger
        let r = exec(
            &["type", "key", "rows", "Extra"],
            vec![vec![Some("ALL".into()), None, Some("8".into()), Some("".into())]],
        );
        let f = plan_check(DbType::MySql, &r);
        assert!(f
            .iter()
            .any(|x| x.title.contains("全表扫描") && x.level == Level::Info));

        // 无过滤条件的全表浏览:不喊建索引
        let r = exec(
            &["type", "key", "rows", "Extra"],
            vec![vec![
                Some("ALL".into()),
                None,
                Some("99999".into()),
                Some("".into()),
            ]],
        );
        let f = plan_check(DbType::MySql, &r);
        assert!(f.iter().any(|x| x.title.contains("全表扫描")
            && x.level == Level::Info
            && x.detail.contains("全表浏览")));

        // 覆盖索引扫描(type=index + Using index):不是问题
        let r = exec(
            &["type", "key", "rows", "Extra"],
            vec![vec![
                Some("index".into()),
                Some("idx_a".into()),
                Some("99999".into()),
                Some("Using index".into()),
            ]],
        );
        let f = plan_check(DbType::MySql, &r);
        assert!(!f.iter().any(|x| x.title.contains("全索引扫描")));

        // temporary + filesort 才值得 Warn
        let r = exec(
            &["type", "key", "rows", "Extra"],
            vec![vec![
                Some("ref".into()),
                Some("idx_a".into()),
                Some("10".into()),
                Some("Using temporary; Using filesort".into()),
            ]],
        );
        let f = plan_check(DbType::MySql, &r);
        assert!(f
            .iter()
            .any(|x| x.title.contains("临时表+额外排序") && x.level == Level::Warn));
    }

    #[test]
    fn mysql_plan_good() {
        let r = exec(
            &["type", "key", "rows", "Extra"],
            vec![vec![
                Some("ref".into()),
                Some("idx_name".into()),
                Some("12".into()),
                None,
            ]],
        );
        let f = plan_check(DbType::MySql, &r);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].title, "计划良好");
    }

    #[test]
    fn sqlite_plan_scan() {
        let r = exec(
            &["detail"],
            vec![vec![Some("SCAN users".into())]],
        );
        let f = plan_check(DbType::Sqlite, &r);
        assert!(f.iter().any(|x| x.title.contains("全表扫描 users")));
    }

    #[test]
    fn pg_plan_seq_and_index() {
        let r = exec(
            &["QUERY PLAN"],
            vec![vec![Some(
                "Seq Scan on users (cost=0..12) / Index Scan using idx_a on t2".into(),
            )]],
        );
        let f = plan_check(DbType::Postgres, &r);
        assert!(f.iter().any(|x| x.title.contains("顺序扫描 users")));
        assert!(f.iter().any(|x| x.title.contains("命中索引 idx_a")));
    }

    #[test]
    fn explain_dialects() {
        assert_eq!(explain_sql(DbType::MySql, "SELECT 1;"), "EXPLAIN SELECT 1");
        assert_eq!(explain_sql(DbType::Sqlite, "SELECT 1"), "EXPLAIN QUERY PLAN SELECT 1");
        // PG 不用 ANALYZE:会真实执行语句(写 CTE 危险),只读 EXPLAIN
        assert_eq!(explain_sql(DbType::Postgres, "SELECT 1"), "EXPLAIN SELECT 1");
    }
}
