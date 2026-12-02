use shujing_core::{ConnInfo, DbType, Service};
#[tokio::main]
async fn main() {
    let dir = std::env::temp_dir().join("sj_mongo_probe_cfg");
    let _ = std::fs::remove_dir_all(&dir);
    let service = std::sync::Arc::new(Service::new(&dir));
    let info = ConnInfo {
        id: "m".into(), name: "m".into(), db_type: DbType::Mongo,
        host: Some("127.0.0.1".into()), port: Some(27017), user: None, password: None,
        database: Some("e2e_mongo".into()), file_path: None, color: None, read_only: false,
        perm: None, group: None, plugin: None, ssh: None,
    };
    service.connect(info.clone()).await.unwrap();
    let n = service.mongo_count("m", Some("e2e_mongo"), "e2e_users").await.unwrap();
    println!("e2e_users count = {n}");
    let inserted = service.mongo_import_docs("m", Some("e2e_mongo"), "e2e_users", r#"[{"_id": "sj-y1", "k": "v"}]"#).await;
    println!("insert => {inserted:?}");
    let n2 = service.mongo_count("m", Some("e2e_mongo"), "e2e_users").await.unwrap();
    println!("after insert count = {n2}");
    let (docs, _) = service.mongo_sample("m", Some("e2e_mongo"), "e2e_users", None, 10, 0).await.unwrap();
    println!("sample: {docs:?}");
    // 复现 transfer_collection:第二条连接 + 迁移
    let mut info2 = info.clone();
    info2.id = "m2".into();
    info2.database = Some("e2e_mongo".into());
    service.save_connection(info2.clone()).unwrap();
    service.connect(info2).await.unwrap();
    let r = service.transfer_collection("m", "m2", Some("e2e_mongo"), Some("e2e_mongo"), "e2e_users", "e2e_users_copy", true, true).await;
    println!("transfer => {r:?}");
    let n = service.mongo_count("m2", Some("e2e_mongo"), "e2e_users_copy").await.unwrap();
    println!("dst count = {n}");
}
