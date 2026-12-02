//! DuckDB 引擎分离后的宿主级全链路 E2E(批次126):真实插件二进制作为 sidecar,
//! 经 Service 验证 连接/列库/列表/结构(主键/索引/DDL/外键)/查询取值与类型名/
//! 编辑回写/分页/CSV 直读/缺失文件与缺插件的引导文案/SQLite↔DuckDB 文件传输
//! (序列搬运+自增续号)。
//! 运行:先 `cargo build --release -p plugin-duckdb`,然后
//! cargo run -p shujing-core --example e2e_duckdb
//! 插件二进制可用环境变量 E2E_DUCKDB_AGENT 覆盖(默认找 target/{release,debug})

use shujing_core::{ConnInfo, DbType, Service};

fn pass(name: &str, detail: &str) {
    println!("PASS  {name}  {detail}");
}

fn fail(name: &str, err: &str) -> ! {
    println!("FAIL  {name}  {err}");
    std::process::exit(1);
}

fn find_agent() -> std::path::PathBuf {
    if let Ok(p) = std::env::var("E2E_DUCKDB_AGENT") {
        return p.into();
    }
    let manifest = env!("CARGO_MANIFEST_DIR");
    for prof in ["release", "debug"] {
        let p = std::path::Path::new(manifest)
            .join(format!("../../target/{prof}/plugin-duckdb"));
        if p.exists() {
            return p;
        }
    }
    fail("find_agent", "找不到 plugin-duckdb 二进制:先 cargo build --release -p plugin-duckdb(或设 E2E_DUCKDB_AGENT)");
}

fn duck_info(id: &str, name: &str, file: &std::path::Path) -> ConnInfo {
    ConnInfo {
        id: id.into(),
        name: name.into(),
        db_type: DbType::DuckDB,
        host: None,
        port: None,
        user: None,
        password: None,
        database: None,
        file_path: Some(file.to_string_lossy().into_owned()),
        color: None,
        read_only: false,
        perm: None,
        group: None,
        plugin: None,
        ssh: None,
    }
}

#[tokio::main]
async fn main() {
    let agent = find_agent();
    let dir = std::env::temp_dir().join(format!("shujing_e2e_duck_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("plugins/duckdb-driver")).unwrap();
    let plugin_dir = dir.join("plugins/duckdb-driver");
    std::fs::copy(&agent, plugin_dir.join("agent")).unwrap();
    std::fs::write(
        plugin_dir.join("plugin.toml"),
        "name = \"duckdb-driver\"\nkind = \"driver\"\nversion = \"0.1.0\"\ndescription = \"DuckDB 引擎(官方插件,e2e 装备)\"\ndb_types = [\"duckdb\"]\nexec = \"./agent\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(plugin_dir.join("agent"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
    }

    // 库文件由引擎创建(init 维护模式),表结构一律走 Service 通道
    let src = dir.join("src.duckdb");
    let dst = dir.join("dst.duckdb");
    for f in [&src, &dst] {
        let st = std::process::Command::new(&agent)
            .arg("init")
            .arg(f)
            .status()
            .unwrap_or_else(|e| fail("init", &e.to_string()));
        if !st.success() {
            fail("init", "plugin-duckdb init 非零退出");
        }
    }
    pass("init", "两个库文件由引擎创建");

    let svc = std::sync::Arc::new(Service::new(&dir));

    // 0) 缺文件/缺插件的引导文案(装了插件才能走到后续)
    {
        let missing = dir.join("nope.duckdb");
        let e = svc.connect(duck_info("t-missing", "missing", &missing)).await.unwrap_err();
        assert!(e.contains("文件不存在"), "{e}");
        pass("missing_file", "不存在的文件如实拒绝");
        let empty_dir = {
            let d = std::env::temp_dir().join(format!("shujing_e2e_duck_nop_{}", std::process::id()));
            std::fs::create_dir_all(d.join("plugins")).unwrap();
            d
        };
        let e = Service::new(&empty_dir)
            .connect(duck_info("t-nop", "nop", &src))
            .await
            .unwrap_err();
        assert!(e.contains("DuckDB 驱动插件未安装") && e.contains("插件管理"), "{e}");
        pass("missing_plugin", "缺插件引导到插件管理");
        let _ = std::fs::remove_dir_all(&empty_dir);
    }

    // 1) 连接(路由 + 版本)。先持久化再连(传输防护按已保存连接查 file_path;
    // 在线状态下 save 会把连接踢出 state,save 必须在 connect 之前)
    let _ = svc.save_connection(duck_info("duck", "duck-src", &src));
    let c = svc.connect(duck_info("duck", "duck-src", &src)).await.unwrap_or_else(|e| fail("connect", &e));
    assert!(c.version.starts_with("DuckDB"), "{}", c.version);
    pass("connect", &c.version);

    // 2) 建表灌数据(经 query 通道;多语句一次发)
    svc.run_sql("duck", "CREATE TABLE orders(id INTEGER PRIMARY KEY, item VARCHAR NOT NULL UNIQUE, amt DOUBLE CHECK(amt >= 0), paid BOOLEAN, due DATE, at_time TIMESTAMP); CREATE INDEX idx_item ON orders(item); INSERT INTO orders VALUES (1,'数镜订单',12.5,true,'2026-01-02','2026-01-02 03:04:05'),(2,'db',7.0,false,'2026-02-03',NULL);".into(), None).await.unwrap_or_else(|e| fail("create_table", &e));
    pass("create_table", "建表+索引+灌数");

    // 3) 表清单
    let tables = svc.list_tables("duck", None).await.unwrap_or_else(|e| fail("list_tables", &e));
    assert!(tables.iter().any(|t| t.name == "orders" && t.kind == "table"), "{tables:?}");
    pass("list_tables", &format!("{} tables", tables.len()));

    // 4) 查询取值与类型名(内置时代的基线逐项保持)
    let rs = svc.run_sql("duck", "SELECT id, item, amt, paid, due, at_time FROM orders ORDER BY id".into(), None).await.unwrap_or_else(|e| fail("query", &e));
    let r = &rs[0];
    assert_eq!(r.columns, ["id", "item", "amt", "paid", "due", "at_time"]);
    assert_eq!(r.rows[0][1].as_deref(), Some("数镜订单"));
    assert_eq!(r.rows[0][2].as_deref(), Some("12.5"));
    assert_eq!(r.rows[0][3].as_deref(), Some("true"));
    assert_eq!(r.rows[0][4].as_deref(), Some("2026-01-02"));
    assert_eq!(r.rows[0][5].as_deref(), Some("2026-01-02 03:04:05"));
    assert_eq!(r.rows[1][5].as_deref(), None, "NULL 时间戳");
    assert_eq!(r.column_types[0], "INTEGER", "{}", r.column_types[0]);
    assert_eq!(r.column_types[3], "BOOLEAN", "{}", r.column_types[3]);
    assert_eq!(r.column_types[4], "DATE", "{}", r.column_types[4]);
    let rs = svc.run_sql("duck", "SELECT 170141183460469231731687303715884105727::HUGEINT AS h".into(), None).await.unwrap();
    assert_eq!(rs[0].rows[0][0].as_deref(), Some("170141183460469231731687303715884105727"));
    assert_eq!(rs[0].column_types[0], "HUGEINT");
    pass("query_types", "取值/NULL/类型名(HUGEINT 不被 arrow 压)");

    // 5) 结构:字段/主键(CHECK/UNIQUE 不误标)/索引/DDL
    let st = svc.get_table_structure("duck", "orders", None).await.unwrap_or_else(|e| fail("structure", &e));
    assert_eq!(st.columns.len(), 6);
    assert_eq!(st.columns[0].name, "id");
    assert_eq!(st.columns[0].key, "PRI", "{:?}", st.columns[0]);
    assert_eq!(st.columns[1].key, "", "UNIQUE 列不应标为主键:{:?}", st.columns[1]);
    assert_eq!(st.columns[2].key, "", "CHECK 列不应标为主键:{:?}", st.columns[2]);
    assert!(!st.columns[1].nullable, "item NOT NULL");
    assert!(!st.ddl.is_empty() && st.ddl.to_uppercase().contains("CREATE TABLE"), "{}", st.ddl);
    assert!(st.indexes.iter().any(|i| i.name.contains("idx_item")), "{:?}", st.indexes);
    pass("structure", "主键精确标列+索引+DDL 原文");

    // 6) 行数/分页/外键
    assert_eq!(svc.count_rows("duck", "orders").await.unwrap_or_else(|e| fail("count", &e)), 2);
    let rs = svc.run_sql("duck", "SELECT id FROM orders ORDER BY id LIMIT 1 OFFSET 1".into(), None).await.unwrap();
    assert_eq!(rs[0].rows[0][0].as_deref(), Some("2"), "分页 OFFSET 1 应取第二行");
    svc.run_sql("duck", "CREATE TABLE citems(oid INTEGER REFERENCES orders(id), note VARCHAR)".into(), None).await.unwrap();
    let fks = svc.list_foreign_keys("duck", None).await.unwrap();
    assert!(fks.iter().any(|f| f.table == "citems" && f.ref_table.contains("orders")), "{fks:?}");
    pass("count_page_fk", "计数/分页/外键解析");

    // 7) 编辑回写:走数据网格的同一通道 apply_changes(→ execute_batch)
    let applied = svc.apply_changes(
        "duck",
        "orders", None,
        &[shujing_core::edits::CellUpdate {
            pk: vec![("id".into(), "1".into())],
            sets: vec![("item".into(), Some("改过的订单".into())), ("amt".into(), None)],
        }],
        &[vec![("id".into(), "2".into())]],
        &[vec![
            ("id".into(), "3".into()),
            ("item".into(), "新行".into()),
            ("amt".into(), "9.9".into()),
            ("paid".into(), "true".into()),
        ]],
    ).await.unwrap_or_else(|e| fail("apply_changes", &e));
    assert!(applied.affected >= 3, "affected={}", applied.affected);
    let rs = svc.run_sql("duck", "SELECT id, item, amt FROM orders ORDER BY id".into(), None).await.unwrap();
    assert_eq!(rs[0].rows.len(), 2, "删 2 加 3 后应剩 1、3");
    assert_eq!(rs[0].rows[0][1].as_deref(), Some("改过的订单"));
    assert_eq!(rs[0].rows[0][2].as_deref(), None, "amt 应为 NULL");
    assert_eq!(rs[0].rows[1][1].as_deref(), Some("新行"));
    pass("apply_changes", "编辑回写 UPDATE/DELETE/INSERT");

    // 8) CSV 直读(DuckDB 招牌能力)
    let csv = dir.join("codes.csv");
    std::fs::write(&csv, "code,qty\nA,1\nB,2\n").unwrap();
    let rs = svc.run_sql("duck", format!("SELECT code, qty FROM read_csv('{}') ORDER BY code", csv.display()), None).await.unwrap();
    assert_eq!(rs[0].rows.len(), 2, "{:?}", rs[0].rows);
    assert_eq!(rs[0].rows[1][0].as_deref(), Some("B"));
    pass("read_csv", "read_csv 直读");

    // 9) DuckDB→DuckDB 文件传输:序列搬运+自增续号(批次124 语义经插件通道保持;
    // 传输限同型,SQLite 腿在 core 单测 file_db_transfer_roundtrip_sqlite)。
    // "duck-dst" 尚未在线,先 save 再 connect(在线时 save 会踢出 state)
    let _ = svc.save_connection(duck_info("duck-dst", "duck-dst", &dst));
    svc.connect(duck_info("duck-dst", "duck-dst", &dst)).await.unwrap_or_else(|e| fail("connect_dst", &e));
    // 源库建带序列的自增表灌两条(DuckDB 自增=序列引用,传输的序列前置段负责搬运)
    svc.run_sql("duck", "CREATE SEQUENCE seq_users START 1; CREATE TABLE users (id BIGINT PRIMARY KEY DEFAULT nextval('seq_users'), name VARCHAR);".into(), None).await.unwrap_or_else(|e| fail("src_schema", &e));
    svc.run_sql("duck", "INSERT INTO users (name) VALUES ('张三')".into(), None).await.unwrap();
    svc.run_sql("duck", "INSERT INTO users (name) VALUES ('李四')".into(), None).await.unwrap();
    // 同文件自传防护顺带验
    let same = shujing_core::transfer::transfer_table(&svc, ("duck", None, "users"), ("duck", None, "users_copy"), true, true, &[]).await;
    assert!(same.is_err() && same.unwrap_err().contains("同一个数据库文件"));
    pass("same_file_guard", "同文件自传被拒");
    let (n, _b) = shujing_core::transfer::transfer_table(
        &svc,
        ("duck", None, "users"),
        ("duck-dst", None, "users"),
        true,
        true,
        &[],
    )
    .await
    .unwrap_or_else(|e| fail("transfer_duck", &e));
    assert_eq!(n, 2, "传了 {n} 条");
    let rows = svc.run_sql("duck-dst", "SELECT id, name FROM users ORDER BY id".into(), None).await.unwrap().pop().unwrap().rows;
    let names: Vec<String> = rows.iter().map(|r| r[1].clone().unwrap_or_default()).collect();
    assert_eq!(names, ["张三", "李四"]);
    // 序列续号:目标继续插入不指定 id,应取 last_value+1=3,不与已有冲突
    svc.run_sql("duck-dst", "INSERT INTO users (name) VALUES ('迁移后新行')".into(), None).await.unwrap_or_else(|e| fail("dst_insert", &e));
    let rows = svc.run_sql("duck-dst", "SELECT id FROM users WHERE name='迁移后新行'".into(), None).await.unwrap().pop().unwrap().rows;
    assert_eq!(rows[0][0].as_deref(), Some("3"), "序列应续号到 3");
    pass("transfer_duck", "DuckDB→DuckDB 2 条+序列续号 id=3");

    // 10) 断开:sidecar 进程随之回收
    svc.disconnect("duck").await.unwrap();
    svc.disconnect("duck-dst").await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    println!("\n全部通过 ✓");
}
