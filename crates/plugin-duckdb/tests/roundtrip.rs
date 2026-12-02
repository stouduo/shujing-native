//! 驱动插件全链路测试:spawn 本 crate 的 bin 当 agent,走真实 JSON-RPC stdio。
//! 断言自 core lib.rs duckdb_tests 迁入(批次126 分离)——原内置驱动的行为
//! 基线就是这里的红线:取值格式/类型名/结构/错误文案,一项不许退。

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};

struct Agent {
    child: Child,
    stdin: std::process::ChildStdin,
    lines: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl Agent {
    fn spawn() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_plugin-duckdb"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn agent");
        let stdin = child.stdin.take().unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap());
        Agent { child, stdin, lines, next_id: 0 }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let req = json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params});
        writeln!(self.stdin, "{req}").expect("write request");
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.lines.read_line(&mut line).expect("read response");
        let v: Value = serde_json::from_str(line.trim()).expect("response is JSON");
        if let Some(err) = v.get("error") {
            return Err(err.get("message").and_then(|m| m.as_str()).unwrap_or("").to_string());
        }
        Ok(v.get("result").cloned().unwrap_or(Value::Null))
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 每个测试独占一个临时文件库;返回 (agent, 文件路径)
fn fresh_db(tag: &str, init: &str) -> (Agent, std::path::PathBuf) {
    let path = std::env::temp_dir()
        .join(format!("shujing_pduck_{tag}_{}.duckdb", std::process::id()));
    let _ = std::fs::remove_file(&path);
    // 空文件不是有效库:文件必须由引擎创建
    let conn = duckdb::Connection::open(&path).unwrap();
    conn.execute_batch(init).unwrap();
    drop(conn);
    let mut a = Agent::spawn();
    a.call("ping", json!({})).expect("ping");
    let r = a
        .call("connect", json!({"file_path": path.to_string_lossy()}))
        .expect("connect");
    assert!(r["version"].as_str().unwrap_or("").starts_with("DuckDB"));
    (a, path)
}

#[test]
fn full_lifecycle_over_protocol() {
    let (mut a, path) = fresh_db(
        "life",
        "CREATE TABLE orders(id INTEGER PRIMARY KEY, item VARCHAR NOT NULL UNIQUE, amt DOUBLE CHECK(amt >= 0), paid BOOLEAN, due DATE, at_time TIMESTAMP);
         CREATE INDEX idx_item ON orders(item);
         INSERT INTO orders VALUES (1,'数镜订单',12.5,true,'2026-01-02','2026-01-02 03:04:05'),(2,'db',7.0,false,'2026-02-03',NULL);",
    );

    // 表清单
    let r = a.call("tables", json!({"database": null})).unwrap();
    let tables = r["tables"].as_array().unwrap();
    assert!(
        tables.iter().any(|t| t["name"] == "orders" && t["kind"] == "table"),
        "{tables:?}"
    );

    // 查询:多类型列的取值与类型展示(字符串化口径与原内置一致)
    let r = a
        .call("query", json!({"database": null, "sql": "SELECT id, item, amt, paid, due, at_time FROM orders ORDER BY id", "max": 500}))
        .unwrap();
    assert_eq!(r["columns"].as_array().unwrap().len(), 6);
    let rows = r["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let cell = |r: &Value, i: usize| r[i].as_str().map(str::to_string);
    assert_eq!(cell(&rows[0], 1).as_deref(), Some("数镜订单"));
    assert_eq!(cell(&rows[0], 2).as_deref(), Some("12.5"));
    assert_eq!(cell(&rows[0], 3).as_deref(), Some("true"));
    assert_eq!(cell(&rows[0], 4).as_deref(), Some("2026-01-02"));
    assert_eq!(cell(&rows[0], 5).as_deref(), Some("2026-01-02 03:04:05"));
    assert_eq!(rows[1][5], Value::Null, "NULL 时间戳");
    let types: Vec<&str> = r["columnTypes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap_or_default())
        .collect();
    assert_eq!(types[0], "INTEGER", "{types:?}");
    assert_eq!(types[3], "BOOLEAN", "{types:?}");
    assert_eq!(types[4], "DATE", "{types:?}");

    // HUGEINT(128 位)不被 arrow 压成 DECIMAL
    let r = a
        .call("query", json!({"database": null, "sql": "SELECT 170141183460469231731687303715884105727::HUGEINT AS h", "max": 10}))
        .unwrap();
    assert_eq!(
        r["rows"][0][0].as_str(),
        Some("170141183460469231731687303715884105727")
    );
    assert_eq!(r["columnTypes"][0], "HUGEINT");

    // 写回与编辑语义(execute_batch 是宿主表格回写的通道)
    a.call("execute_batch", json!({"database": null, "sqls": [
        "UPDATE orders SET item = '改过的订单', amt = NULL WHERE id = 1",
        "DELETE FROM orders WHERE id = 2",
        "INSERT INTO orders (id, item, amt, paid) VALUES (3, '新行', 9.9, true)",
    ]})).unwrap();
    let r = a
        .call("query", json!({"database": null, "sql": "SELECT id, item, amt FROM orders ORDER BY id", "max": 500}))
        .unwrap();
    let rows = r["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "删 2 加 3 后应剩 1、3");
    assert_eq!(rows[0][1].as_str(), Some("改过的订单"));
    assert_eq!(rows[0][2], Value::Null, "amt 应为 NULL");
    assert_eq!(rows[1][1].as_str(), Some("新行"));

    // 多语句聚合 + 截断
    let r = a
        .call("query", json!({"database": null, "sql": "SELECT 1; SELECT 2; SELECT 3;", "max": 500}))
        .unwrap();
    assert_eq!(r.as_array().unwrap().len(), 3, "多语句逐条出结果集");
    let r = a
        .call("query", json!({"database": null, "sql": "SELECT id FROM orders ORDER BY id", "max": 1}))
        .unwrap();
    assert_eq!(r["truncated"], true, "max 截断");

    // 计数(通用插件路径用)
    let r = a.call("count", json!({"database": null, "table": "orders"})).unwrap();
    assert_eq!(r["count"], 2);

    // CSV 直读(DuckDB 招牌能力,数据页导入导出依赖)
    let csv = std::env::temp_dir().join(format!("shujing_pduck_csv_{}.csv", std::process::id()));
    std::fs::write(&csv, "code,qty\nA,1\nB,2\n").unwrap();
    let r = a
        .call("query", json!({"database": null, "sql": format!("SELECT code, qty FROM read_csv('{}') ORDER BY code", csv.display()), "max": 50}))
        .unwrap();
    let rows = r["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[1][0].as_str(), Some("B"));
    let _ = std::fs::remove_file(&csv);

    // 错误如实上报且可读
    let err = a
        .call("query", json!({"database": null, "sql": "SELECT * FROM no_such_table", "max": 10}))
        .unwrap_err();
    assert!(err.contains("no_such_table") || err.to_lowercase().contains("table"), "{err}");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn sequence_semantics_for_transfer() {
    // 传输的序列前置段(CREATE SEQUENCE ... START last_value+1)依赖的引擎语义:
    // 序列是独立对象,DEFAULT nextval 引用它;建表原文复制后序列必须能续号
    let (mut a, path) = fresh_db(
        "seq",
        "CREATE SEQUENCE seq_users START 1;
         CREATE TABLE users (id BIGINT PRIMARY KEY DEFAULT nextval('seq_users'), name VARCHAR);",
    );
    a.call("execute_batch", json!({"database": null, "sqls": [
        "INSERT INTO users (name) VALUES ('张三')",
        "INSERT INTO users (name) VALUES ('李四')",
    ]})).unwrap();
    // last_value 可读(宿主序列搬运就靠这条 SQL)
    let r = a
        .call("query", json!({"database": null, "sql": "SELECT sequence_name, last_value FROM duckdb_sequences() WHERE database_name = current_database()", "max": 100}))
        .unwrap();
    let rows = r["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0][0].as_str(), Some("seq_users"));
    assert_eq!(rows[0][1].as_str(), Some("2"), "两条插入后 last_value=2");
    // 建表原文含序列引用(ddl_from_source 的原文来源)
    let r = a
        .call("query", json!({"database": null, "sql": "SELECT sql FROM duckdb_tables() WHERE table_name = 'users' AND schema_name = 'main'", "max": 10}))
        .unwrap();
    let ddl = r["rows"][0][0].as_str().unwrap_or_default();
    assert!(ddl.contains("nextval('seq_users')"), "{ddl}");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn connect_rejects_missing_and_invalid_files() {
    let mut a = Agent::spawn();
    a.call("ping", json!({})).unwrap();
    // 缺 file_path
    let err = a.call("connect", json!({})).unwrap_err();
    assert!(err.contains("缺少 DuckDB"), "{err}");
    // 不存在的文件不静默新建(先清残留)
    let missing = std::env::temp_dir().join(format!("shujing_pduck_missing_{}.duckdb", std::process::id()));
    let _ = std::fs::remove_file(&missing);
    let err = a
        .call("connect", json!({"file_path": missing.to_string_lossy()}))
        .unwrap_err();
    assert!(err.contains("文件不存在"), "{err}");
    assert!(!missing.exists(), "不许悄悄创建库文件");
    // 空文件不是有效库(引擎语义):新版 duckdb 在 open() 阶段就校验文件头,
    // 报"打开失败"或探活的"不是有效的库"都算如实拒绝(与原内置口径一致)
    let empty = std::env::temp_dir().join(format!("shujing_pduck_empty_{}.duckdb", std::process::id()));
    std::fs::write(&empty, b"").unwrap();
    let err = a
        .call("connect", json!({"file_path": empty.to_string_lossy()}))
        .unwrap_err();
    assert!(
        err.contains("打开 DuckDB 文件失败") || err.contains("不是有效的 DuckDB 数据库"),
        "{err}"
    );
    let _ = std::fs::remove_file(&empty);
}
