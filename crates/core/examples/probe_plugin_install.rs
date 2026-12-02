//! 官方插件下载安装闭环探针(批次127):真实网络 → latest Release 资产 →
//! 写入隔离 HOME 插件目录 → 连接真实 duckdb 文件。
//! cargo run -p shujing-core --example probe_plugin_install
use shujing_core::{ConnInfo, DbType, Service};

#[tokio::main]
async fn main() {
    let home = std::path::Path::new("/tmp/sj_duck_install");
    let _ = std::fs::remove_dir_all(home);
    std::fs::create_dir_all(home).unwrap();
    // 真实库文件:复用已验证的 init 模式
    let agent_local = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/release/plugin-duckdb");
    let db = home.join("demo.duckdb");
    let st = std::process::Command::new(&agent_local).arg("init").arg(&db).status().unwrap();
    assert!(st.success());

    // 1) 真网络:latest Release → 资产下载
    let d = shujing_core::updater::download_driver("shujing-duckdb-driver-")
        .await
        .unwrap_or_else(|e| panic!("download: {e}"));
    println!("PASS  download  v{} ({} B)", d.version, d.bytes.len());
    assert!(!d.bytes.is_empty());
    // 官方资产按 gzip 分发(安装器按魔数自动解压)
    assert_eq!(&d.bytes[..2], b"\x1f\x8b", "gzip 魔数");

    // 2) 安装到隔离 HOME
    let dir = shujing_core::plugins::install_driver(
        &home.join("plugins"),
        &shujing_core::plugins::OFFICIAL_DRIVERS[0],
        &d.bytes,
        &d.version,
    )
    .unwrap_or_else(|e| panic!("install: {e}"));
    println!("PASS  install  {}", dir.display());

    // 3) 装完即用:Service 路由(真实下载的二进制作为 sidecar)
    let svc = Service::new(home);
    let info = ConnInfo {
        id: "p".into(), name: "p".into(), db_type: DbType::DuckDB,
        host: None, port: None, user: None, password: None, database: None,
        file_path: Some(db.to_string_lossy().into_owned()),
        color: None, read_only: false, perm: None, group: None, plugin: None, ssh: None,
    };
    svc.connect(info).await.unwrap_or_else(|e| panic!("connect: {e}"));
    let tables = svc.list_tables("p", None).await.unwrap_or_else(|e| panic!("list_tables: {e}"));
    println!("PASS  connect+list_tables  {} tables(下载的二进制真实可用)", tables.len());
    let _ = svc.disconnect("p").await;
    let _ = std::fs::remove_dir_all(home);
}
