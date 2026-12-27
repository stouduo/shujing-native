//! 参考设计中的多标签、行详情、工具菜单与 SQL 结果。全部使用内存夹具。
use super::*;

fn sample() -> ShujingApp {
    let names: Vec<_> = (1..=10).map(|n| format!("orders_{n:02}")).collect();
    let mut tabs: Vec<_> = names
        .iter()
        .map(|name| {
            let mut t = stub_tab(name, name);
            if let TabKind::Table(data) = &mut t.kind {
                data.database = Some("main".into());
            }
            t
        })
        .collect();
    let TabKind::Table(t) = &mut tabs[9].kind else {
        unreachable!()
    };
    for (key, ty) in [
        ("id", "INTEGER"),
        ("customer", "TEXT"),
        ("region", "TEXT"),
        ("amount", "REAL"),
        ("status", "TEXT"),
        ("note", "TEXT"),
    ] {
        t.columns.push(key.into());
        t.col_types.insert(key.into(), ty.into());
    }
    t.pk_cols.push("id".into());
    t.total = Some(1000);
    t.rows = (1..=100)
        .map(|i| {
            vec![
                Some((100000 + i).to_string()),
                Some(["郑新", "林晓", "陈思远", "王欣", "顾文博", "周雨桐"][i % 6].to_owned()),
                Some(["西南", "华东", "华南", "华北"][i % 4].to_owned()),
                Some(format!("{:.2}", (i * 1379 + 2570) as f64 / 100.)),
                Some(["已退款", "已完成", "运输中", "待付款", "已完成"][i % 5].to_owned()),
                (i % 7 != 0).then(|| format!("SJC-10-{i:06}")),
            ]
        })
        .collect();
    t.selected = Some((4, 1));
    t.detail = true;
    t.page_size = 100;
    let (mut q, ..) = query_view_fixture();
    q.database = Some("main".into());
    q.sql = "SELECT\n    region,\n    COUNT(*) AS order_count,\n    ROUND(SUM(amount), 2) AS total_amount,\n    ROUND(AVG(amount), 2) AS avg_amount\nFROM orders_all\nWHERE status = '已完成'\nGROUP BY region\nORDER BY total_amount DESC;".to_owned();
    let r = &mut q.results[0];
    r.columns = ["region", "order_count", "total_amount", "avg_amount"]
        .map(String::from)
        .to_vec();
    r.column_types = ["TEXT", "INTEGER", "REAL", "REAL"]
        .map(String::from)
        .to_vec();
    let values = [
        ("华东", 1068, 1053846.18),
        ("华北", 727, 713384.72),
        ("华南", 717, 708833.72),
        ("西南", 556, 546743.79),
        ("华中", 358, 360476.07),
        ("东北", 258, 251644.0),
        ("港澳", 158, 156500.92),
        ("西北", 158, 151110.6),
    ];
    r.rows = Arc::new(
        values
            .into_iter()
            .map(|(name, count, total)| {
                vec![
                    Some(name.to_owned()),
                    Some(count.to_string()),
                    Some(format!("{total:.2}")),
                    Some(format!("{:.2}", total / count as f64)),
                ]
            })
            .collect(),
    );
    tabs.push(Tab {
        id: "sales".into(),
        title: "地区销售汇总".into(),
        kind: TabKind::Query(q),
    });
    let mut app = test_app(tabs, 9);
    let mut conn = app.conns[1].clone();
    conn.id = "c1".into();
    conn.name = "本地数据库".into();
    app.conns = std::rc::Rc::new(vec![conn]);
    let mut objects: Vec<_> = names
        .into_iter()
        .map(|name| shujing_core::TableMeta {
            name,
            kind: "table".into(),
            owner: None,
        })
        .collect();
    objects.push(shujing_core::TableMeta {
        name: "orders_all".into(),
        kind: "view".into(),
        owner: None,
    });
    app.trees.insert(
        "c1".into(),
        ConnTree {
            online: true,
            expanded_db: Some("main".into()),
            databases: vec!["main".into()],
            tables_by_db: HashMap::from([("main".into(), objects.into())]),
            ..Default::default()
        },
    );
    app
}

fn window(dark: bool, query: bool) -> Harness<'static, ShujingApp> {
    let mut app = sample();
    if query {
        app.active_tab = 10;
    }
    app.auto_connect_done = true;
    app.update_check_done = true;
    let mut h = Harness::builder()
        .with_size(egui::vec2(1440., 900.))
        .with_pixels_per_point(2.)
        .build_eframe(move |cc| {
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(dark);
            crate::theme::apply(&cc.egui_ctx);
            app.dark_mode = dark;
            app
        });
    h.run_steps(8);
    h
}

fn capture(h: &mut Harness<'_, ShujingApp>, name: &str) {
    std::fs::create_dir_all("/tmp/shujing_ui").unwrap();
    h.render()
        .unwrap()
        .save(format!("/tmp/shujing_ui/{name}.png"))
        .unwrap();
}

#[test]
fn workbench_active_tab_and_inspector() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = window(false, false);
    let tab = node_rect(&h.get_by_label("标签 · orders_10"));
    assert!(tab.left() >= 236. && tab.right() < node_rect(&h.get_by_label("管理")).left());
    capture(&mut h, "workbench_table");
    h.get_by_label("下一行").simulate_click();
    h.run_steps(3);
    assert_eq!(
        h.state().tabs[9].table_data().unwrap().selected,
        Some((5, 1))
    );
    let pos = node_rect(&value_node(&h, "JSON")).center();
    click_at(&mut h, pos);
    h.run_steps(3);
    let copy = node_rect(&h.get_by_label("复制 JSON")).center();
    let text = click_and_read(&mut h, copy);
    let data: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(data["id"], "100006");
    assert!(text.find("\"id\"").unwrap() < text.find("\"amount\"").unwrap());
    h.get_by_label("工具箱").simulate_click();
    h.run_steps(5);
    capture(&mut h, "workbench_tools");
    assert!(h.query_by_label("HTTP 客户端").is_some());
    assert!(h.query_by_label("数据对比…").is_none());
}

#[test]
fn workbench_query_bars() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = window(true, true);
    h.get_by_label("数据条").simulate_click();
    h.run_steps(4);
    h.get_by_label("total_amount").simulate_click();
    h.run_steps(5);
    capture(&mut h, "workbench_query");
    h.get_by_label("数据条").simulate_click();
    h.run_steps(4);
    h.get_by_label("关闭").simulate_click();
    h.run_steps(3);
    assert!(h.query_by_label("total_amount").is_none());
}

#[test]
fn workbench_status_dots_follow_settings() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = window(false, false);
    let original = crate::theme::status_dots();
    for expected in [!original, original] {
        h.get_by_label("设置").simulate_click();
        h.run_steps(4);
        h.get_by_label("状态色标").simulate_click();
        h.run_steps(4);
        assert_eq!(
            crate::theme::status_dot("status", Some("已完成")).is_some(),
            expected
        );
        assert!(crate::theme::status_dot("other", Some("已完成")).is_none());
        let path = h.state().config_dir.join("settings.json");
        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(settings["statusDots"], expected);
    }
}

#[test]
fn workbench_graphite_compact() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use crate::theme;
    let old = (theme::preset_idx(), theme::density_idx());
    theme::set_preset(0);
    theme::set_density(1);
    let mut h = window(true, false);
    capture(&mut h, "workbench_graphite");
    let active = node_rect(&h.get_by_label("标签 · orders_10"));
    let menu = node_rect(&h.get_by_label("管理"));
    let tools = node_rect(&h.get_by_label("工具箱"));
    let settings = node_rect(&h.get_by_label("设置"));
    h.get_by_label("设置").simulate_click();
    h.run_steps(5);
    capture(&mut h, "workbench_graphite_settings");
    let first = node_rect(&h.get_by_label("切换浅色模式"));
    for name in ["紧凑行高", "状态色标", "全部设置…"] {
        assert_eq!(node_rect(&h.get_by_label(name)).x_range(), first.x_range());
    }
    h.get_by_label("工具箱").simulate_click();
    h.run_steps(5);
    capture(&mut h, "workbench_graphite_tools");
    let last_tool = node_rect(&h.get_by_label("图片转换"));
    assert!(last_tool.bottom() < 896. && last_tool.right() < tools.right());
    assert_eq!(
        last_tool.x_range(),
        node_rect(&h.get_by_label("HTTP 客户端")).x_range()
    );
    theme::set_preset(old.0);
    theme::set_density(old.1);
    assert!(active.right() < menu.left());
    assert_eq!(tools.y_range(), settings.y_range());
    assert!(menu.right() < tools.left() && tools.right() <= settings.left());
    assert!(settings.right() <= 1440. && settings.width() <= 30.);
}

#[test]
fn workbench_icon_menus_survive_collapsed_sidebar() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = workspace::shell_harness(sample());
    h.get_by_label("收起侧栏").simulate_click();
    h.run_steps(4);
    assert!(h.query_by_label("显示侧栏").is_some());
    let tools = node_rect(&h.get_by_label("工具箱"));
    let settings = node_rect(&h.get_by_label("设置"));
    assert!(tools.right() < settings.left() && settings.top() < 20.);
    h.get_by_label("工具箱").simulate_click();
    h.run_steps(4);
    h.get_by_label("图片转换").simulate_click();
    h.run_steps(4);
    let app = h.state();
    assert!(matches!(
        &app.tabs[app.active_tab].kind,
        TabKind::Tool(crate::toolbox::Tool::Img)
    ));
    h.get_by_label("设置").simulate_click();
    h.run_steps(4);
    assert!(h.query_by_label("全部设置…").is_some());
}

#[test]
fn workbench_connection_type_picker() {
    use egui::accesskit::Role;
    use shujing_core::DbType;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for dark in [false, true] {
        let mut h = window(dark, false);
        h.set_size(egui::vec2(1024., 640.));
        h.run_steps(4);
        h.get_by_label("新建连接").simulate_click();
        h.run_steps(3);
        h.state_mut().conn_modal.as_mut().unwrap().db_type = DbType::Plugin;
        h.run_steps(6);
        let field = node_rect(&h.get_by_role_and_label(Role::ComboBox, "Plugin"));
        click_at(&mut h, field.center());
        h.run_steps(5);
        capture(
            &mut h,
            if dark {
                "conn_type_picker_dark"
            } else {
                "conn_type_picker"
            },
        );

        let mut rows = Vec::new();
        for label in [
            "MySQL",
            "SQLite",
            "DuckDB",
            "PostgreSQL",
            "Redis",
            "MongoDB",
            "SQL Server",
            "ClickHouse",
            "Kafka",
            "RabbitMQ",
            "MQTT",
            "Nacos",
            "Consul",
            "etcd",
            "Plugin",
        ] {
            let cell = node_rect(&h.get_by_role_and_label(Role::Button, label));
            assert!(
                cell.left() >= field.left() && cell.right() <= field.right() + 0.5,
                "{label} 超出下拉框边界 {field:?} {cell:?}"
            );
            assert!(
                cell.top() > field.bottom() && cell.bottom() <= 640.,
                "{label} 不可见 {cell:?}"
            );
            rows.push(cell);
        }
        for (idx, cell) in rows.iter().enumerate() {
            assert!((cell.left() - rows[idx % 3].left()).abs() < 0.5);
            assert!((cell.top() - rows[idx / 3 * 3].top()).abs() < 0.5);
            if idx > 0 {
                assert!(!cell.shrink(1.).intersects(rows[idx - 1]));
            }
        }
        click_at(&mut h, rows[3].center());
        h.run_steps(4);
        let m = h.state().conn_modal.as_ref().unwrap();
        assert_eq!(m.db_type, DbType::Postgres);
        assert_eq!(m.port, "5432");
        assert!(h.query_by_label("Plugin").is_none());
        h.state_mut().conn_modal.as_mut().unwrap().port = "23456".into();
        let field = node_rect(&h.get_by_role_and_label(Role::ComboBox, "PostgreSQL"));
        click_at(&mut h, field.center());
        h.run_steps(4);
        let last = node_rect(&h.get_by_role_and_label(Role::Button, "Plugin"));
        click_at(&mut h, last.center());
        h.run_steps(4);
        let m = h.state().conn_modal.as_ref().unwrap();
        assert_eq!(m.db_type, DbType::Plugin);
        assert_eq!(m.port, "23456");
        let field = node_rect(&h.get_by_role_and_label(Role::ComboBox, "Plugin"));
        click_at(&mut h, field.center());
        h.run_steps(3);
        h.press_key(egui::Key::Escape);
        h.run_steps(3);
        assert!(h.query_by_label("PostgreSQL").is_none());
        assert!(h.state().conn_modal.is_some());
    }
}

#[test]
fn workbench_sidebar_collapse() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = window(true, false);
    let has = |app: &ShujingApp, kind: &str| app.sidebar_rows.iter().any(|r| r.kind == kind);
    let conn = sidebar_row_rect(&h.state().sidebar_rows, "conn", 0);
    let name = egui::pos2(conn.left() + 50., conn.center().y);
    let arrow = egui::pos2(conn.left() + crate::sidebar::tree_glyph(0), conn.center().y);
    let tabs = h.state().tabs.len();
    assert!(has(h.state(), "table"));
    click_at(&mut h, name);
    assert!(!has(h.state(), "db") && !has(h.state(), "table"));
    let tree = &h.state().trees["c1"];
    assert!(tree.online && tree.collapsed);
    assert_eq!(tree.expanded_db.as_deref(), Some("main"));
    assert_eq!(tree.tables_by_db["main"].tables().len(), 10);
    assert_eq!(h.state().tabs.len(), tabs);
    capture(&mut h, "workbench_sidebar_collapsed");

    // 搜索显示命中的库；搜索结果可独立折叠，退出后恢复原状态。
    h.state_mut().table_filter = "orders_01".into();
    h.run_steps(3);
    assert!(has(h.state(), "table"));
    let db = sidebar_row_rect(&h.state().sidebar_rows, "searchdb", 0);
    click_at(&mut h, db.center());
    assert!(!has(h.state(), "table"));
    click_at(&mut h, db.center());
    assert!(has(h.state(), "table"));
    h.state_mut().table_filter.clear();
    h.run_steps(3);
    assert!(!has(h.state(), "db"));

    click_at(&mut h, arrow);
    assert!(has(h.state(), "db") && has(h.state(), "table"));
    assert!(!h.state().trees["c1"].loading);
    let db = sidebar_row_rect(&h.state().sidebar_rows, "db", 0);
    click_at(&mut h, db.center());
    assert!(has(h.state(), "dbcol") && !has(h.state(), "table"));
    h.state()
        .event_tx
        .send(BgEvent::DatabasesLoaded {
            conn_id: "c1".into(),
            databases: vec!["main".into()],
        })
        .unwrap();
    h.run_steps(3);
    assert!(h.state().trees["c1"].expanded_db.is_none());
    click_at(&mut h, conn.center());
    assert!(!has(h.state(), "dbcol"));
    click_at(&mut h, name);
    assert!(has(h.state(), "dbcol") && !has(h.state(), "table"));
    let db = sidebar_row_rect(&h.state().sidebar_rows, "dbcol", 0);
    click_at(&mut h, db.center());
    assert!(has(h.state(), "db"));
    assert_eq!(h.state().trees["c1"].expanded_db.as_deref(), Some("main"));
    click_at(&mut h, egui::pos2(conn.right() - 12., conn.center().y));
    assert!(h.state().db_filter.is_some());
    assert!(!h.state().trees["c1"].collapsed);
}
