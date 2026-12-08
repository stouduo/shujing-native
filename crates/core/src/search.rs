use crate::model::{Backend, ConnInfo};

/// 全局搜索命中:表 / 命中列 / 整行数据
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    /// 命中所在的库(连接无库概念时为 None,如 SQLite main)
    pub database: Option<String>,
    pub table: String,
    pub column: String,
    pub columns: Vec<String>,
    pub row: Vec<Option<String>>,
}

fn quote(name: &str, mysql: bool) -> String {
    if mysql {
        format!("`{}`", name.replace('`', "``"))
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

/// 在连接的全部表中搜索关键词(逐表 LIKE 扫描,文本匹配不分大小写)
pub async fn search_tables(
    backend: &mut Backend,
    info: &ConnInfo,
    database: Option<&str>,
    keyword: &str,
    max_hits: usize,
) -> Result<Vec<SearchHit>, String> {
    let kw = keyword.trim();
    if kw.is_empty() {
        return Err(i18n::t!("The keyword is empty", "关键词为空").into());
    }
    let mysql = info.db_type == crate::model::DbType::MySql;
    let pg = info.db_type == crate::model::DbType::Postgres;
    let like_op = if pg { "ILIKE" } else { "LIKE" };
    // SQL 字面量转义;LIKE 通配符一并转义(否则 % 会额外匹配、白占每表 5 行预算)
    let escaped = kw.replace('\'', "''").replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    let lit = format!("'%{escaped}%'");
    let kw_lower = kw.to_lowercase();

    let tables = backend.list_tables_in(info, database).await?;
    let mut hits: Vec<SearchHit> = Vec::new();

    for t in tables.iter().filter(|t| t.kind == "table") {
        if hits.len() >= max_hits {
            break;
        }
        // 拉列结构构建 OR 条件(每表最多取 5 条命中)
        let st = match backend.get_table_structure(info, &t.name, database).await {
            Ok(s) => s,
            Err(_) => continue,
        };
        if st.columns.is_empty() {
            continue;
        }
        // PG:数值/日期列 ILIKE 直接报 42883,整表被跳过——只对文本类型列拼条件
        let text_like = |c: &crate::model::ColumnDef| -> bool {
            if !pg {
                return true;
            }
            let t = c.data_type.to_lowercase();
            // uuid 无 ~~* 操作符,进白名单会让整条 SELECT 失败 → 整表被静默跳过
            t.contains("char") || t.contains("text") || t.contains("name")
        };
        let conds = st
            .columns
            .iter()
            .filter(|c| text_like(c))
            .map(|c| {
                format!(
                    "{} {} {} ESCAPE '{}'",
                    quote(&c.name, mysql),
                    like_op,
                    lit,
                    if mysql { "\\\\" } else { "\\" }
                )
            })
            .collect::<Vec<_>>()
            .join(" OR ");
        if conds.is_empty() {
            continue;
        }
        // 多库连接必须带库限定,否则裸表名在无默认库时报 No database selected
        let full = match database.map(str::trim).filter(|s| !s.is_empty()) {
            Some(db) => format!("{}.{}", quote(db, mysql), quote(&t.name, mysql)),
            None => quote(&t.name, mysql),
        };
        // LIMIT 必须在 SQL 里:客户端截断挡不住 PG 全量物化/MySQL 全量传输
        let per_table = 5.min(max_hits.saturating_sub(hits.len()));
        let sql = format!("SELECT * FROM {full} WHERE {conds} LIMIT {per_table} ");
        let r = match backend.run_one(&sql, per_table).await {
            Ok(r) => r,
            Err(_) => continue,
        };
        if r.columns.is_empty() {
            continue;
        }
        for ri in 0..r.rows.len() {
            if hits.len() >= max_hits {
                break;
            }
            // 定位命中列(客户端大小写不敏感匹配)
            if let Some(ci) = (0..r.columns.len()).find(|ci| {
                r.rows
                    .cell(ri, *ci)
                    .map(|s| s.to_lowercase().contains(&kw_lower))
                    .unwrap_or(false)
            }) {
                hits.push(SearchHit {
                    database: database.map(str::to_string),
                    table: t.name.clone(),
                    column: r.columns[ci].clone(),
                    columns: r.columns.clone(),
                    row: r.rows.row_to_vec(ri),
                });
            }
        }
    }
    Ok(hits)
}
