/*! 数镜 DuckDB 驱动插件(sidecar)。

批次126 把内嵌 DuckDB 引擎从主程序分离出来:主程序不再静态链接 C++ 引擎
(单份 30-40MB),本插件以 sidecar 子进程按需拉起,stdin/stdout 上每行一个
JSON-RPC 2.0(契约见 docs/plugin-driver.md)。

与宿主的分工:
- 引擎与类型系统在本插件——`query` 是 exec.rs run_duckdb 的移植(多语句拆分/
  LogicalType 惯用类型名/日期时间戳格式化/max 截断),columnTypes 随响应返回;
- 方言与 SQL 知识在宿主 core——information_schema 探查、constraint_text 解析
  主键/外键、duckdb_sequences 序列搬运、duckdb_tables().sql 建表原文,宿主经
  query/execute_batch 通道执行,本插件只做"哑 SQL 执行器"。

连接参数只认 `file_path`(文件库);语义与原内置驱动一致:路径必须已存在,
不会自动新建库文件(空文件不是有效库,由引擎创建)。
!*/

use serde_json::{json, Value};
use std::io::{BufRead, Write};

fn main() {
    // 维护模式:plugin-duckdb init <路径> [sql文件] —— 由引擎创建合法库文件
    // (空文件不是有效库;E2E 夹具与"新建库文件"场景都用它),然后退出
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("init") {
        let path = args.get(2).expect("用法: plugin-duckdb init <路径> [sql文件]");
        let conn = duckdb::Connection::open(path).expect("创建库文件失败");
        if let Some(sql_file) = args.get(3) {
            conn.execute_batch(&std::fs::read_to_string(sql_file).expect("读取 SQL 文件失败"))
                .expect("执行初始化 SQL 失败");
        }
        return;
    }
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    let mut db: Option<duckdb::Connection> = None;
    let mut version = String::new();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (rid, method, params) = match parse_request(line) {
            Ok(v) => v,
            Err(e) => {
                emit(&mut out, 0, Err(e));
                continue;
            }
        };
        let result = dispatch(&mut db, &mut version, &method, &params);
        emit(&mut out, rid, result);
    }
}

/// 解析一行请求;非 JSON 行按 JSON-RPC 错误回(id 未知置 0,与示例 agent 同)
fn parse_request(line: &str) -> Result<(u64, String, Value), String> {
    let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
    let rid = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
    let method = v.get("method").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let params = v.get("params").cloned().unwrap_or_else(|| json!({}));
    Ok((rid, method, params))
}

fn emit(out: &mut impl Write, rid: u64, result: Result<Value, String>) {
    let msg = match result {
        Ok(v) => json!({"jsonrpc": "2.0", "id": rid, "result": v}),
        Err(e) => json!({"jsonrpc": "2.0", "id": rid, "error": {"message": e}}),
    };
    let _ = writeln!(out, "{msg}");
    let _ = out.flush();
}

fn dispatch(
    db: &mut Option<duckdb::Connection>,
    version: &mut String,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    match method {
        "ping" => Ok(json!({"ok": true})),
        "connect" => connect(db, version, params),
        "databases" => Ok(json!({"databases": []})), // 文件库无多库(与原内置口径一致)
        "tables" => tables(db, params),
        "structure" => structure(db, params),
        "count" => count(db, params),
        "query" => query(db, params),
        "execute_batch" => execute_batch(db, params),
        _ => Err(format!("未知方法: {method}")),
    }
}

/// 双语文案与原 backend.rs 连接臂逐字一致(测试断言钉住)
fn connect(
    db: &mut Option<duckdb::Connection>,
    version: &mut String,
    params: &Value,
) -> Result<Value, String> {
    let path = params
        .get("file_path")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("缺少 DuckDB 数据库文件路径")?;
    if !std::path::Path::new(path).exists() {
        return Err(format!("文件不存在: {path}(不会自动新建数据库文件)"));
    }
    let conn = duckdb::Connection::open(path)
        .map_err(|e| format!("打开 DuckDB 文件失败: {e}"))?;
    conn.query_row("SELECT 1", [], |r| r.get::<_, i64>(0))
        .map_err(|e| format!("该文件不是有效的 DuckDB 数据库: {e}"))?;
    let v: String = conn
        .query_row("SELECT version()", [], |r| r.get(0))
        .unwrap_or_default();
    *version = format!("DuckDB {v}");
    *db = Some(conn);
    Ok(json!({ "version": version }))
}

fn need_db<'a>(db: &'a Option<duckdb::Connection>) -> Result<&'a duckdb::Connection, String> {
    db.as_ref().ok_or_else(|| "未连接(先 connect)".to_string())
}

/// 表清单:information_schema(与宿主原 schema_duckdb 同一条 SQL;
/// 宿主 DuckDB 路由走 query 通道自己跑,这里实现完整契约供通用插件路径用)
fn tables(db: &mut Option<duckdb::Connection>, _params: &Value) -> Result<Value, String> {
    let conn = need_db(db)?;
    let mut stmt = conn
        .prepare(
            "SELECT table_name, CASE table_type WHEN 'BASE TABLE' THEN 'table' WHEN 'VIEW' THEN 'view' ELSE 'table' END, '' \
             FROM information_schema.tables WHERE table_schema = 'main' ORDER BY table_name",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(json!({
                "name": r.get::<_, String>(0).unwrap_or_default(),
                "kind": r.get::<_, String>(1).unwrap_or_default(),
                "comment": r.get::<_, String>(2).unwrap_or_default(),
            }))
        })
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect::<Vec<_>>();
    Ok(json!({ "tables": rows }))
}

/// 结构:列 + 主键(duckdb_constraints CONTAINS 探测;完整解析在宿主)
fn structure(db: &mut Option<duckdb::Connection>, params: &Value) -> Result<Value, String> {
    let conn = need_db(db)?;
    let table = params.get("table").and_then(|x| x.as_str()).unwrap_or("");
    let tq = format!("'{}'", table.replace('\'', "''"));
    let sql = format!(
        "SELECT column_name, data_type, is_nullable, column_default \
         FROM information_schema.columns WHERE table_schema='main' AND table_name={tq} \
         ORDER BY ordinal_position",
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            let name: String = r.get(0).unwrap_or_default();
            let nullable: String = r.get(2).unwrap_or_default();
            // 主键列名出现在 PRIMARY KEY 约束文本里(粗探;宿主做精确解析)
            Ok(json!({
                "name": name,
                "type": r.get::<_, String>(1).unwrap_or_default(),
                "nullable": nullable == "YES",
                "default": r.get::<_, Option<String>>(3).unwrap_or_default(),
                "comment": "",
                "pk": false,
            }))
        })
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect::<Vec<_>>();
    let pk_sql = format!(
        "SELECT constraint_text FROM duckdb_constraints() WHERE schema_name='main' \
         AND table_name={tq} AND constraint_type='PRIMARY KEY'",
    );
    let mut pk = Vec::new();
    if let Ok(mut stmt) = conn.prepare(&pk_sql) {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
            for text in rows.filter_map(|r| r.ok()) {
                // 形如 PRIMARY KEY (a, b)
                if let Some((_, tail)) = text.split_once('(') {
                    for col in tail.trim_end_matches(')').split(',') {
                        let c = col.trim().trim_matches(|q| q == '"' || q == '`');
                        if !c.is_empty() {
                            pk.push(c.to_string());
                        }
                    }
                }
            }
        }
    }
    let mut columns = rows;
    for col in &mut columns {
        let name = col.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if pk.iter().any(|p| *p == name) {
            if let Some(obj) = col.as_object_mut() {
                obj.insert("pk".into(), json!(true));
            }
        }
    }
    Ok(json!({ "columns": columns, "pk": pk }))
}

fn count(db: &mut Option<duckdb::Connection>, params: &Value) -> Result<Value, String> {
    let conn = need_db(db)?;
    let table = params.get("table").and_then(|x| x.as_str()).unwrap_or("");
    let sql = format!("SELECT COUNT(*) FROM \"{}\"", table.replace('"', "\"\""));
    let n: i64 = conn.query_row(&sql, [], |r| r.get(0)).map_err(|e| e.to_string())?;
    Ok(json!({ "count": n.max(0) }))
}

fn query(db: &mut Option<duckdb::Connection>, params: &Value) -> Result<Value, String> {
    let conn = need_db(db)?;
    let sql = params.get("sql").and_then(|x| x.as_str()).unwrap_or("");
    let max = params.get("max").and_then(|x| x.as_u64()).unwrap_or(1000) as usize;
    run(conn, sql, max)
}

fn execute_batch(db: &mut Option<duckdb::Connection>, params: &Value) -> Result<Value, String> {
    let conn = need_db(db)?;
    let sqls = params
        .get("sqls")
        .and_then(|x| x.as_array())
        .ok_or("execute_batch 需要 sqls 数组")?;
    // duckdb-rs 未暴露显式事务句柄(与原 core 回写臂同口径):逐条执行,
    // 表格回写是小批量,失败即中断并把错误抛给宿主
    let mut affected = 0u64;
    for s in sqls {
        let sql = s.as_str().unwrap_or_default();
        if sql.trim().is_empty() {
            continue;
        }
        let n = conn.execute(sql, []).map_err(|e| e.to_string())?;
        affected += n as u64;
    }
    Ok(json!({ "affected": affected }))
}

// ===== 以下是 exec.rs run_duckdb 的移植(引擎侧取值/类型名/历法格式化) =====

fn run(conn: &duckdb::Connection, sql: &str, max: usize) -> Result<Value, String> {
    // 多语句:逐条执行并聚合结果集(与原内置口径一致)
    let stmts = split_statements(sql);
    if stmts.len() > 1 {
        let mut out = Vec::new();
        let mut budget = max;
        for s in &stmts {
            let r = run(conn, s, budget)?;
            if !r["columns"].as_array().map(|a| a.is_empty()).unwrap_or(true) {
                let n = r["rows"].as_array().map(|a| a.len()).unwrap_or(0);
                budget = budget.saturating_sub(n);
            }
            out.push(r);
        }
        return Ok(Value::Array(out));
    }
    let sql = stmts.into_iter().next().unwrap_or_default();
    let conn_stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    run_one(conn_stmt, max)
}

use duckdb::types::ValueRef;

fn run_one(mut stmt: duckdb::Statement<'_>, max: usize) -> Result<Value, String> {
    if stmt.column_count() == 0 {
        let affected = stmt.execute([]).map_err(|e| e.to_string())? as u64;
        return Ok(json!({
            "columns": [], "rows": [], "affected": affected, "truncated": false,
        }));
    }
    let n = stmt.column_count();
    let mut inferred = vec![None::<&'static str>; n];
    let mut rows_out: Vec<Value> = Vec::new();
    let mut truncated = false;
    {
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            if rows_out.len() >= max {
                truncated = true;
                break;
            }
            let mut vals = Vec::with_capacity(n);
            for i in 0..n {
                let vr = row.get_ref(i).map_err(|e| e.to_string())?;
                widen_duckdb(&mut inferred[i], vr);
                vals.push(cell_of(row, i, vr)?);
            }
            rows_out.push(Value::Array(vals));
        }
    }
    // duckdb 的列元数据在语句执行后才就绪(column_names/column_type
    // 在未执行时 panic),所以放循环后取
    let columns: Vec<Value> = stmt
        .column_names()
        .into_iter()
        .enumerate()
        .map(|(i, c)| Value::String(if c.is_empty() { format!("col{i}") } else { c.to_string() }))
        .collect();
    let column_types: Vec<Value> = (0..n)
        .map(|i| {
            let decl = logical_type_name(&stmt.column_logical_type(i))
                .unwrap_or_else(|| arrow_type_name(&stmt.column_type(i)));
            let name = if decl.is_empty() { None } else { Some(decl) };
            let name = name
                .map(str::to_owned)
                .or_else(|| inferred[i].map(str::to_owned))
                .unwrap_or_default();
            Value::String(name)
        })
        .collect();
    Ok(json!({
        "columns": columns,
        "rows": rows_out,
        "affected": rows_out.len() as u64,
        "truncated": truncated,
        "columnTypes": column_types,
    }))
}

fn cell_of(row: &duckdb::Row<'_>, i: usize, vr: ValueRef<'_>) -> Result<Value, String> {
    Ok(match vr {
        ValueRef::Null => Value::Null,
        ValueRef::Boolean(v) => json!(if v { "true" } else { "false" }),
        ValueRef::TinyInt(v) => json!(v.to_string()),
        ValueRef::SmallInt(v) => json!(v.to_string()),
        ValueRef::Int(v) => json!(v.to_string()),
        ValueRef::BigInt(v) => json!(v.to_string()),
        ValueRef::HugeInt(v) => json!(v.to_string()),
        ValueRef::UTinyInt(v) => json!(v.to_string()),
        ValueRef::USmallInt(v) => json!(v.to_string()),
        ValueRef::UInt(v) => json!(v.to_string()),
        ValueRef::UBigInt(v) => json!(v.to_string()),
        ValueRef::Float(v) => json!(fmt_f64(v as f64)),
        ValueRef::Double(v) => json!(fmt_f64(v)),
        ValueRef::Decimal(_) => json!(row.get::<_, String>(i).map_err(|e| e.to_string())?),
        ValueRef::Timestamp(_, v) => json!(duck_timestamp_str(v)),
        ValueRef::Text(t) => json!(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => json!(format!("<BLOB {b} B>", b = b.len())),
        ValueRef::Date32(d) => json!(duck_date_str(d)),
        ValueRef::Time64(_, v) => {
            let ns = v as i64;
            let h = ns / 3_600_000_000_000;
            let m = ns % 3_600_000_000_000 / 60_000_000_000;
            let sec = ns % 60_000_000_000 / 1_000_000_000;
            let us = ns % 1_000_000_000 / 1000;
            json!(format!("{h:02}:{m:02}:{sec:02}.{us:06}"))
        }
        _ => {
            // INTERVAL/ LIST / STRUCT 等复杂类型:转文本展示
            json!(row.get::<_, String>(i).map_err(|e| e.to_string())?)
        }
    })
}

fn fmt_f64(v: f64) -> String {
    if v.is_finite() { format!("{v:?}") } else { v.to_string() }
}

/// DuckDB 逻辑类型 → 惯用名(与 information_schema.data_type 同口径;
/// HUGEINT 等在 arrow 侧会被压成 Decimal128,先走这里)
fn logical_type_name(t: &duckdb::core::LogicalTypeHandle) -> Option<&'static str> {
    use duckdb::core::LogicalTypeId as L;
    Some(match t.id() {
        L::Boolean => "BOOLEAN",
        L::Tinyint => "TINYINT",
        L::Smallint => "SMALLINT",
        L::Integer => "INTEGER",
        L::Bigint => "BIGINT",
        L::Hugeint => "HUGEINT",
        L::UTinyint => "UTINYINT",
        L::USmallint => "USMALLINT",
        L::UInteger => "UINTEGER",
        L::UBigint => "UBIGINT",
        L::UHugeint => "UHUGEINT",
        L::Float => "FLOAT",
        L::Double => "DOUBLE",
        L::Decimal => "DECIMAL",
        L::Date => "DATE",
        L::Time => "TIME",
        L::TimeTZ => "TIMESTAMP WITH TIME ZONE",
        L::Timestamp | L::TimestampS | L::TimestampMs | L::TimestampNs | L::TimestampTZ => {
            "TIMESTAMP"
        }
        L::Interval => "INTERVAL",
        L::Varchar | L::StringLiteral => "VARCHAR",
        L::Blob => "BLOB",
        L::Uuid => "UUID",
        L::Enum => "ENUM",
        L::Bit => "BIT",
        L::Bignum => "BIGNUM",
        L::List => "LIST",
        L::Struct => "STRUCT",
        L::Map => "MAP",
        L::Array => "ARRAY",
        L::Union => "UNION",
        _ => return None,
    })
}

/// arrow DataType → DuckDB 惯用类型名(结果网格的类型列显示用)
fn arrow_type_name(dt: &duckdb::arrow::datatypes::DataType) -> &'static str {
    use duckdb::arrow::datatypes::DataType as D;
    match dt {
        D::Null => "NULL",
        D::Boolean => "BOOLEAN",
        D::Int8 => "TINYINT",
        D::Int16 => "SMALLINT",
        D::Int32 => "INTEGER",
        D::Int64 => "BIGINT",
        D::UInt8 => "UTINYINT",
        D::UInt16 => "USMALLINT",
        D::UInt32 => "UINTEGER",
        D::UInt64 => "UBIGINT",
        D::Float32 => "FLOAT",
        D::Float64 => "DOUBLE",
        D::Timestamp(_, _) => "TIMESTAMP",
        D::Date32 | D::Date64 => "DATE",
        D::Time32(_) | D::Time64(_) => "TIME",
        D::Duration(_) => "INTERVAL",
        D::Binary | D::FixedSizeBinary(_) | D::LargeBinary => "BLOB",
        D::Utf8 | D::LargeUtf8 => "VARCHAR",
        D::Decimal128(_, _) | D::Decimal256(_, _) => "DECIMAL",
        _ => "",
    }
}

/// DuckDB 的宽化:值推断出的类型若比声明更"具体",取更宽语义(与 SQLite 同思路)
fn widen_duckdb(ty: &mut Option<&'static str>, v: ValueRef<'_>) {
    let rank_of = |t: &str| -> u8 {
        match t {
            "BOOLEAN" => 1,
            "TINYINT" | "SMALLINT" | "INTEGER" | "BIGINT" | "HUGEINT" | "UTINYINT"
            | "USMALLINT" | "UINTEGER" | "UBIGINT" => 2,
            "FLOAT" | "DOUBLE" | "DECIMAL" => 3,
            "DATE" | "TIME" | "TIMESTAMP" | "TIMESTAMP WITH TIME ZONE" => 4,
            "VARCHAR" | "BLOB" | "UUID" | "JSON" => 5,
            _ => 6,
        }
    };
    let r = match v {
        ValueRef::Null => return,
        ValueRef::Boolean(_) => 1,
        ValueRef::Int(_) | ValueRef::BigInt(_) | ValueRef::TinyInt(_) | ValueRef::HugeInt(_)
        | ValueRef::UTinyInt(_) | ValueRef::USmallInt(_) | ValueRef::UInt(_)
        | ValueRef::UBigInt(_) => 2,
        ValueRef::Float(_) | ValueRef::Double(_) | ValueRef::Decimal(_) => 3,
        ValueRef::Text(_) | ValueRef::Blob(_) => 5,
        ValueRef::Timestamp(..) => 4,
        ValueRef::Date32(_) | ValueRef::Time64(..) => 4,
        _ => 6,
    };
    if ty.map_or(0, |t| rank_of(t)) < r {
        *ty = match r {
            1 => Some("BOOLEAN"),
            2 => Some("BIGINT"),
            3 => Some("DOUBLE"),
            4 => Some("TIMESTAMP"),
            5 => Some("VARCHAR"),
            _ => None,
        };
    }
}

/// DuckDB 日期(自 1970-01-01 的天数)→ YYYY-MM-DD
fn duck_date_str(days: i32) -> String {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// DuckDB 时间戳(微秒,UTC)→ "YYYY-MM-DD HH:MM:SS(.ffffff)"
fn duck_timestamp_str(us: i64) -> String {
    let days = us.div_euclid(86_400_000_000);
    let rem = us.rem_euclid(86_400_000_000);
    let date = duck_date_str(days as i32);
    let h = rem / 3_600_000_000;
    let m = rem % 3_600_000_000 / 60_000_000;
    let sec = rem % 60_000_000 / 1_000_000;
    let frac = rem % 1_000_000;
    if frac == 0 {
        format!("{date} {h:02}:{m:02}:{sec:02}")
    } else {
        format!("{date} {h:02}:{m:02}:{sec:02}.{frac:06}")
    }
}

/// 按分号拆分多语句,正确跳过字符串/标识符引号、注释,以及
/// BEGIN...END 块内的分号(触发器/存储过程体)。自 exec.rs 移植。
fn split_statements(sql: &str) -> Vec<String> {
    let cs: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote = '\0';
    let mut depth: i32 = 0;
    let mut in_routine = false;
    let mut pending_routine = false;
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if quote != '\0' {
            cur.push(c);
            if c == '\\' && (quote == '\'' || quote == '"') && cs.get(i + 1).is_some_and(|&n| n == quote || n == '\\') {
                cur.push(cs[i + 1]);
                i += 2;
                continue;
            }
            if c == quote {
                if cs.get(i + 1) == Some(&quote) {
                    cur.push(quote);
                    i += 1;
                } else {
                    quote = '\0';
                }
            }
            i += 1;
            continue;
        }
        if depth == 0 && (c == 'D' || c == 'd') {
            let head: String = cs[i..(i + 9).min(cs.len())].iter().collect::<String>()
                .to_ascii_lowercase();
            if head == "delimiter" && cs.get(i + 9).is_some_and(|&n| n.is_whitespace()) {
                while i < cs.len() && cs[i] != '\n' {
                    i += 1;
                }
                continue;
            }
        }
        if c.is_alphabetic() {
            let mut w = String::new();
            while i < cs.len() && (cs[i].is_alphanumeric() || cs[i] == '_') {
                w.push(cs[i]);
                i += 1;
            }
            let upper = w.to_ascii_uppercase();
            if in_routine {
                match upper.as_str() {
                    "BEGIN" | "CASE" | "IF" | "LOOP" | "WHILE" | "REPEAT" => depth += 1,
                    "END" => {
                        depth = (depth - 1).max(0);
                        if depth == 0 {
                            in_routine = false;
                        }
                    }
                    _ => {}
                }
            } else {
                match upper.as_str() {
                    "CREATE" => pending_routine = true,
                    _ => {}
                }
                if pending_routine && upper == "BEGIN" {
                    depth += 1;
                    in_routine = true;
                    pending_routine = false;
                }
            }
            cur.push_str(&w);
            continue;
        }
        match c {
            '\'' | '"' | '`' => {
                quote = c;
                cur.push(c);
            }
            '-' if cs.get(i + 1) == Some(&'-') => {
                while i < cs.len() && cs[i] != '\n' {
                    cur.push(cs[i]);
                    i += 1;
                }
                continue;
            }
            '/' if cs.get(i + 1) == Some(&'*') => {
                cur.push('/');
                cur.push('*');
                i += 2;
                while i + 1 < cs.len() && !(cs[i] == '*' && cs[i + 1] == '/') {
                    cur.push(cs[i]);
                    i += 1;
                }
                cur.push('*');
                cur.push('/');
                i += 2;
                continue;
            }
            ';' if depth == 0 => {
                let t = cur.trim();
                if !t.is_empty() {
                    out.push(t.to_string());
                }
                cur.clear();
                pending_routine = false;
            }
            _ => cur.push(c),
        }
        i += 1;
    }
    let t = cur.trim();
    if !t.is_empty() {
        out.push(t.to_string());
    }
    out
}
