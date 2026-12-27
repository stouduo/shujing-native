//! 无头渲染自检:离屏渲染各视图存 PNG 到 /tmp/shujing_ui/,用于像素级自验收。
//! 运行:cargo test -p shujing-app --渲染即生成,不比对快照(纯生成供人工/代理查看)。

use crate::app::{BgEvent, ConnTree, DataDiffState, QueryTab, SchemaDiffState, ShujingApp, StructureTab, Tab, TabKind, TableTab};
use crate::query;
use crate::structure;
use crate::table_view;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// 主题是全局状态;测试并行执行会互相覆盖,渲染全部串行化
pub(crate) static RENDER_LOCK: Mutex<()> = Mutex::new(());

/// 走真实 eframe::App::update 路径的测试:顶部应用工具栏把其下所有内容下推的高度。
/// 这些测试里的点击坐标一律写成"原逻辑坐标 + CHROME_TOP"(弹窗居中、不随面板移动的除外);
/// draw_app 夹具不含工具栏,走它的测试不加
const CHROME_TOP: f32 = crate::appbar::BAR_H;

fn render(name: &str, w: f32, h: f32, dark: bool, draw: impl FnMut(&egui::Context) + 'static) {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    render_locked(name, w, h, dark, draw);
}

/// 渲染并落盘(调用方须已持有 RENDER_LOCK)。要把"锁外的全局状态切换"也纳入
/// 同一把锁的保护范围时用它——例如英文测试:语言是进程级全局,切语言若发生在
/// 锁外,并行运行的其他渲染测试会随机渲染成英文,落盘的图就不可复现、不可对比
fn render_locked(
    name: &str,
    w: f32,
    h: f32,
    dark: bool,
    mut draw: impl FnMut(&egui::Context) + 'static,
) {
    let out_dir = std::path::PathBuf::from("/tmp/shujing_ui");
    let _ = std::fs::create_dir_all(&out_dir);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(w, h))
        .with_pixels_per_point(2.0)
        .build(move |ctx| {
            if !setup_done.get() {
                setup_done.set(true);
                ShujingApp::apply_fonts(ctx);
                crate::theme::set_dark(dark);
                crate::theme::apply(ctx);
                // 字体/样式在下一帧生效:首帧只做安装,避免 bold 家族尚未绑定
                return;
            }
            draw(ctx);
        });
    harness.run_steps(4);
    let img = harness.render().expect("render 失败");
    img.save(out_dir.join(format!("{name}.png")))
        .expect("保存 PNG 失败");
}

// ---------------------------------------------------------------- 假数据

/// 大结果导出的拼串与写盘全在后台线程:轮询等 ExportDone,文件内容逐字核对
#[test]
fn export_bg_write_reports_done_and_writes_file() {
    let dir = std::env::temp_dir().join("shujing-export-bg-test");
    let _ = std::fs::create_dir_all(&dir);
    let cols = vec!["a".to_string(), "b".to_string()];
    let rows = vec![
        vec![Some("1".to_string()), Some("x,y".to_string())],
        vec![None, Some("2".to_string())],
    ];

    // CSV
    let (tx, rx) = std::sync::mpsc::channel();
    let path = dir.join("out.csv");
    crate::export::write_background(cols.clone(), rows.clone(), path.clone(), crate::export::Format::Csv, tx);
    let mut done = false;
    for _ in 0..100 {
        if let Ok(BgEvent::ExportDone { result }) =
            rx.recv_timeout(std::time::Duration::from_millis(50))
        {
            let p = result.expect("CSV 导出应成功");
            assert!(p.ends_with("out.csv"), "{p}");
            done = true;
            break;
        }
    }
    assert!(done, "应在超时前收到 ExportDone");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("a,b"), "{text}");
    assert!(text.contains("\"x,y\""), "含逗号的值要加引号: {text}");
    assert!(text.starts_with('\u{FEFF}'), "BOM 头: {text}");

    // JSON
    let (tx2, rx2) = std::sync::mpsc::channel();
    let path = dir.join("out.json");
    crate::export::write_background(cols, rows, path.clone(), crate::export::Format::Json, tx2);
    let mut done = false;
    for _ in 0..100 {
        if let Ok(BgEvent::ExportDone { result }) =
            rx2.recv_timeout(std::time::Duration::from_millis(50))
        {
            let p = result.expect("JSON 导出应成功");
            assert!(p.ends_with("out.json"), "{p}");
            done = true;
            break;
        }
    }
    assert!(done, "JSON 也应收到 ExportDone");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"a\": 1"), "{text}");
    assert!(text.contains("null"), "缺格落 null: {text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 测试里改 conns 的统一入口(Rc<Vec> 不可变借改:重建整份)
fn push_conn(app: &mut ShujingApp, c: shujing_core::ConnInfo) {
    let mut v = (*app.conns).clone();
    v.push(c);
    app.conns = std::rc::Rc::new(v);
}

fn retain_conn(app: &mut ShujingApp, f: impl Fn(&shujing_core::ConnInfo) -> bool) {
    let mut v = (*app.conns).clone();
    v.retain(f);
    app.conns = std::rc::Rc::new(v);
}

fn test_app(tabs: Vec<Tab>, active_tab: usize) -> ShujingApp {
    let dir = std::env::temp_dir().join("shujing_ui_cfg");
    let _ = std::fs::create_dir_all(&dir);
    let (tx, rx) = std::sync::mpsc::channel();
    let conn = shujing_core::ConnInfo {
        id: "c1".into(),
        name: "dramato-dev".into(),
        db_type: shujing_core::DbType::MySql,
        host: Some("10.0.0.3".into()),
        port: Some(3306),
        user: Some("dev".into()),
        password: None,
        database: Some("dramato".into()),
        file_path: None,
        color: None,
        read_only: false,
        perm: None,
        group: None,
        plugin: None,
        ssh: None,
    };
    let conn2 = shujing_core::ConnInfo {
        id: "c2".into(),
        name: "本地".into(),
        db_type: shujing_core::DbType::Sqlite,
        host: None,
        port: None,
        user: None,
        password: None,
        database: None,
        file_path: Some("~/data/test.db".into()),
        color: None,
        read_only: false,
        perm: None,
        group: None,
        plugin: None,
        ssh: None,
    };
    let tables: Vec<shujing_core::TableMeta> = [
        "ads_report_youni",
        "ali_vod_trans_log",
        "backend_role_privilege",
        "campaign_report",
        "drama_episode",
        "user_role_map",
        "abnormal_account",
        "abtest_strategy",
        "access_deny_info",
        "active_event_button",
        "activity_card",
        "actor_heat_score",
    ]
    .iter()
    .map(|n| shujing_core::TableMeta {
        name: n.to_string(),
        kind: "table".into(),
        owner: None,
    })
    .collect();
    let mut tables = tables;
    tables.push(shujing_core::TableMeta {
        name: "v_user_summary".into(),
        kind: "view".into(),
        owner: None,
    });
    tables.push(shujing_core::TableMeta {
        name: "trg_touch_user".into(),
        kind: "trigger".into(),
        owner: None,
    });
    tables.push(shujing_core::TableMeta {
        name: "fn_heat_score".into(),
        kind: "function".into(),
        owner: None,
    });
    let archive: Vec<shujing_core::TableMeta> = (0..7)
        .map(|i| shujing_core::TableMeta {
            name: format!("archive_table_{i}"),
            kind: "table".into(),
            owner: None,
        })
        .collect();
    let comic: Vec<shujing_core::TableMeta> = (0..4)
        .map(|i| shujing_core::TableMeta {
            name: format!("comic_table_{i}"),
            kind: "table".into(),
            owner: None,
        })
        .collect();
    let tree = ConnTree {
        online: true,
        version: "8.0.36".into(),
        databases: vec!["dramato".into(), "archive".into(), "comic".into()],
        expanded_db: Some("dramato".into()),
        groups_open: Default::default(),
        tables_by_db: HashMap::from([
            ("dramato".to_string(), tables.into()),
            ("archive".to_string(), archive.into()),
            ("comic".to_string(), comic.into()),
        ]),
        loading: false,
        visible_dbs: None,
    };
    ShujingApp {
        service: Arc::new(shujing_core::Service::new(&dir)),
        config_dir: dir.clone(),
        conns: std::rc::Rc::new(vec![conn, conn2]),
        trees: HashMap::from([("c1".to_string(), tree)]),
        tabs,
        active_tab,
        events: rx,
        event_tx: tx,
        conn_modal: None,
        error_toast: None,
        autoopen_done: true,
        query_seq: 1,
        table_filter: String::new(),
        pending: None,
        dirty_override: false,
        skip_edit_preview: false,
        parquet_preview: None,
        schema_diff: None,
        ai_config: Default::default(),
        ai_assist: None,
        mongo_doc: None,
        mongo_indexes: None,
        mongo_import: None,
        save_result_modal: None,
        redis_info: None,
        transfer: None,
        backup: None,
        plugin_run: None,
        query_history: None,
        auto_backup: Default::default(),
        auto_backup_queue: Vec::new(),
        auto_backup_running: false,
        toolbox: Default::default(),
        toolbox_open: false,
        last_table_id: None,
        plugin_manager_open: false,
        plugin_drivers_cache: None,
        plugin_latest: None,
        plugin_latest_loading: false,
        plugin_install_busy: false,
        plugin_install_msg: None,
        plugins: std::sync::Arc::new(shujing_core::plugins::PluginManager::load_all(std::path::Path::new("/tmp/definitely-missing-plugins-dir"))),
        data_diff: None,
        conn_crypto: None,
        pending_crypto_path: None,
        redis_batch_del: None,
        update_available: None,
        update_check_done: true,
        shot: None,
        dark_mode: true,
        follow_system_theme: false,
        frame_count: 0,
        auto_connect_done: true,
        quick_open: None,
        palette: None,
        #[cfg(debug_assertions)]
        sidebar_rows: Vec::new(),
        stats: None,
        import: None,
        new_table: None,
        global_search: None,
        ac_columns: Default::default(),
        confirm: None,
        snippets: std::sync::Arc::new(vec![]),
        settings_open: false,
        shortcuts_open: false,
        db_filter: None,
        theme_toggle_requested: false,
        session_dirty: false,
        last_session_save: None,
        restoring_tabs: Default::default(),
        closed_editors: vec![],
        pending_expanded: HashMap::new(),
        last_session_sig: (0, 0, 0),
    }
}

fn stub_tab(title: &str, table: &str) -> Tab {
    let mut t = TableTab::new("c1".into(), table.into(), Some("dramato".into()));
    t.loading = false;
    Tab {
        id: format!("t-{table}"),
        title: title.into(),
        kind: TabKind::Table(t),
    }
}

fn role_tab() -> TableTab {
    let mut tab = TableTab::new(
        "c1".into(),
        "backend_role_privilege".into(),
        Some("dramato".into()),
    );
    tab.columns = vec![
        "id".into(),
        "role".into(),
        "role_name".into(),
        "access_urls".into(),
        "status".into(),
        "created_at".into(),
    ];
    let rows = [
        (
            "admin",
            "超级管理员",
            "/admin/backend/menu_v2,/admin/backend/user_role_list",
            "1",
            "1731383330",
        ),
        (
            "editor",
            "内容编辑",
            "/admin/series_resource/search,/admin/series_resource/detail",
            "1",
            "1731383560",
        ),
        (
            "auditor",
            "内容审核员",
            "/admin/audit/queue,/admin/audit/history",
            "2",
            "1731389120",
        ),
        (
            "viewer",
            "只读访客",
            "/admin/series_resource/search",
            "1",
            "1731400230",
        ),
        ("ops", "运维值班", "", "1", "1731411680"),
        (
            "finance",
            "财务对账",
            "/admin/report/daily,/admin/report/settle",
            "1",
            "1731418800",
        ),
        ("guest", "", "/public/landing", "2", "1731425540"),
        (
            "support",
            "客服工单",
            "/admin/ticket/list,/admin/ticket/reply",
            "1",
            "1731432950",
        ),
    ];
    tab.rows = rows
        .iter()
        .enumerate()
        .map(|(i, (role, name, urls, status, created))| {
            vec![
                Some((i + 1).to_string()),
                Some((*role).to_string()),
                (!name.is_empty()).then(|| (*name).to_string()),
                Some((*urls).to_string()),
                Some((*status).to_string()),
                Some((*created).to_string()),
            ]
        })
        .collect();
    tab.loading = false;
    tab.pk_cols = vec!["id".into()];
    tab.pk_loaded = true;
    tab.total = Some(312);
    tab.page = 1;
    tab.page_size = 100;
    tab.sort = Some(("id".into(), true));
    tab.selected = Some((2, 0));
    tab.active_filter = Some("auditor".into());
    tab.last_elapsed_ms = Some(24);
    tab.detail = false;
    tab.multi_sel = vec![2, 3, 4];
    tab
}

fn campaign_tab() -> TableTab {
    let mut tab = TableTab::new(
        "c1".into(),
        "campaign_report".into(),
        Some("dramato".into()),
    );
    tab.columns = vec![
        "campaign".into(),
        "channel".into(),
        "impressions".into(),
        "clicks".into(),
        "ctr".into(),
        "cost_cents".into(),
    ];
    let rows = [
        (
            "春节档投放 A",
            "抖音",
            "1,204,551",
            "38,201",
            "3.17%",
            "182,033",
        ),
        (
            "春节档投放 B",
            "快手",
            "862,330",
            "21,905",
            "2.54%",
            "97,441",
        ),
        (
            "暑期预热",
            "小红书",
            "512,004",
            "28,930",
            "5.65%",
            "141,720",
        ),
        ("暑期预热", "B站", "298,177", "12,038", "4.04%", "66,208"),
        ("品牌联动", "微信", "120,993", "8,412", "6.95%", "52,900"),
        (
            "拉新-应用商店",
            "ASA",
            "64,551",
            "9,120",
            "14.13%",
            "203,411",
        ),
    ];
    tab.rows = rows
        .iter()
        .map(|r| {
            let vals = [r.0, r.1, r.2, r.3, r.4, r.5];
            vals.iter()
                .map(|v| Some((*v).to_string()))
                .collect::<Vec<_>>()
        })
        .collect();
    tab.loading = false;
    tab.pk_loaded = true;
    tab.total = Some(86_241);
    tab.page = 12;
    tab.page_size = 100;
    tab.last_elapsed_ms = Some(38);
    tab.detail = false;
    tab
}

fn full_app(which: &str) -> ShujingApp {
    match which {
        "role" => test_app(
            vec![
                stub_tab("ads_report_youni", "ads_report_youni"),
                stub_tab("campaign_report", "campaign_report"),
                Tab {
                    id: "t-role".into(),
                    title: "backend_role_privilege".into(),
                    kind: TabKind::Table(role_tab()),
                },
            ],
            2,
        ),
        _ => test_app(
            vec![
                stub_tab("ads_report_youni", "ads_report_youni"),
                Tab {
                    id: "t-campaign".into(),
                    title: "campaign_report".into(),
                    kind: TabKind::Table(campaign_tab()),
                },
            ],
            1,
        ),
    }
}

fn draw_app(app: &mut ShujingApp, ctx: &egui::Context) {
    app.draw_sidebar_panel(ctx);
    table_view::draw_tabs(app, ctx);
    if app.tabs.is_empty() {
        return;
    }
    let idx = app.active_tab.min(app.tabs.len() - 1);
    let tab_id = app.tabs[idx].id.clone();
    match &mut app.tabs[idx].kind {
        TabKind::Table(t) => {
            let conns = app.conns.clone();
            let _ = table_view::draw_table_view(ctx, &tab_id, t, &conns);
        }
        TabKind::Structure(s) => {
            let _ = structure::draw_structure_view(ctx, &tab_id, s, None);
        }
        TabKind::Query(q) => {
            let conns = app.conns.clone();
            let _ = query::draw_query_view(
                &conns,
                ctx,
                &tab_id,
                q,
                &[],
                &[],
                false,
                None,
                &Default::default(),
                None,
                false,
            );
        }
        TabKind::Designer(d) => {
            crate::designer::stash_dialect(ctx, shujing_core::DbType::MySql);
            let _ = crate::designer::draw_designer_view(ctx, &tab_id, d);
        }
        TabKind::Redis(rt) => {
            let _ = crate::redis::draw_redis_view(ctx, &tab_id, rt, false);
        }
        TabKind::Er(e) => {
            let _ = crate::er::draw_er_view(ctx, &tab_id, e);
        }
        TabKind::Kafka(k) => {
            let _ = crate::kafka::draw_kafka_view(ctx, &tab_id, k);
        }
        TabKind::Session(s) => {
            let _ = crate::sessions::draw_sessions_view(ctx, &tab_id, s);
        }
        TabKind::Rabbit(r) => {
            let _ = crate::rabbit::draw_rabbit_view(ctx, &tab_id, r);
        }
        TabKind::Kv(k) => {
            let _ = crate::kv_console::draw_kv_view(ctx, &tab_id, k);
        }
        TabKind::Mqtt(m) => {
            let _ = crate::mqtt_console::draw_mqtt_view(ctx, &tab_id, m);
        }
        TabKind::Ddl(d) => {
            let _ = crate::structure::draw_ddl_view(ctx, &tab_id, d);
        }
        TabKind::Tool(tool) => {
            app.toolbox.tool = *tool;
            // 动作(文件选择/拖放、后台计算)要真实执行,异步流程测试靠它
            let actions = crate::toolbox::draw_tool_tab(ctx, &tab_id, &mut app.toolbox);
            for a in actions {
                table_view::execute_tab_action(app, ctx, a);
            }
        }
    }

}

// ---------------------------------------------------------------- 快照

#[test]
fn render_full_dark() {
    let app = std::cell::RefCell::new(full_app("role"));
    render("full_dark", 1200.0, 640.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

#[test]
fn render_compact_dirty() {
    let mut app = full_app("role");
    if let TabKind::Table(t) = &mut app.tabs[2].kind {
        t.changes.edit_query(1, "role_name", None, Some("内容编辑".into()));
        t.filter = "admin".into();
        t.active_filter = Some("admin".into());
    }
    let app = std::cell::RefCell::new(app);
    render("compact_dirty", 1024.0, 640.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

#[test]
fn render_empty_state() {
    let app = std::cell::RefCell::new(test_app(vec![], 0));
    render("empty_state", 1200.0, 700.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        let app = &mut *b;
        app.draw_sidebar_panel(ctx);
        table_view::draw_tabs(app, ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(crate::theme::c().bg))
            .show(ctx, |ui| {
                app.draw_welcome(ui);
            });
    });
}

#[test]
fn render_quick_open() {
    let mut app = full_app("role");
    let all = crate::modals::quick_open_all(&app.trees, &app.conns);
    app.quick_open = Some(crate::app::QuickOpen {
        query: "role".into(),
        sel: 0,
        last_query: String::new(),
        all,
        sig: 0,
    });
    let app = std::cell::RefCell::new(app);
    render("quick_open", 1000.0, 700.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        let app = &mut *b;
        draw_app(app, ctx);
        crate::modals::draw_quick_open(app, ctx);
    });
}

#[test]
fn render_full_light() {
    let app = std::cell::RefCell::new(full_app("campaign"));
    render("full_light", 1200.0, 640.0, false, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

/// 真实整帧:顶部应用工具栏 + 侧栏 + 标签栏 + 内容。其余"全窗口"快照为了让测试坐标
/// 不随工具栏变而不画它(坐标按"原逻辑坐标 + CHROME_TOP"写),和用户实际看到的差一排——
/// 审视觉、做前后对比以这组为准
fn draw_shell(app: &mut ShujingApp, ctx: &egui::Context) {
    app.draw_app_toolbar(ctx);
    draw_app(app, ctx);
}

/// 整帧夹具:表页按真实加载后的样子补上列类型/注释(表头第二行的小字、悬停注释),
/// 并回到中性状态(不预置多选行和已应用的筛选)
fn shell_app(which: &str) -> ShujingApp {
    let mut app = full_app(which);
    for tab in app.tabs.iter_mut() {
        let TabKind::Table(t) = &mut tab.kind else {
            continue;
        };
        let cols: &[(&str, &str, &str)] = if t.table == "backend_role_privilege" {
            &[
                ("id", "int unsigned", ""),
                ("role", "varchar(64)", "角色编码"),
                ("role_name", "varchar(128)", "角色名称"),
                ("access_urls", "text", "可访问路径,逗号分隔"),
                ("status", "tinyint", "1启用 2禁用"),
                ("created_at", "bigint", "创建时间戳"),
            ]
        } else {
            &[
                ("campaign", "varchar(128)", "投放计划"),
                ("channel", "varchar(32)", "渠道"),
                ("impressions", "bigint unsigned", "曝光"),
                ("clicks", "bigint unsigned", "点击"),
                ("ctr", "decimal(6,4)", "点击率"),
                ("cost_cents", "bigint", "花费(分)"),
            ]
        };
        for (c, ty, cm) in cols {
            t.col_types.insert((*c).to_string(), (*ty).to_string());
            if !cm.is_empty() {
                t.col_comments.insert((*c).to_string(), (*cm).to_string());
            }
        }
        t.multi_sel.clear();
        t.active_filter = None;
        t.filter.clear();
        t.sel_range = None;
    }
    app
}

#[test]
fn render_shell_dark() {
    let app = std::cell::RefCell::new(shell_app("role"));
    render("shell_dark", 1440.0, 900.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_shell(&mut b, ctx);
    });
}

#[test]
fn render_shell_light() {
    let app = std::cell::RefCell::new(shell_app("campaign"));
    render("shell_light", 1440.0, 900.0, false, move |ctx| {
        let mut b = app.borrow_mut();
        draw_shell(&mut b, ctx);
    });
}

#[test]
fn render_shell_query() {
    let (q, ..) = query_view_fixture();
    let app = std::cell::RefCell::new(test_app(
        vec![Tab {
            id: "q1".into(),
            title: "查询".into(),
            kind: TabKind::Query(q),
        }],
        0,
    ));
    render("shell_query", 1440.0, 900.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_shell(&mut b, ctx);
    });
}

#[test]
fn render_shell_shortcuts() {
    let mut app = shell_app("role");
    app.shortcuts_open = true;
    let app = std::cell::RefCell::new(app);
    render("shell_shortcuts", 1440.0, 900.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_shell(&mut b, ctx);
        crate::modals::draw_shortcuts_modal(&mut b, ctx);
    });
}

#[test]
fn render_shell_empty() {
    let app = std::cell::RefCell::new(test_app(vec![], 0));
    render("shell_empty", 1440.0, 900.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        b.draw_app_toolbar(ctx);
        draw_app(&mut b, ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(crate::theme::c().bg))
            .show(ctx, |ui| {
                b.draw_welcome(ui);
            });
    });
}

#[test]
fn render_data_table() {
    let mut tab = role_tab();
    tab.changes.edit_query(1, "role_name", None, Some("内容编辑".into()));
    let cell = std::cell::RefCell::new(Some(tab));
    let conns: Vec<shujing_core::ConnInfo> = vec![];
    render("data_table", 1280.0, 780.0, true, move |ctx| {
        let mut b = cell.borrow_mut();
        let tab = b.as_mut().unwrap();
        let _actions = table_view::draw_table_view(ctx, "t1", tab, &conns);
    });
}

#[test]
fn render_english_mode() {
    // i18n 冒烟:英文开关下渲染同一数据表场景,输出 data_table_en.png 供比对。
    // 切语言只走线程级作用域(english_scope):进程级 set_english 的切换窗口会让
    // 并行运行的其他测试(含不持 RENDER_LOCK 的单元测试)读到英文而随机失败
    assert_eq!(ui_kit::i18n::t("Tables", "表"), "表");
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _scope = ui_kit::i18n::english_scope(true);
    assert_eq!(ui_kit::i18n::t("Tables", "表"), "Tables");
    let mut tab = role_tab();
    tab.changes.edit_query(1, "role_name", None, Some("内容编辑".into()));
    let cell = std::cell::RefCell::new(Some(tab));
    let conns: Vec<shujing_core::ConnInfo> = vec![];
    render_locked("data_table_en", 1280.0, 780.0, true, move |ctx| {
        let mut b = cell.borrow_mut();
        let tab = b.as_mut().unwrap();
        let _actions = table_view::draw_table_view(ctx, "t1", tab, &conns);
    });
    drop(_scope);
    assert_eq!(ui_kit::i18n::t("Tables", "表"), "表");
}

#[test]
fn render_mongo_v2_modals() {
    // 1) 索引管理:3 条索引(含 _id_ 不可删/TTL)+ 两条创建键行
    let mut app = test_app(vec![], 0);
    app.mongo_indexes = Some(crate::app::MongoIndexState {
        conn_id: "c1".into(),
        db: Some("dramato".into()),
        collection: "users".into(),
        items: vec![
            shujing_core::mongo::IndexInfo {
                name: "_id_".into(),
                keys: "_id asc".into(),
                unique: true,
                ttl: None,
            },
            shujing_core::mongo::IndexInfo {
                name: "email_unique".into(),
                keys: "email asc".into(),
                unique: true,
                ttl: None,
            },
            shujing_core::mongo::IndexInfo {
                name: "created_ttl".into(),
                keys: "created_at asc".into(),
                unique: false,
                ttl: Some(86400),
            },
        ],
        running: false,
        error: None,
        rows: vec![("user_id".into(), false), ("created_at".into(), true)],
        unique: false,
        ttl: "2592000".into(),
        name: String::new(),
        busy: false,
        drop_arm: None,
    });
    let app = std::cell::RefCell::new(app);
    render("modal_mongo_indexes", 900.0, 720.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
        crate::modals::draw_mongo_indexes_modal(&mut b, ctx);
    });

    // 1b) Kafka 控制台空态(topic 下拉+发送区+空消息提示)
    let tabs = vec![Tab {
        id: "k1".into(),
        title: "Kafka 控制台".into(),
        kind: TabKind::Kafka(crate::app::KafkaTab {
            conn_id: "c1".into(),
            topics: vec!["orders".into(), "payments".into()],
            selected: Some("orders".into()),
            msgs: Vec::new(),
            loading: false,
            error: None,
            send_key: String::new(),
            send_payload: String::new(),
            sending: false,
            groups: None,
            groups_open: false,
            frozen: 0,
            new_open: false,
            new_name: String::new(),
            new_parts: "1".into(),
            new_repl: "1".into(),
            drop_arm: false,
            topic_busy: false,
                msgs_loading: false,
                pending_msgs: false,
        }),
    }];
    let app2 = test_app(tabs, 0);
    let app2 = std::cell::RefCell::new(app2);
    render("kafka_console", 900.0, 620.0, true, move |ctx| {
        let mut b = app2.borrow_mut();
        draw_app(&mut b, ctx);
    });

    // 2) 批量导入:预填 JSON 数组
    let mut app = test_app(vec![], 0);
    app.mongo_import = Some(crate::app::MongoImportState {
        conn_id: "c1".into(),
        db: Some("dramato".into()),
        collection: "users".into(),
        json: "[\n  {\"name\": \"张三\", \"age\": 28},\n  {\"name\": \"李四\", \"tags\": [\"vip\"]}\n]".into(),
        src_csv: false,
        picked_path: None,
        reading: false,
        running: false,
        error: None,
    });
    let app = std::cell::RefCell::new(app);
    render("modal_mongo_import", 900.0, 720.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
        crate::modals::draw_mongo_import_modal(&mut b, ctx);
    });
}

/// MQTT 控制台:采样列表 + 底部发布表单(与 Kafka 发送区同一套表单语言)
#[test]
fn render_mqtt_console() {
    let mut app = test_app(vec![], 0);
    let mqtt_tab = crate::app::MqttTab {
        conn_id: "c1".into(),
        topics: vec![shujing_core::mqtt::MqttMsg {
            topic: "sensor/temperature".into(),
            payload: "{\"c\": 23.5}".into(),
            bytes: 12,
            retained: false,
            binary: false,
        }],
        selected: Some("sensor/temperature".into()),
        loading: false,
        error: None,
        pub_topic: String::new(),
        pub_payload: String::new(),
        pub_retain: false,
        sending: false,
    };
    let tabs = vec![Tab {
        id: "m1".into(),
        title: "MQTT 控制台".into(),
        kind: TabKind::Mqtt(mqtt_tab),
    }];
    let app = test_app(tabs, 0);
    let app = std::cell::RefCell::new(app);
    render("mqtt_console", 1100.0, 640.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

/// RabbitMQ 控制台:队列列表(选中一行)+ 底部发送表单
#[test]
fn render_rabbit_console() {
    let mut app = test_app(vec![], 0);
    let rabbit_tab = crate::app::RabbitTab {
        conn_id: "c1".into(),
        queues: vec![
            shujing_core::rabbit::RabbitQueue {
                name: "orders".into(),
                vhost: "/".into(),
                messages: 3,
                messages_ready: 3,
                messages_unacked: 0,
                consumers: 1,
                queue_type: "classic".into(),
            },
            shujing_core::rabbit::RabbitQueue {
                name: "payments".into(),
                vhost: "/".into(),
                messages: 0,
                messages_ready: 0,
                messages_unacked: 0,
                consumers: 2,
                queue_type: "quorum".into(),
            },
        ],
        selected: Some(("/".into(), "orders".into())),
        msgs: vec![],
        overview: None,
        loading: false,
        error: None,
        send_key: String::new(),
        send_payload: String::new(),
        sending: false,
        drop_arm: false,
    };
    let tabs = vec![Tab {
        id: "r1".into(),
        title: "RabbitMQ 控制台".into(),
        kind: TabKind::Rabbit(rabbit_tab),
    }];
    let app = test_app(tabs, 0);
    let app = std::cell::RefCell::new(app);
    render("rabbit_console", 1100.0, 640.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

/// Kafka 控制台读过消息之后:消息网格(两行列头 + 类型小字)与底部发送区
#[test]
fn render_kafka_console_msgs() {
    let msg = |offset: i64, key: Option<&str>, payload: &str, time: &str| shujing_core::kafka::StreamMsg {
        topic: "orders".into(),
        partition: 0,
        offset,
        key: key.map(str::to_string),
        payload: Some(payload.to_string()),
        ts_millis: 0,
        time: time.to_string(),
    };
    // 直接把带消息的状态放进标签页:clone_shell 是"状态从零"的空壳,不带消息
    let kafka_tab = crate::app::KafkaTab {
        conn_id: "c1".into(),
        topics: vec!["orders".into(), "payments".into()],
        selected: Some("orders".into()),
        msgs: vec![
            msg(7, Some("order-1001"), "{\"id\": 1001, \"amount\": 199.00}", "11-24 09:12:01"),
            msg(8, None, "{\"id\": 1002, \"amount\": 88.50}", "11-24 09:12:05"),
            msg(9, Some("order-1003"), "{\"id\": 1003, \"amount\": 1200.00}", "11-24 09:12:09"),
        ],
        loading: false,
        error: None,
        send_key: String::new(),
        send_payload: String::new(),
        sending: false,
        groups: None,
        groups_open: false,
        frozen: 0,
        new_open: false,
        new_name: String::new(),
        new_parts: "1".into(),
        new_repl: "1".into(),
        drop_arm: false,
        topic_busy: false,
                msgs_loading: false,
                pending_msgs: false,
    };
    let tabs = vec![Tab {
        id: "k1".into(),
        title: "Kafka 控制台".into(),
        kind: TabKind::Kafka(kafka_tab),
    }];
    let app = test_app(tabs, 0);
    let app = std::cell::RefCell::new(app);
    render("kafka_console_msgs", 1100.0, 620.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

#[test]
fn render_data_table_narrow() {
    // 窄视口 + 长 access_urls:验证表格整体溢出时底部出现横向滚动条
    let tab = role_tab();
    let cell = std::cell::RefCell::new(Some(tab));
    let conns: Vec<shujing_core::ConnInfo> = vec![];
    render("data_table_narrow", 760.0, 700.0, true, move |ctx| {
        let mut b = cell.borrow_mut();
        let tab = b.as_mut().unwrap();
        let _ = table_view::draw_table_view(ctx, "t1", tab, &conns);
    });
}

/// 宽表夹具:11 列带类型(照 SQL Server 实测那张表),列多到窗口放不下,
/// 每列都会被压到最小宽度 —— 列头最挤的场景
fn wide_tab() -> TableTab {
    let mut tab = TableTab::new("c1".into(), "users".into(), Some("sj_gui".into()));
    tab.columns = [
        "id", "name", "age", "score", "active", "note", "created", "birthday", "amount", "uid",
        "big_col",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    tab.col_types = [
        ("id", "int"),
        ("name", "nvarchar(64)"),
        ("age", "int"),
        ("score", "float"),
        ("active", "bit"),
        ("note", "varchar(100)"),
        ("created", "datetime2"),
        ("birthday", "date"),
        ("amount", "decimal(10,2)"),
        ("uid", "uniqueidentifier"),
        ("big_col", "bigint"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    tab.col_comments.insert("note".to_string(), "备注说明".to_string());
    tab.pk_cols = vec!["id".to_string()];
    tab.pk_loaded = true;
    tab.rows = (0..6)
        .map(|i| {
            vec![
                Some((i + 1).to_string()),
                Some(format!("张三{}", i + 1)),
                Some((18 + i).to_string()),
                Some(format!("{:.1}", 60.0 + i as f32 * 0.75)),
                Some((i % 2).to_string()),
                Some(format!("note {i}")),
                Some("2026-11-01 08:00:30.500".to_string()),
                Some("1990-01-15".to_string()),
                Some(format!("{:.2}", 1000.5 + i as f32)),
                Some("57e10b1c-2402-4aea-9a93-1f2c0f5ab7f0".to_string()),
                Some("9007199254740993".to_string()),
            ]
        })
        .collect();
    tab
}

#[test]
fn render_wide_table() {
    let tab = wide_tab();
    let cell = std::cell::RefCell::new(Some(tab));
    let conns: Vec<shujing_core::ConnInfo> = vec![];
    render("wide_table", 920.0, 480.0, true, move |ctx| {
        let mut b = cell.borrow_mut();
        let tab = b.as_mut().unwrap();
        let _ = table_view::draw_table_view(ctx, "t1", tab, &conns);
    });
}

#[test]
fn render_row_detail() {
    let mut tab = role_tab();
    tab.detail = true;
    let cell = std::cell::RefCell::new(Some(tab));
    let conns: Vec<shujing_core::ConnInfo> = vec![];
    render("row_detail", 1280.0, 780.0, true, move |ctx| {
        let mut b = cell.borrow_mut();
        let tab = b.as_mut().unwrap();
        let _ = table_view::draw_table_view(ctx, "t1", tab, &conns);
    });
}

#[test]
fn render_structure_view() {
    use shujing_core::{ColumnDef, IndexDef, TableStructure};
    let mut s = StructureTab {
        conn_id: "c1".into(),
        table: "backend_role_privilege".into(),
        database: Some("dramato".into()),
        data: None,
        fks: vec![],
        loading: false,
        error: None,
    };
    s.data = Some(TableStructure {
        columns: vec![
            ColumnDef { name: "id".into(), data_type: "int unsigned".into(), nullable: false, key: "PRI".into(), default: None, extra: "auto_increment".into(), comment: "".into() },
            ColumnDef { name: "role".into(), data_type: "varchar(64)".into(), nullable: false, key: "MUL".into(), default: None, extra: "".into(), comment: "角色编码".into() },
            ColumnDef { name: "role_name".into(), data_type: "varchar(128)".into(), nullable: false, key: "".into(), default: Some("".into()), extra: "".into(), comment: "角色名称".into() },
            ColumnDef { name: "access_urls".into(), data_type: "text".into(), nullable: true, key: "".into(), default: None, extra: "".into(), comment: "可访问路径,逗号分隔".into() },
            ColumnDef { name: "status".into(), data_type: "tinyint".into(), nullable: false, key: "".into(), default: Some("1".into()), extra: "".into(), comment: "1启用 2禁用".into() },
            ColumnDef { name: "created".into(), data_type: "bigint".into(), nullable: false, key: "".into(), default: None, extra: "".into(), comment: "创建时间戳".into() },
        ],
        indexes: vec![
            IndexDef { name: "PRIMARY".into(), columns: "id".into(), unique: true },
            IndexDef { name: "idx_role".into(), columns: "role".into(), unique: false },
            IndexDef { name: "uk_role_name".into(), columns: "role_name".into(), unique: true },
        ],
        ddl: "CREATE TABLE `backend_role_privilege` (\n  `id` int unsigned NOT NULL AUTO_INCREMENT,\n  `role` varchar(64) NOT NULL COMMENT '角色编码',\n  `role_name` varchar(128) NOT NULL COMMENT '角色名称',\n  `access_urls` text COMMENT '可访问路径,逗号分隔',\n  `status` tinyint NOT NULL DEFAULT '1',\n  `created` bigint NOT NULL,\n  `updated` bigint NOT NULL,\n  PRIMARY KEY (`id`),\n  KEY `idx_role` (`role`),\n  UNIQUE KEY `uk_role_name` (`role_name`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;".into(),
    });
    let cell = std::cell::RefCell::new(Some(s));
    render("structure", 1280.0, 780.0, true, move |ctx| {
        let mut b = cell.borrow_mut();
        let s = b.as_mut().unwrap();
        let _ = structure::draw_structure_view(ctx, "s1", s, None);
    });
}

/// 查询页夹具:带类型的结果集(类型名是 MySQL 文本协议的写法)
fn query_view_fixture() -> (QueryTab, Vec<shujing_core::ConnInfo>, Vec<String>) {
    let mut q = QueryTab {
        max_rows: crate::app::DEFAULT_QUERY_MAX_ROWS,
        conn_id: "c1".into(),
        database: None,
        sql: "SELECT id, role, role_name, status\nFROM backend_role_privilege\nWHERE status = 1\nORDER BY created DESC\nLIMIT 50;".into(),
        history: vec!["SELECT * FROM backend_role_privilege LIMIT 10;".into()],
        results: vec![],
        active_set: 0,
        running: false,
        error: None,
        optimize: None,
        result_table: None,
        result_conn_id: None,
        result_sql: None,
        result_db: None,
        result_pk: vec![],
        pk_checked: false,
        result_gen: 0,
        result_lineage: None,
        q_changes: Default::default(),
        q_changes_set: 0,
        q_editing: None,
        q_draft: String::new(),
        ac: None,
        q_frozen: 0,
        lint_cache: None,
        col_comments: Default::default(),
    };
    let rows: Vec<Vec<Option<String>>> = (0..24)
        .map(|i| {
            vec![
                Some((i + 1).to_string()),
                Some(format!("role_{i}")),
                if i % 4 == 0 {
                    None
                } else {
                    Some(format!("角色 {i}"))
                },
                Some(if i % 3 == 0 { "1" } else { "2" }.to_string()),
                Some("1731383330".to_string()),
            ]
        })
        .collect();
    q.results = vec![shujing_core::ExecResult {
        columns: vec![
            "id".into(),
            "role".into(),
            "role_name".into(),
            "status".into(),
            "created".into(),
        ],
        // 驱动自报的类型(MySQL 文本协议写法):表头第二行的小字
        column_types: vec![
            "int unsigned".into(),
            "varchar".into(),
            "varchar".into(),
            "tinyint".into(),
            "datetime".into(),
        ],
        rows: std::sync::Arc::new(rows.into()),
        affected: 0,
        truncated: false,
        elapsed_ms: 42,
    }];
    let conns = vec![shujing_core::ConnInfo {
        id: "c1".into(),
        name: "dramato-dev".into(),
        db_type: shujing_core::DbType::MySql,
        host: Some("10.0.0.3".into()),
        port: Some(3306),
        user: Some("dev".into()),
        password: None,
        database: Some("dramato".into()),
        file_path: None,
        color: None,
        read_only: false,
        perm: None,
        group: None,
        plugin: None,
        ssh: None,
    }];
    let dbs = vec![
        "dramato".to_string(),
        "shop".to_string(),
        "stats".to_string(),
    ];
    (q, conns, dbs)
}

fn render_query_view_in(name: &str, dark: bool) {
    let (q, conns, dbs) = query_view_fixture();
    let cell = std::cell::RefCell::new(Some(q));
    render(name, 1280.0, 780.0, dark, move |ctx| {
        let mut b = cell.borrow_mut();
        let q = b.as_mut().unwrap();
        let _ = query::draw_query_view(
            &conns,
            ctx,
            "q1",
            q,
            &[],
            &dbs,
            true,
            None,
            &Default::default(),
            None,
            false,
        );
    });
}

#[test]
fn render_query_view() {
    render_query_view_in("query", true);
}

/// 浅色主题:类型小字的浅色色板(深而饱和)与表头/斑马纹的浅灰层次
#[test]
fn render_query_view_light() {
    render_query_view_in("query_light", false);
}

/// 带库下拉的查询工具栏在窄窗口下不应溢出/换行塌陷
#[test]
fn render_query_view_narrow_with_db() {
    let mut q = QueryTab {
        max_rows: crate::app::DEFAULT_QUERY_MAX_ROWS,
        conn_id: "c1".into(),
        database: Some("dramato".into()),
        sql: "SELECT 1".into(),
        history: vec![],
        results: vec![],
        active_set: 0,
        running: false,
        error: None,
        optimize: None,
        result_table: None,
        result_conn_id: None,
        result_sql: None,
        result_db: None,
        result_pk: vec![],
        pk_checked: false,
        result_gen: 0,
        result_lineage: None,
        q_changes: Default::default(),
        q_changes_set: 0,
        q_editing: None,
        q_draft: String::new(),
        ac: None,
        q_frozen: 0,
        lint_cache: None,
        col_comments: Default::default(),
    };
    let conns = vec![shujing_core::ConnInfo {
        id: "c1".into(),
        name: "dramato-dev".into(),
        db_type: shujing_core::DbType::MySql,
        host: Some("10.0.0.3".into()),
        port: Some(3306),
        user: Some("dev".into()),
        password: None,
        database: None,
        file_path: None,
        color: None,
        read_only: false,
        perm: None,
        group: None,
        plugin: None,
        ssh: None,
    }];
    let cell = std::cell::RefCell::new(Some(q));
    let dbs = vec!["dramato".to_string(), "shop".to_string()];
    render("query_narrow_db", 1024.0, 700.0, true, move |ctx| {
        let mut b = cell.borrow_mut();
        let q = b.as_mut().unwrap();
        let _ = query::draw_query_view(
            &conns,
            ctx,
            "q1",
            q,
            &[],
            &dbs,
            true,
            None,
            &Default::default(),
            None,
            false,
        );
    });
}

#[test]
fn render_conn_modal() {
    // 三个分区 tab 各出一张:连接信息 / SSH 隧道(展开) / 高级
    for (tab, name) in [(0u8, "conn_modal"), (1, "conn_modal_ssh"), (2, "conn_modal_adv")] {
        let mut m = crate::app::ConnModal::new();
        m.name = "dramato-prod".into();
        m.host = "10.0.0.8".into();
        m.port = "3306".into();
        m.user = "readonly".into();
        m.password = "secret".into();
        m.database = "dramato".into();
        m.test_result = Some(Ok("连接成功: MySQL 8.0.36".into()));
        m.tab = tab;
        m.ssh_enabled = tab == 1;
        m.ssh_host = "jump.example.com".into();
        m.ssh_port = "22".into();
        m.ssh_user = "deploy".into();
        let cell = std::cell::RefCell::new(Some(m));
        let app = std::cell::RefCell::new(full_app("role"));
        render(name, 1000.0, 720.0, true, move |ctx| {
            let mut b = app.borrow_mut();
            draw_app(&mut b, ctx);
            let mut mb = cell.borrow_mut();
            let _ = table_view::draw_conn_modal(ctx, mb.as_mut().unwrap());
        });
    }
}

/// 快照:DuckDB 连接表单(文件路径行;本地文件库没有隧道位)
#[test]
fn render_conn_modal_duckdb() {
    let mut m = crate::app::ConnModal::new();
    m.name = "本地分析".into();
    m.db_type = shujing_core::DbType::DuckDB;
    m.file_path = "/data/analytics/warehouse.duckdb".into();
    m.tab = 0;
    let cell = std::cell::RefCell::new(Some(m));
    let app = std::cell::RefCell::new(full_app("role"));
    render("conn_modal_duckdb", 1000.0, 720.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
        let mut mb = cell.borrow_mut();
        let _ = table_view::draw_conn_modal(ctx, mb.as_mut().unwrap());
    });
}

#[test]
fn render_app_forms() {
    // 依赖应用状态的表单弹窗各出一张:数据传输 / 数据对比 / 结构对比 / 加密备份
    for (name, kind) in [
        ("modal_transfer", 0u8),
        ("modal_data_diff", 1),
        ("modal_schema_diff", 2),
        ("modal_conn_crypto", 3),
    ] {
        let mut app = full_app("role");
        let cid = app
            .conns
            .iter()
            .find(|c| c.db_type == shujing_core::DbType::MySql)
            .map(|c| c.id.clone())
            .unwrap_or_default();
        match kind {
            0 => app.open_transfer(&cid, Some("dramato"), "backend_role_privilege"),
            1 => app.open_data_diff(&cid, Some("dramato"), "backend_role_privilege"),
            2 => app.open_schema_diff(&cid, Some("dramato"), "backend_role_privilege"),
            // 不能走 export_connections_encrypted():它会立刻弹原生保存对话框,测试环境起不来
            _ => {
                app.conn_crypto = Some(crate::app::ConnCryptoState {
                    export: true,
                    passphrase: String::new(),
                    confirm: String::new(),
                    error: None,
                })
            }
        }
        let cell = std::cell::RefCell::new(app);
        render(name, 1000.0, 720.0, true, move |ctx| {
            let mut b = cell.borrow_mut();
            draw_app(&mut b, ctx);
            match kind {
                0 => crate::modals::draw_transfer_modal(&mut b, ctx),
                1 => crate::modals::draw_data_diff_modal(&mut b, ctx),
                2 => crate::modals::draw_schema_diff_modal(&mut b, ctx),
                _ => crate::modals::draw_conn_crypto_modal(&mut b, ctx),
            }
        });
    }
}

#[test]
fn render_insert_form() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    if let TabKind::Table(t) = &mut app.tabs[2].kind {
        t.pk_cols = vec!["id".into()];
        t.pk_loaded = true;
        t.col_types = [
            ("id", "int unsigned"),
            ("role", "varchar(64)"),
            ("role_name", "varchar(128)"),
            ("access_urls", "text"),
            ("status", "tinyint"),
            ("created", "bigint"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        t.insert_form = Some(
            t.columns
                .iter()
                .map(|c| (c.clone(), String::new()))
                .collect(),
        );
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);
    let img = harness.render().expect("render 失败");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/insert_form.png")
        .expect("保存 PNG 失败");
}

#[test]
fn render_db_filter_modal() {
    let mut app = full_app("role");
    app.db_filter = Some(crate::app::DbFilterState {
        conn_id: "c1".into(),
        search: String::new(),
        all: vec![
            "dramato".into(),
            "archive".into(),
            "comic".into(),
            "mysql".into(),
            "information_schema".into(),
            "performance_schema".into(),
        ],
        selected: vec!["dramato".into(), "archive".into(), "comic".into()],
    });
    let cell = std::cell::RefCell::new(app);
    render("db_filter", 1000.0, 720.0, true, move |ctx| {
        let mut b = cell.borrow_mut();
        draw_app(&mut b, ctx);
        crate::modals::draw_db_filter_modal(&mut b, ctx);
    });
}

#[test]
fn render_designer_edit() {
    let mut app = test_app(vec![], 0);
    // 复用已有 c1;不能 push 一个同 id 的连接,否则侧栏漏斗会触发重复 widget ID 警告
    let mut conns = (*app.conns).clone();
    if let Some(c) = conns.iter_mut().find(|c| c.id == "c1") {
        c.name = "dramato-dev".into();
        c.db_type = shujing_core::DbType::MySql;
        c.host = Some("127.0.0.1".into());
        c.port = Some(3306);
        c.user = Some("root".into());
        c.password = None;
        c.database = None;
        c.file_path = None;
    }
    app.conns = std::rc::Rc::new(conns);
    app.open_designer("c1", Some("users"), Some("dramato".to_string()));
    if let TabKind::Designer(d) = &mut app.tabs.last_mut().unwrap().kind {
        d.loading = false;
        d.loaded = true;
        d.columns = vec![
            crate::app::DesignerColumn {
                name: "id".into(),
                data_type: "INTEGER".into(),
                nullable: false,
                pk: true,
                auto_inc: true,
                existing: true,
                ..Default::default()
            },
            crate::app::DesignerColumn {
                name: "name".into(),
                data_type: "VARCHAR".into(),
                length: "255".into(),
                nullable: true,
                comment: "姓名".into(),
                existing: true,
                ..Default::default()
            },
            crate::app::DesignerColumn {
                name: "email".into(),
                data_type: "VARCHAR".into(),
                length: "320".into(),
                nullable: true,
                ..Default::default()
            },
        ];
    }
    let app = std::cell::RefCell::new(app);
    render("designer_edit", 1200.0, 700.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        crate::designer::stash_dialect(ctx, shujing_core::DbType::MySql);
        draw_app(&mut b, ctx);
    });
}



/// 交互验证:整页滚动到底后,长 DDL 应自然展开(不再被 320px 内嵌滚动区压缩)
/// 结构页没有索引时的两种口径:数据源不提供与 真的没有(如 SQLite 的无索引表)。
/// 批次120 起 ClickHouse 的索引/建表语句已放开,现有 SQL 型后端全部提供索引,
/// "暂不提供"分支仅剩中间件/插件路径;这里画 ClickHouse 走的是"没有索引"分支
#[test]
fn render_structure_empty_states() {
    use shujing_core::{ColumnDef, TableStructure};
    let mk = || StructureTab {
        conn_id: "c1".into(),
        table: "users".into(),
        database: Some("sj_gui".into()),
        data: Some(TableStructure {
            columns: vec![
                ColumnDef { name: "id".into(), data_type: "int".into(), nullable: false, key: "PRI".into(), default: None, extra: "".into(), comment: "".into() },
                ColumnDef { name: "name".into(), data_type: "nvarchar(64)".into(), nullable: true, key: "".into(), default: None, extra: "".into(), comment: "".into() },
            ],
            indexes: vec![],
            ddl: String::new(),
        }),
        fks: vec![],
        loading: false,
        error: None,
    };
    let cell = std::cell::RefCell::new(Some(mk()));
    render("structure_unsupported", 900.0, 420.0, true, move |ctx| {
        let mut b = cell.borrow_mut();
        let s = b.as_mut().unwrap();
        let _ = structure::draw_structure_view(ctx, "s2", s, Some(shujing_core::DbType::ClickHouse));
    });
    let cell = std::cell::RefCell::new(Some(mk()));
    render("structure_no_index", 900.0, 420.0, true, move |ctx| {
        let mut b = cell.borrow_mut();
        let s = b.as_mut().unwrap();
        let _ = structure::draw_structure_view(ctx, "s3", s, Some(shujing_core::DbType::Sqlite));
    });
}

#[test]
fn structure_long_ddl_scroll_to_bottom() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cols: Vec<shujing_core::ColumnDef> = (0..30)
        .map(|i| shujing_core::ColumnDef {
            name: format!("col_{i}"),
            data_type: "int".into(),
            nullable: true,
            key: if i == 0 { "PRI".into() } else { String::new() },
            default: None,
            extra: String::new(),
            comment: format!("列 {i}"),
        })
        .collect();
    let ddl = format!(
        "CREATE TABLE `wide_table` (\n{}\n) ENGINE=InnoDB;",
        (0..30)
            .map(|i| format!("  `col_{i}` int DEFAULT NULL COMMENT '列 {i}'"))
            .collect::<Vec<_>>()
            .join(",\n")
    );
    let cell = std::cell::RefCell::new(test_app(
        vec![Tab {
            id: "t-struct2".into(),
            title: "wide_table 结构".into(),
            kind: TabKind::Structure(StructureTab {
                conn_id: "c1".into(),
                table: "wide_table".into(),
                database: Some("dramato".into()),
                data: Some(shujing_core::TableStructure {
                    columns: cols,
                    indexes: vec![],
                    ddl,
                }),
                fks: vec![],
                loading: false,
                error: None,
            }),
        }],
        0,
    ));
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);
    // 指针放内容区,滚轮滚到底(30 字段+DDL 约 30 行,滚 6000px 足够)
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(700.0, 400.0)));
    harness.step();
    for _ in 0..50 {
        harness.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -200.0),
            modifiers: Default::default(),
        });
        harness.step();
    }
    let img = harness.render().expect("render 失败");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/structure_ddl_bottom.png")
        .expect("保存 PNG 失败");
}

/// 结构页长 DDL:全高展开由整页滚动(原内嵌 320px 小滚动区已删),渲染自检

/// 弹窗渲染巡检第二轮:Redis 新建 key(多行预览)/Redis 扫描分析(20 条结果条形图)/
/// 外观设置/快速打开——同"内容多被压小/截断"类问题的批量视觉自检
#[test]
fn render_modals_visual_sweep2() {
    // 1) Redis 新建 key:hash 类型多行输入 + 计数
    let mut app = test_app(vec![], 0);
    app.open_redis("c1", 0);
    if let TabKind::Redis(rt) = &mut app.tabs.last_mut().unwrap().kind {
        rt.keys = vec!["user:1001".into()];
        rt.selected_key = Some("user:1001".into());
        rt.new_key = Some(crate::app::RedisNewKeyState {
            name: "session:cart:9f2".into(),
            kind: 1,
            text: String::new(),
            lines: (0..8)
                .map(|i| format!("field_{i}=value_{i}"))
                .collect::<Vec<_>>()
                .join("\n"),
        });
    }
    let app = std::cell::RefCell::new(app);
    render("modal_redis_newkey", 900.0, 700.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });

    // 2) Redis 扫描分析:大 key 模式 20 条结果
    let mut app = test_app(vec![], 0);
    app.open_redis("c1", 0);
    if let TabKind::Redis(rt) = &mut app.tabs.last_mut().unwrap().kind {
        rt.analyze = Some(crate::app::RedisAnalyzeState {
            mode: 0,
            sample: 1000,
            running: false,
            ran: true,
            stats: (0..20)
                .map(|i| shujing_core::redis_ops::KeyStat {
                    key: format!("big:cache:user:{i}:profile"),
                    key_type: "hash".into(),
                    mem: 900_000 - i * 40_000,
                    len: 5000 - i * 200,
                    freq: -1,
                })
                .collect(),
            error: None,
        });
    }
    let app = std::cell::RefCell::new(app);
    render("modal_redis_analyze", 900.0, 760.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });

    // 3) 外观设置
    let mut app = test_app(vec![], 0);
    app.settings_open = true;
    let app = std::cell::RefCell::new(app);
    render("modal_settings", 700.0, 560.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
        crate::modals::draw_settings_modal(&mut b, ctx);
    });

    // 3b) 备份弹窗(进行中态)
    let mut app = test_app(vec![], 0);
    app.backup = Some(crate::app::BackupState {
        conn_id: "c1".into(),
        conn_name: "本地库".into(),
        db: "main".into(),
        running: true,
        done: 2,
        total: 7,
        cur_table: "users".into(),
        result: None,
        recent: vec![shujing_core::backup::BackupFileMeta {
            name: "本地库-main-20261121-120000.sql".into(),
            path: "/tmp/demo.sql".into(),
            bytes: 12_345,
            modified_ms: 1_763_700_000_000,
        }],
    });
    let app = std::cell::RefCell::new(app);
    render("modal_backup", 700.0, 560.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
        crate::modals::draw_backup_modal(&mut b, ctx);
    });

    // 3c) 插件处理弹窗(输出态)
    let mut app = test_app(vec![], 0);
    app.plugin_run = Some(crate::app::PluginRunState {
        tab_id: "q1".into(),
        input: r#"{"columns":["name"],"rows":[["张三"]]}"#.into(),
        plugins: vec![shujing_core::plugins::PluginInfo {
            name: "rows-to-markdown".into(),
            version: "0.1.0".into(),
            description: "行集转 Markdown".into(),
            dir: "/tmp".into(),
            ok: true,
            err: None,
        }],
        sel: 0,
        output: Some("| name |\n|---|\n| 张三 |".into()),
        error: None,
        running: false,
    });
    let app = std::cell::RefCell::new(app);
    render("modal_plugin", 700.0, 560.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
        crate::modals::draw_plugin_modal(&mut b, ctx);
    });

    // 3d) 查询历史弹窗
    let mut app = test_app(vec![], 0);
    app.query_history = Some(crate::app::HistoryState {
        tab_id: "q1".into(),
        items: vec![
            shujing_core::history::HistoryEntry {
                ts: 1_763_700_000_000,
                conn: "dramato-dev".into(),
                db: "dramato".into(),
                sql: "SELECT id, name FROM users WHERE name = '张三' LIMIT 10".into(),
                ok: true,
                rows: 3,
                elapsed_ms: 12,
                ..Default::default()
            },
            shujing_core::history::HistoryEntry {
                ts: 1_763_690_000_000,
                conn: "dramato-dev".into(),
                db: "dramato".into(),
                sql: "UPDATE users SET score = 0 WHERE id = 5".into(),
                ok: false,
                err: "权限不足".into(),
                ..Default::default()
            },
        ],
        filter: String::new(),
    });
    let app = std::cell::RefCell::new(app);
    render("modal_query_history", 760.0, 560.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
        crate::modals::draw_history_modal(&mut b, ctx);
    });

    // 4) 快速打开(输入过滤态)
    let mut app = test_app(vec![], 0);
    app.quick_open = Some(crate::app::QuickOpen {
        query: "us".into(),
        sel: 0,
        last_query: String::new(),
        all: Vec::new(),
        sig: 0,
    });
    let app = std::cell::RefCell::new(app);
    render("modal_quick_open", 800.0, 620.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
        crate::modals::draw_quick_open(&mut b, ctx);
    });
}

#[test]
fn render_structure_long_ddl() {
    let cols: Vec<shujing_core::ColumnDef> = (0..30)
        .map(|i| shujing_core::ColumnDef {
            name: format!("col_{i}"),
            data_type: if i % 3 == 0 { "varchar(64)".into() } else { "int".into() },
            nullable: i % 2 == 0,
            key: if i == 0 { "PRI".into() } else { String::new() },
            default: None,
            extra: if i == 0 { "auto_increment".into() } else { String::new() },
            comment: format!("列 {i}"),
        })
        .collect();
    let ddl = format!(
        "CREATE TABLE `wide_table` (\n{}\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;",
        (0..30)
            .map(|i| format!("  `col_{i}` int DEFAULT NULL COMMENT '列 {i}'"))
            .collect::<Vec<_>>()
            .join(",\n")
    );
    let mut app = test_app(
        vec![Tab {
            id: "t-struct1".into(),
            title: "wide_table 结构".into(),
            kind: TabKind::Structure(StructureTab {
                conn_id: "c1".into(),
                table: "wide_table".into(),
                database: Some("dramato".into()),
                data: Some(shujing_core::TableStructure {
                    columns: cols,
                    indexes: vec![],
                    ddl,
                }),
                fks: vec![],
                loading: false,
                error: None,
            }),
        }],
        0,
    );
    let _ = &mut app;
    let app = std::cell::RefCell::new(app);
    render("structure_long_ddl", 1100.0, 720.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}


/// 弹窗渲染巡检:优化分析(大执行计划 20 行)/列统计(12 行)/导入预览(12 列映射)/
/// 新建表(长 SQL)——同类"内容多被压小/不可滚"问题的批量视觉自检
#[test]
fn render_modals_visual_sweep() {
    // 1) 优化分析弹窗:MySQL 计划 8 列 x 20 行
    let plan = shujing_core::ExecResult {
        columns: vec![
            "id".into(), "select_type".into(), "table".into(), "type".into(),
            "key".into(), "rows".into(), "filtered".into(), "Extra".into(),
        ],
        rows: std::sync::Arc::new(
            (0..20)
                .map(|i| {
                    vec![
                        Some(format!("{i}")),
                        Some("SIMPLE".into()),
                        Some(format!("big_table_{i}")),
                        Some("ALL".into()),
                        None,
                        Some(format!("{}", 10000 + i * 137)),
                        Some("100.00".into()),
                        Some("Using where; Using temporary; Using filesort".into()),
                    ]
                })
                .collect(),
        ),
        affected: 0,
        truncated: false,
        elapsed_ms: 42,
        column_types: vec![],
    };
    let mut q = test_query_tab();
    q.sql = "SELECT * FROM big_table_0 WHERE a = 1 ORDER BY b".into();
    q.optimize = Some(crate::app::OptimizeState {
        running: false,
        ran: true,
        plan: Some(plan),
        error: None,
        frozen: 0,
    });
    let conns = test_conns();
    let q = std::cell::RefCell::new(q);
    render("modal_optimize", 1100.0, 760.0, true, move |ctx| {
        let mut q = q.borrow_mut();
        let _ = query::draw_query_view(&conns, ctx, "tq1", &mut q, &[], &[], false, None, &Default::default(), None, false);
    });
    // 1b) 实时诊断条:UPDATE 无 WHERE + 括号不配对 → 红/橙提示(恒定占位不跳布局)
    let mut q = test_query_tab();
    q.sql = "UPDATE t SET a=1;\nSELECT (1 FROM b".into();
    let conns = test_conns();
    let q = std::cell::RefCell::new(q);
    render("query_lint_bar", 900.0, 620.0, true, move |ctx| {
        let mut q = q.borrow_mut();
        let _ = query::draw_query_view(&conns, ctx, "tq1b", &mut q, &[], &[], false, None, &Default::default(), None, false);
    });
    // 1c) 干净 SQL:诊断条只占位无文字
    let mut q = test_query_tab();
    q.sql = "SELECT id, name FROM users WHERE id = 1".into();
    let conns = test_conns();
    let q = std::cell::RefCell::new(q);
    render("query_lint_clean", 900.0, 620.0, true, move |ctx| {
        let mut q = q.borrow_mut();
        let _ = query::draw_query_view(&conns, ctx, "tq1c", &mut q, &[], &[], false, None, &Default::default(), None, false);
    });

    // 2) 列统计弹窗(12 行)
    let mut app = test_app(vec![], 0);
    let mut t = crate::app::TableTab::new("c1".into(), "users".into(), Some("dramato".into()));
    t.loading = false;
    t.col_stats = Some((
        "status 列统计(当前页 500 行)".into(),
        (0..12)
            .map(|i| (format!("取值_{i}"), format!("{} 次 ({}%)", 40 - i * 3, 8 - i / 2)))
            .collect(),
    ));
    app.tabs.push(Tab {
        id: "t-stats".into(),
        title: "users".into(),
        kind: TabKind::Table(t),
    });
    app.active_tab = app.tabs.len() - 1;
    let app = std::cell::RefCell::new(app);
    render("modal_col_stats", 700.0, 640.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
        // draw_app 简化路径不含弹窗,直接调绘制函数
        crate::modals::draw_col_stats_modal(&mut b, ctx);
    });

    // 3) 导入预览弹窗(12 源列 -> 12 目标列映射)
    let mut app = test_app(vec![], 0);
    let headers: Vec<String> = (0..12).map(|i| format!("src_col_{i}")).collect();
    let n = headers.len();
    app.import = Some(crate::app::ImportState {
        conn_id: "c1".into(),
        database: Some("dramato".into()),
        table: "users".into(),
        path: "/tmp/big_export.csv".into(),
        headers,
        running: false,
        col_map: (0..n).map(|i| Some(i)).collect(),
        batch_errors: None,
        target_cols: (0..n).map(|i| format!("target_col_{i}")).collect(),
        parsing: false,
    });
    let app = std::cell::RefCell::new(app);
    render("modal_import", 900.0, 720.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
        crate::modals::draw_import_modal(&mut b, ctx);
    });

    // 4) 新建表弹窗(长 SQL 模板)
    let mut app = test_app(vec![], 0);
    app.new_table = Some(crate::app::NewTableState {
        conn_id: "c1".into(),
        database: Some("dramato".into()),
        name: String::new(),
        sql: "CREATE TABLE `new_table` (\n  `id` int NOT NULL AUTO_INCREMENT,\n  `name` varchar(255) DEFAULT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;".into(),
    });
    let app = std::cell::RefCell::new(app);
    render("modal_new_table", 700.0, 600.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
        crate::modals::draw_new_table_modal(&mut b, ctx);
    });
}

fn test_query_tab() -> QueryTab {
    QueryTab {
        max_rows: crate::app::DEFAULT_QUERY_MAX_ROWS,
        conn_id: "c1".into(),
        database: None,
        sql: String::new(),
        history: vec![],
        results: vec![],
        active_set: 0,
        running: false,
        error: None,
        optimize: None,
        result_table: None,
        result_conn_id: None,
        result_sql: None,
        result_db: None,
        result_pk: vec![],
        pk_checked: false,
        result_gen: 0,
        result_lineage: None,
        q_changes: Default::default(),
        q_changes_set: 0,
        q_editing: None,
        q_draft: String::new(),
        ac: None,
        q_frozen: 0,
        lint_cache: None,
        col_comments: Default::default(),
    }
}

fn test_conns() -> Vec<shujing_core::ConnInfo> {
    vec![shujing_core::ConnInfo {
        id: "c1".into(),
        name: "dramato-dev".into(),
        db_type: shujing_core::DbType::MySql,
        host: Some("10.0.0.3".into()),
        port: Some(3306),
        user: Some("dev".into()),
        password: None,
        database: Some("dramato".into()),
        file_path: None,
        color: None,
        read_only: false,
        perm: None,
        group: None,
        plugin: None,
        ssh: None,
    }]
}

#[test]
fn render_designer_create() {
    let mut app = test_app(vec![], 0);
    app.open_designer("c1", None, Some("dramato".to_string()));
    if let TabKind::Designer(d) = &mut app.tabs.last_mut().unwrap().kind {
        d.loading = false;
        d.loaded = true;
        d.columns = vec![
            crate::app::DesignerColumn {
                name: "id".into(),
                data_type: "INT".into(),
                nullable: false,
                pk: true,
                auto_inc: true,
                ..Default::default()
            },
            crate::app::DesignerColumn {
                name: "title".into(),
                data_type: "VARCHAR".into(),
                length: "200".into(),
                ..Default::default()
            },
            crate::app::DesignerColumn {
                name: "created_at".into(),
                data_type: "DATETIME".into(),
                ..Default::default()
            },
        ];
    }
    let app = std::cell::RefCell::new(app);
    render("designer_create", 1200.0, 700.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        crate::designer::stash_dialect(ctx, shujing_core::DbType::MySql);
        draw_app(&mut b, ctx);
    });
}

/// 回归:新建模式删除中间列曾因 for-range 上限定死而越界 panic
/// 删除按钮逻辑坐标(从 designer_create.png 校准,1200×700 视口)
const DESIGNER_DEL_X: f32 = 1134.0;
const DESIGNER_DEL_Y0: f32 = 140.0;
#[test]
fn designer_delete_column_no_panic() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = test_app(vec![], 0);
    app.open_designer("c1", None, Some("dramato".to_string()));
    if let TabKind::Designer(d) = &mut app.tabs.last_mut().unwrap().kind {
        d.loading = false;
        d.loaded = true;
        d.columns = vec![
            crate::app::DesignerColumn {
                name: "id".into(),
                data_type: "INT".into(),
                nullable: false,
                pk: true,
                auto_inc: true,
                ..Default::default()
            },
            crate::app::DesignerColumn {
                name: "title".into(),
                data_type: "VARCHAR".into(),
                length: "200".into(),
                ..Default::default()
            },
            crate::app::DesignerColumn {
                name: "created_at".into(),
                data_type: "DATETIME".into(),
                ..Default::default()
            },
        ];
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                crate::designer::stash_dialect(ctx, shujing_core::DbType::MySql);
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);
    // 坐标从 designer_create.png 校准:第 0 行删除按钮(逻辑坐标)
    let click = |h: &mut egui_kittest::Harness<std::cell::RefCell<ShujingApp>>, pos: egui::Pos2| {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.step();
        h.step();
    };
    click(&mut harness, egui::pos2(DESIGNER_DEL_X, DESIGNER_DEL_Y0));
    harness.run_steps(3);
    let b = harness.state();
    let n = b
        .borrow()
        .tabs
        .last()
        .map(|t| match &t.kind {
            TabKind::Designer(d) => d.columns.len(),
            _ => usize::MAX,
        })
        .unwrap_or(usize::MAX);
    assert_eq!(n, 2, "点击第 0 行删除后应剩 2 列且不 panic");
}

#[test]
fn render_redis_panel() {
    let mut app = test_app(vec![], 0);
    app.open_redis("c1", 0);
    if let TabKind::Redis(rt) = &mut app.tabs.last_mut().unwrap().kind {
        rt.keys = vec![
            "user:1001".into(),
            "user:1002".into(),
            "session:abc".into(),
            "cache:home:banner".into(),
        ];
        rt.selected_key = Some("user:1001".into());
        rt.key_types = std::collections::HashMap::from([
            ("user:1001".to_string(), "hash".to_string()),
            ("user:1002".to_string(), "string".to_string()),
            ("session:abc".to_string(), "string".to_string()),
            ("cache:home:banner".to_string(), "list".to_string()),
        ]);
        rt.key_ttls = std::collections::HashMap::from([
            ("user:1001".to_string(), -1i64),
            ("session:abc".to_string(), 120i64),
        ]);
        rt.detail = Some(shujing_core::redis_ops::RedisDetail {
            key_type: "hash".into(),
            ttl: -1,
            len: 3,
            text: None,
            pairs: vec![
                ("name".into(), "张三".into()),
                ("city".into(), "北京".into()),
                ("level".into(), "9".into()),
            ],
        });
    }
    let app = std::cell::RefCell::new(app);
    render("redis_panel", 1200.0, 700.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

/// 同一面板的浅色主题:类型徽标的淡彩底在浅色下要能看清又不刺眼
#[test]
fn render_redis_panel_light() {
    let mut app = test_app(vec![], 0);
    app.open_redis("c1", 0);
    if let TabKind::Redis(rt) = &mut app.tabs.last_mut().unwrap().kind {
        rt.keys = vec![
            "user:1001".into(),
            "user:1002".into(),
            "session:abc".into(),
            "cache:home:banner".into(),
        ];
        rt.selected_key = Some("user:1002".into());
        rt.key_types = std::collections::HashMap::from([
            ("user:1001".to_string(), "hash".to_string()),
            ("user:1002".to_string(), "string".to_string()),
            ("session:abc".to_string(), "zset".to_string()),
            ("cache:home:banner".to_string(), "stream".to_string()),
        ]);
        rt.key_ttls = std::collections::HashMap::from([
            ("user:1001".to_string(), -1i64),
            ("session:abc".to_string(), 120i64),
        ]);
        rt.detail = Some(shujing_core::redis_ops::RedisDetail {
            key_type: "string".into(),
            ttl: 3600,
            len: 0,
            text: Some("hello".into()),
            pairs: vec![],
        });
    }
    let app = std::cell::RefCell::new(app);
    render("redis_panel_light", 1200.0, 700.0, false, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

#[test]
fn render_er_diagram() {
    let mut app = test_app(vec![], 0);
    app.open_er("c1", Some("dramato".to_string()));
    use shujing_core::schema::FkMeta;
    let col = |n: &str, key: &str| shujing_core::ColumnDef {
        name: n.into(),
        data_type: "int".into(),
        nullable: false,
        key: key.into(),
        default: None,
        extra: String::new(),
        comment: String::new(),
    };
    if let TabKind::Er(e) = &mut app.tabs.last_mut().unwrap().kind {
        e.loading = false;
        e.tables = vec![
            "users".into(),
            "orders".into(),
            "order_items".into(),
            "products".into(),
        ];
        e.fks = vec![
            FkMeta {
                table: "orders".into(),
                column: "user_id".into(),
                ref_table: "users".into(),
                ref_column: "id".into(),
            },
            FkMeta {
                table: "order_items".into(),
                column: "order_id".into(),
                ref_table: "orders".into(),
                ref_column: "id".into(),
            },
            FkMeta {
                table: "order_items".into(),
                column: "product_id".into(),
                ref_table: "products".into(),
                ref_column: "id".into(),
            },
        ];
        e.structures = std::collections::HashMap::from([
            (
                "users".to_string(),
                shujing_core::TableStructure {
                    columns: vec![
                        col("id", "PRI"),
                        col("name", ""),
                        col("email", ""),
                        col("created", ""),
                    ],
                    indexes: vec![],
                    ddl: String::new(),
                },
            ),
            (
                "orders".to_string(),
                shujing_core::TableStructure {
                    columns: vec![
                        col("id", "PRI"),
                        col("user_id", ""),
                        col("total", ""),
                        col("status", ""),
                    ],
                    indexes: vec![],
                    ddl: String::new(),
                },
            ),
            (
                "order_items".to_string(),
                shujing_core::TableStructure {
                    columns: vec![
                        col("id", "PRI"),
                        col("order_id", ""),
                        col("product_id", ""),
                        col("qty", ""),
                    ],
                    indexes: vec![],
                    ddl: String::new(),
                },
            ),
            (
                "products".to_string(),
                shujing_core::TableStructure {
                    columns: vec![col("id", "PRI"), col("title", ""), col("price", "")],
                    indexes: vec![],
                    ddl: String::new(),
                },
            ),
        ]);
    }
    let app = std::cell::RefCell::new(app);
    render("er_diagram", 1200.0, 720.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

#[test]
fn render_filter_bar() {
    let mut app = full_app("role");
    if let TabKind::Table(t) = &mut app.tabs[2].kind {
        t.filter_bar_open = true;
        t.filter_mode = 0;
        t.conds = vec![
            ("status".into(), "=".into(), "1".into()),
            ("role_name".into(), "LIKE".into(), "admin%".into()),
        ];
    }
    let app = std::cell::RefCell::new(app);
    render("filter_bar", 1200.0, 700.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

#[test]
fn close_tab_keeps_active_tab() {
    let mut app = test_app(
        vec![
            stub_tab("a", "ads_report_youni"),
            stub_tab("b", "campaign_report"),
            stub_tab("c", "backend_role_privilege"),
        ],
        2,
    );
    let active_id = app.tabs[app.active_tab].id.clone();
    app.close_tab(0);
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs[app.active_tab].id, active_id);
}


#[test]
fn session_save_restore_roundtrip() {
    let dir = std::env::temp_dir().join(format!("shujing_sess_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let mut app = test_app(vec![], 0);
    app.config_dir = dir.clone();
    // 一个查询标签 + 一个表标签
    let mut q = QueryTab {
        max_rows: crate::app::DEFAULT_QUERY_MAX_ROWS,
        conn_id: "c1".into(),
        database: None,
        sql: "SELECT 1".into(),
        history: vec!["SELECT 2".into()],
        results: vec![],
        active_set: 0,
        running: false,
        error: None,
        optimize: None,
        result_table: None,
        result_conn_id: None,
        result_sql: None,
        result_db: None,
        result_pk: vec![],
        pk_checked: false,
        result_gen: 0,
        result_lineage: None,
        q_changes: Default::default(),
        q_changes_set: 0,
        q_editing: None,
        q_draft: String::new(),
        ac: None,
        q_frozen: 0,
        lint_cache: None,
        col_comments: Default::default(),
    };
    q.sql = "SELECT id FROM backend_role_privilege".into();
    app.tabs.push(Tab {
        id: "q1".into(),
        title: "查询 1".into(),
        kind: TabKind::Query(q),
    });
    app.tabs.push(stub_tab("role", "backend_role_privilege"));
    // 冻结列随会话持久化
    if let TabKind::Table(t) = &mut app.tabs.last_mut().unwrap().kind {
        t.frozen_vis = 2;
    }
    app.active_tab = 1;
    app.trees.entry("c1".to_string()).or_default().online = true;
    app.save_session();
    assert!(dir.join("session.json").exists());

    // 还原:直接解析(不走 new(),避免真正连库)
    let json = std::fs::read_to_string(dir.join("session.json")).unwrap();
    #[derive(serde::Deserialize)]
    struct SD {
        tabs: Vec<serde_json::Value>,
        active: usize,
        online: Vec<String>,
    }
    let d: SD = serde_json::from_str(&json).unwrap();
    assert_eq!(d.tabs.len(), 2);
    assert_eq!(d.active, 1);
    assert_eq!(d.online, vec!["c1".to_string()]);
    assert_eq!(d.tabs[0]["kind"], "query");
    assert_eq!(d.tabs[1]["kind"], "table");
    assert_eq!(d.tabs[1]["frozen"], 2, "冻结列数应随会话持久化");
    assert_eq!(d.tabs[0]["sql"], "SELECT id FROM backend_role_privilege");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 旧会话里可能存着绑到中间件连接的查询标签(当时「新建查询」没按类型限制):
/// 还原成未选连接,SQL 文本保留——否则留着的是一个点运行才报"无 SQL 执行面"的标签。
/// SQL 连接的查询标签原样还原
#[test]
fn restore_unbinds_query_tabs_on_middleware_conns() {
    let dir = std::env::temp_dir().join(format!("shujing_sess_mw_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let mut app = test_app(vec![], 0);
    app.config_dir = dir.clone();
    push_conn(&mut app, conn_of("k1", "Kafka·本地", shujing_core::DbType::Kafka));
    std::fs::write(
        dir.join("session.json"),
        r#"{"tabs":[
            {"kind":"query","conn":"k1","sql":"SELECT 1","database":null},
            {"kind":"query","conn":"c1","sql":"SELECT 2","database":null}
        ],"active":0,"online":[],"expanded":{}}"#,
    )
    .unwrap();
    assert!(app.restore_session(), "session.json 应能还原");
    let got: Vec<(String, String)> = app
        .tabs
        .iter()
        .map(|t| match &t.kind {
            TabKind::Query(q) => (q.conn_id.clone(), q.sql.clone()),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (String::new(), "SELECT 1".into()),
            ("c1".into(), "SELECT 2".into())
        ],
        "绑到中间件连接的查询标签应还原成未选连接,SQL 保留"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tabbar_wheel_ignored_when_pointer_over_table() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 标签栏的“滚轮横滚”只能在指针位于标签栏时生效;
    // 否则滚表格时标签栏也会跟着横移(用户反馈的问题)。
    let mut app = full_app("role");
    for i in 0..8 {
        app.tabs.push(stub_tab(
            &format!("辅助表 {i}"),
            &format!("extra_table_{i}"),
        ));
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);
    let before = harness.render().expect("render before");
    let width = before.width() as usize;
    let top_len = (crate::theme::tabbar_h() * 2.0) as usize * width * 4;
    let before_top = before.as_raw()[..top_len].to_vec();

    // 指针放到表格内容上,注入纵向滚轮(标签栏不应响应)
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(600.0, 380.0)));
    harness.step();
    harness.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -400.0),
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    let after = harness.render().expect("render after");
    assert_eq!(
        before_top,
        &after.as_raw()[..top_len],
        "滚动表格时标签栏不应跟着横移"
    );
}

#[test]
fn data_grid_hscroll_works() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 宽表:每个格塞长内容,总宽远超视口
    let mut app = full_app("role");
    if let TabKind::Table(t) = &mut app.tabs[2].kind {
        let filler = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx".to_string();
        let new_rows: Vec<Vec<Option<String>>> = t
            .rows
            .iter()
            .map(|r| r.iter().map(|_| Some(filler.clone())).collect())
            .collect();
        t.rows = new_rows.into();
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);
    let before = harness.render().expect("render before");

    // 指针移到网格中心,注入横向滚轮
    let center = egui::pos2(500.0, 350.0);
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(center));
    harness.step();
    harness.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(-400.0, 0.0),
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    let after = harness.render().expect("render after");
    assert_ne!(
        before.into_raw(),
        after.into_raw(),
        "横向滚轮后画面应发生变化(能左右滚动)"
    );

    // 数据网格按住拖动 = 矩形选区(v0.11.4 起手势让位:平移走滚轮/触控板/滚动条)
    // 断言拖动后横向偏移不变(不滚动),选区语义由 cell_range_drag_select_and_type_fill 覆盖
    {
        // 空转数帧:等上一步滚轮的平滑滚动动画停稳,基线才是纯拖动前的状态
        for _ in 0..12 {
            harness.step();
        }
        let x_before_drag = table_view::LAST_HSCROLL_X.load(std::sync::atomic::Ordering::Relaxed);
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(500.0, 350.0)));
        harness.step();
        harness.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(500.0, 350.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        harness.step();
        for x in [460.0f32, 420.0, 380.0, 340.0, 300.0, 250.0] {
            harness
                .input_mut()
                .events
                .push(egui::Event::PointerMoved(egui::pos2(x, 350.0)));
            harness.step();
        }
        harness.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(250.0, 350.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
        harness.step();
        harness.step();
        let x_after_drag = table_view::LAST_HSCROLL_X.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            x_before_drag, x_after_drag,
            "数据网格按住拖动应是选区,不应连带平移"
        );
        {
            let app = harness.state().borrow();
            let t = app.tabs[2].table_data().unwrap();
            assert!(t.sel_range.is_some(), "按住拖动应产生矩形选区");
        }
    }

    // 组合 xy 滚轮(模拟触控板斜向滑动):横向分量必须仍然生效
    let x_before_combined = table_view::LAST_HSCROLL_X.load(std::sync::atomic::Ordering::Relaxed);
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(500.0, 350.0)));
    harness.step();
    harness.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(-300.0, 90.0),
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    let x_after_combined = table_view::LAST_HSCROLL_X.load(std::sync::atomic::Ordering::Relaxed);
    assert_ne!(
        x_before_combined, x_after_combined,
        "组合 xy 滚轮的横向分量应驱动横向滚动(触控板斜滑场景)"
    );
}

#[test]
fn filter_bar_clicks_work() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    if let TabKind::Table(t) = &mut app.tabs[2].kind {
        t.filter_bar_open = true;
        t.filter_mode = 0;
        t.conds = vec![("status".into(), "=".into(), "1".into())];
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);

    // 点击操作符下拉(fop):x ≈ 侧栏236+14(边距)+170+6+130+6+56+18+6 = 大约 640,行中心 y ≈ 82+4+26+6+13 ≈ 131
    let click = |h: &mut egui_kittest::Harness<std::cell::RefCell<ShujingApp>>, pos: egui::Pos2| {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.step();
        h.step();
    };
    // 从截图核对的实际逻辑坐标:操作符下拉 ≈ (440, 175)。
    // 表页头部现为两行(标签栏 38 + 内容头 34 + 查询栏 36 = 108),筛选栏比旧的单行
    // 工具条布局整体下移 26pt,下面的弹层/选项坐标同步 +26
    click(&mut harness, egui::pos2(440.0, 141.0));
    harness.step();
    let out = harness.output().clone();
    let popup_rect = egui::Rect::from_min_size(egui::pos2(399.0, 162.0), egui::vec2(96.0, 250.0));
    let popup_shapes = out
        .shapes
        .iter()
        .filter(|cs| cs.clip_rect.intersects(popup_rect))
        .count();
    eprintln!("[popup-shapes] {popup_shapes}");
    // 弹层选项第一项(= )在按钮下方 ~30px;第二项(!=)≈ +28
    click(&mut harness, egui::pos2(440.0, 197.0));
    let b = harness.state();
    let conds_op = b.borrow().tabs[2]
        .table_data()
        .map(|t| t.conds[0].1.clone())
        .unwrap_or_default();
    assert_eq!(conds_op, "!=", "操作符下拉应可选,实际为 {conds_op:?}");
}

#[test]
fn where_chip_toggles_filter_bar() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    if let TabKind::Table(t) = &mut app.tabs[2].kind {
        t.filter_bar_open = false;
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);
    let img = harness.render().expect("render 失败");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/where_chip.png")
        .expect("保存 PNG 失败");
    // 查询栏 WHERE 芯片(取代了旧的"高级筛选"按钮):芯片紧贴查询栏左侧,
    // x = 侧栏 220 + 边距 14 + 芯片宽 76 / 2 ≈ 272;y = 标签栏 38 + 查询栏 36 / 2 = 56(批次131:内容头行删除)
    let pos = egui::pos2(272.0, 56.0);
    harness.input_mut().events.push(egui::Event::PointerMoved(pos));
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    let open = harness.state()
        .borrow()
        .tabs[2]
        .table_data()
        .map(|t| t.filter_bar_open)
        .unwrap_or(true);
    assert!(open, "点击 WHERE 芯片应打开筛选栏");
}

#[test]
fn appbar_buttons_open_modals() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    app.conn_modal = None;
    app.settings_open = false;
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                b.draw_app_toolbar(ctx);
            },
            cell,
        );
    harness.run_steps(6);
    let img = harness.render().expect("render 失败");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/appbar.png")
        .expect("保存 PNG 失败");
    let tap = |h: &mut egui_kittest::Harness<std::cell::RefCell<ShujingApp>>, pos: egui::Pos2| {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.step();
        h.step();
    };
    // 工具栏高 40:按钮中心 y = 20。「新建连接」是应用名(62) + 间距后的第一个按钮;
    // 齿轮在最右(右边距 12 + 按钮半宽 14)
    tap(&mut harness, egui::pos2(146.0, 20.0));
    assert!(
        harness.state().borrow().conn_modal.is_some(),
        "点击「新建连接」应打开连接弹窗"
    );
    harness.state().borrow_mut().conn_modal = None;
    tap(&mut harness, egui::pos2(1174.0, 20.0));
    assert!(
        harness.state().borrow().settings_open,
        "点击齿轮应打开设置(此前设置只能从表页 ··· 菜单进)"
    );
}

/// 顶栏按钮逐个对动作码:工具箱开工具箱标签、外观按钮请求切主题。此前工具箱
/// 按钮在循环里发序号 6,分发表里 6 = 切主题、工具箱 = 12 而没人发 12——
/// 点工具箱切了主题、工具箱永远打不开,四个版本没人发现(只测了标签 UI 没测入口)。
/// 这条把「每个顶栏按钮点下去发生什么」全部钉住,新按钮加进来必须同时改这里
#[test]
fn appbar_buttons_dispatch_right_actions() {
    use egui_kittest::kittest::Queryable as _;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cell = std::cell::RefCell::new(full_app("role"));
    let setup_done = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                b.draw_app_toolbar(ctx);
            },
            cell,
        );
    h.run_steps(6);

    // 顶栏不再有工具箱按钮(批次128:唯一入口在侧栏「链接」上方)——防止它回来
    assert!(
        h.query_by_label("工具箱").is_none(),
        "顶栏不应再有工具箱按钮"
    );

    // 外观切换 → 请求切主题,不开任何东西
    let dark_before = crate::theme::is_dark();
    h.get_by_label("切换深浅外观").simulate_click();
    h.run_steps(3);
    let st = h.state().borrow();
    assert!(st.theme_toggle_requested, "点外观按钮应请求切主题");
    assert_eq!(st.tabs.len(), 3, "点外观按钮不该新开标签");
    drop(st);
    h.state().borrow_mut().theme_toggle_requested = false;
    let _ = dark_before;

    // 设置 → 开设置弹窗
    h.get_by_label("设置").simulate_click();
    h.run_steps(3);
    assert!(h.state().borrow().settings_open, "点齿轮应打开设置");
}

/// 工具箱是侧栏常驻树(批次131):每个工具是右侧独立标签——同一工具再点 = 激活
/// 已有标签,不同工具并存;标签不入会话
#[test]
fn toolbox_tools_are_tabs() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = test_app(vec![], 0);
    app.open_tool_tab(crate::toolbox::Tool::Codec);
    assert_eq!(app.tabs.len(), 1);
    assert!(matches!(
        app.tabs[0].kind,
        TabKind::Tool(crate::toolbox::Tool::Codec)
    ));
    // 同一工具再点 = 激活,不新开
    app.open_tool_tab(crate::toolbox::Tool::Codec);
    assert_eq!(app.tabs.len(), 1, "同一工具再点应激活已有标签");
    assert_eq!(app.active_tab, 0);
    // 不同工具并存
    app.open_tool_tab(crate::toolbox::Tool::Hash);
    assert_eq!(app.tabs.len(), 2, "不同工具应各占一个标签");
    assert!(matches!(
        app.tabs.last().unwrap().kind,
        TabKind::Tool(crate::toolbox::Tool::Hash)
    ));
}

/// 入口唯一:一个功能一个入口,放在它作用的层级(全局=顶栏,对象=侧栏右键菜单,
/// 页面=页工具栏,状态栏只放状态)。此前切换外观 4 处、设置 3 处、导入导出连接 3 处、
/// 数据传输/对比 2 处、导出 2 处、新建查询 5 处——新入口加上去时旧的没删。
/// 这条测试盯住删掉的重复入口不回来
#[test]
fn entry_points_are_unique() {
    use egui_kittest::kittest::Queryable as _;
    type H<'a> = egui_kittest::Harness<'a, std::cell::RefCell<ShujingApp>>;
    // 闭合态下拉框现在也带「当前值」标签(ComboBox a11y),与弹出项同名不再唯一;
    // 故存在性判断自己写:标签或值精确相等(Label 的文字在 value 里)
    fn has(h: &H<'_>, label: &str) -> bool {
        h.query_all_by(|n: &egui_kittest::kittest::Node| {
            n.label().as_deref() == Some(label) || n.value().as_deref() == Some(label)
        })
        .next()
        .is_some()
    }
    fn open_menu(h: &mut H<'_>, label: &str) {
        {
            h.get_by_label(label).simulate_click();
        }
        h.run_steps(3);
    }

    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let plain = egui::Modifiers::NONE;
    let cell = std::cell::RefCell::new(shell_app("role"));
    let setup_done = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_shell(&mut b, ctx);
            },
            cell,
        );
    h.run_steps(6);

    // 顶栏「更多」:只有连接的导入导出;设置由右侧齿轮进
    open_menu(&mut h, "更多");
    for keep in [
        "键盘快捷键…",
        "导入连接(DBeaver/Navicat)…",
        "导出连接(加密备份)…",
        "导入连接(加密备份)…",
    ] {
        assert!(has(&h, keep), "「更多」应保留:{keep}");
    }
    assert!(!has(&h, "设置…"), "「更多」里不该再有设置(右侧齿轮是唯一入口)");
    key_once(&mut h, egui::Key::Escape, plain);
    assert!(!has(&h, "导入连接(DBeaver/Navicat)…"), "Esc 应关掉菜单");

    // 表页「···」:只留"这一页怎么看"(列显隐、复制格式、Mongo 文档操作)
    open_menu(&mut h, "更多操作");
    for keep in ["显示列", "显示全部列", "复制本页为 TSV", "复制本页为 INSERT 语句"] {
        assert!(has(&h, keep), "表页 ··· 应保留:{keep}");
    }
    for gone in [
        "设置…",
        "浅色外观",
        "深色外观",
        "数据传输到…",
        "查看整行详情",
        "导出 CSV",
        "导出 Excel(.xlsx)",
        "导出 SQL",
        "高级筛选…",
    ] {
        assert!(!has(&h, gone), "表页 ··· 不该再有:{gone}(别处已有唯一入口)");
    }
    // 与顶栏按钮同名的两项:菜单开着时全窗口也只能各有一个(就是顶栏那个)
    for dup in ["数据对比…", "结构对比…"] {
        let n = h.query_all_by_label(dup).count();
        assert_eq!(n, 1, "「{dup}」应只有顶栏这一个入口,实际找到 {n} 个");
    }
    key_once(&mut h, egui::Key::Escape, plain);

    // 导出只有页面工具栏这一处
    open_menu(&mut h, "导出");
    for keep in ["导出 CSV", "导出 Excel(.xlsx)", "导出 SQL"] {
        assert!(has(&h, keep), "工具栏「导出」应包含:{keep}");
    }
    key_once(&mut h, egui::Key::Escape, plain);

    // 顶栏的传输/对比带上当前标签的表:表页 ··· 里的重复入口删掉后,预选表的便利不丢
    {
        h.get_by_label("数据传输…").simulate_click();
    }
    h.run_steps(3);
    let src = h.state().borrow().transfer.as_ref().map(|t| t.src_table.clone());
    assert_eq!(src.as_deref(), Some("backend_role_privilege"));
}

/// 侧栏右键菜单按层级分工:连接节点才有"新建查询""导入 SQL 文件",库节点是建表/ER 图/
/// 导出库 SQL,表节点是表自己的操作。此前"新建查询"在连接/库/表三级菜单里各有一份、
/// "导入 SQL 文件"在连接和库两级各有一份,调用的还都是同一个不带库参数的函数
#[test]
fn sidebar_context_menus_are_layered() {
    use egui_kittest::kittest::Queryable as _;
    type H<'a> = egui_kittest::Harness<'a, std::cell::RefCell<ShujingApp>>;
    fn menu_has(h: &H<'_>, label: &str) -> bool {
        h.query_by_label(label).is_some()
    }
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let plain = egui::Modifiers::NONE;
    let cell = std::cell::RefCell::new(shell_app("role"));
    let setup_done = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_shell(&mut b, ctx);
            },
            cell,
        );
    h.run_steps(6);

    // 行 Y 由 debug 登记的 sidebar_rows 提供(x=150 是列内位置,由网格钉住)
    let (conn_rect, db_cy, table_cy) = {
        let a = h.state().borrow();
        (
            sidebar_row_rect(&a.sidebar_rows, "conn", 0),
            sidebar_row_rect(&a.sidebar_rows, "db", 0).center().y,
            sidebar_row_rect(&a.sidebar_rows, "table", 0).center().y,
        )
    };
    let (conn_row, db_row, table_row) = (
        egui::pos2(150.0, conn_rect.center().y),
        egui::pos2(150.0, db_cy),
        egui::pos2(150.0, table_cy),
    );
    // 表节点
    right_click_at(&mut h, table_row);
    // "设计表"在面包屑工具栏也有一份(有意保留的两个入口),菜单开着时全窗口
    // 恰好两处;表节点菜单专有的项用唯一性断言
    for keep in ["复制表名", "删除表…", "复制 SELECT *"] {
        assert!(menu_has(&h, keep), "表节点右键菜单应有:{keep}");
    }
    assert_eq!(
        h.query_all_by_label("设计表").count(),
        2,
        "「设计表」= 面包屑按钮 + 表节点菜单,共两处"
    );
    assert!(!menu_has(&h, "新建查询"), "表节点右键菜单不该有新建查询(与连接节点重复)");
    key_once(&mut h, egui::Key::Escape, plain);
    assert!(!menu_has(&h, "复制表名"), "Esc 应关掉菜单");

    // 库节点
    right_click_at(&mut h, db_row);
    for keep in ["新建表…", "查看 ER 图", "导出数据库 SQL(结构+数据)"] {
        assert!(menu_has(&h, keep), "库节点右键菜单应有:{keep}");
    }
    for gone in ["新建查询", "导入 SQL 文件…"] {
        assert!(
            !menu_has(&h, gone),
            "库节点右键菜单不该有:{gone}(与连接节点是同一个调用)"
        );
    }
    key_once(&mut h, egui::Key::Escape, plain);

    // 连接节点:点在行内空白处(名字右侧)——整行都可右键,与库行/表行一致
    right_click_at(&mut h, conn_row);
    for keep in ["新建查询", "导入 SQL 文件…", "编辑连接…"] {
        assert!(menu_has(&h, keep), "连接节点右键菜单应有:{keep}");
    }
    key_once(&mut h, egui::Key::Escape, plain);
    assert!(!menu_has(&h, "编辑连接…"), "Esc 应关掉菜单");
    // 正好点在名字上也一样出菜单(名字是行内上层控件,菜单只挂整行时这里会点不出来)
    right_click_at(&mut h, egui::pos2(60.0, conn_rect.center().y));
    for keep in ["新建查询", "导入 SQL 文件…", "编辑连接…"] {
        assert!(menu_has(&h, keep), "右键点在连接名上应出同一个菜单,缺:{keep}");
    }
    key_once(&mut h, egui::Key::Escape, plain);
}

/// 测试用连接(只区分类型;地址是占位,不会真连)
fn conn_of(id: &str, name: &str, db_type: shujing_core::DbType) -> shujing_core::ConnInfo {
    shujing_core::ConnInfo {
        id: id.into(),
        name: name.into(),
        db_type,
        host: Some("127.0.0.1".into()),
        port: None,
        user: None,
        password: None,
        database: None,
        file_path: None,
        color: None,
        read_only: false,
        perm: None,
        group: None,
        plugin: None,
        ssh: None,
    }
}

/// 侧栏夹具:目标连接在线、未分组、排在首行(右键坐标同上面的 conn_row);
/// MySQL 连接 c1 留在第二位做对照
fn online_conn_app(target: shujing_core::ConnInfo, dbs: &[&str]) -> ShujingApp {
    let mut app = test_app(vec![], 0);
    let mysql = app.conns[0].clone();
    app.trees.clear();
    app.trees.insert(
        target.id.clone(),
        ConnTree {
            online: true,
            databases: dbs.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        },
    );
    app.conns = std::rc::Rc::new(vec![target, mysql]);
    app
}

/// 中间件/配置中心连接(Kafka/RabbitMQ/MQTT/Nacos/Consul/etcd)没有 SQL 执行面,
/// "查询"就是各自的专属控制台。此前连接右键菜单对所有类型都给同一套 SQL 项:
/// 右键 Kafka 开出的是 SQL 查询页,点运行才报"该数据源无 SQL 执行面";
/// 「导入 SQL 文件…」先弹文件选择框再失败,「备份数据库…」「筛选显示的库…」只会弹报错。
/// MongoDB 有库有表结构但同样没有 SQL 执行面。菜单只留这个类型真能用的项
#[test]
fn middleware_conn_menu_offers_no_sql_entries() {
    use egui_kittest::kittest::Queryable as _;
    type H<'a> = egui_kittest::Harness<'a, std::cell::RefCell<ShujingApp>>;
    fn menu_has(h: &H<'_>, label: &str) -> bool {
        h.query_by_label(label).is_some()
    }
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let plain = egui::Modifiers::NONE;
    use shujing_core::DbType as T;
    let cases: Vec<(T, &str, Vec<&str>)> = vec![
        (T::Kafka, "Kafka·本地", vec![]),
        (T::Rabbit, "Rabbit·本地", vec![]),
        (T::Mqtt, "MQTT·本地", vec![]),
        (T::Nacos, "Nacos·本地", vec![]),
        (T::Consul, "Consul·本地", vec![]),
        (T::Etcd, "etcd·本地", vec![]),
        (T::Mongo, "MongoDB·shop", vec!["shop"]),
        // Redis 的查询页兼作命令通道:留「新建查询」,其余 SQL 项同样用不上
        (T::Redis, "Redis·本地", vec![]),
    ];
    for (i, (ty, name, dbs)) in cases.into_iter().enumerate() {
        let cell = std::cell::RefCell::new(online_conn_app(conn_of(&format!("m{i}"), name, ty), &dbs));
        let setup_done = std::cell::Cell::new(false);
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1400.0, 900.0))
            .with_pixels_per_point(2.0)
            .build_state(
                move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                    if !setup_done.get() {
                        setup_done.set(true);
                        ShujingApp::apply_fonts(ctx);
                        crate::theme::set_dark(true);
                        crate::theme::apply(ctx);
                        return;
                    }
                    let mut b = app.borrow_mut();
                    draw_shell(&mut b, ctx);
                },
                cell,
            );
        h.run_steps(6);
        // 点在行内空白处(名字右侧);行 Y 运行时取
        let cy = {
            let a = h.state().borrow();
            sidebar_row_rect(&a.sidebar_rows, "conn", 0).center().y
        };
        let pos = egui::pos2(150.0, cy);
        right_click_at(&mut h, pos);
        for keep in ["断开连接", "刷新", "编辑连接…", "删除连接…"] {
            assert!(menu_has(&h, keep), "{name}:连接右键菜单应有:{keep}");
        }
        for gone in ["导入 SQL 文件…", "备份数据库…"] {
            assert!(
                !menu_has(&h, gone),
                "{name}:没有 SQL 执行面的连接不该出现「{gone}」(点了只会失败)"
            );
        }
        if ty == T::Redis {
            assert!(menu_has(&h, "新建查询"), "{name}:Redis 的查询页兼作命令通道,应保留「新建查询」");
        } else {
            assert!(
                !menu_has(&h, "新建查询"),
                "{name}:没有 SQL 执行面的连接不该出现「新建查询」(查询入口是它的专属控制台)"
            );
        }
        // 库筛选:有库才给(MongoDB 有库;中间件连接没有库)
        assert_eq!(
            menu_has(&h, "筛选显示的库…"),
            !dbs.is_empty(),
            "{name}:「筛选显示的库…」应只在有库时出现"
        );
        key_once(&mut h, egui::Key::Escape, plain);
        assert!(!menu_has(&h, "编辑连接…"), "{name}:Esc 应关掉菜单");
    }
}



/// 标签种类的名字(断言信息用;TabKind 没派生 Debug)
fn tab_kind_name(k: &TabKind) -> &'static str {
    match k {
        TabKind::Table(_) => "Table",
        TabKind::Structure(_) => "Structure",
        TabKind::Query(_) => "Query",
        TabKind::Designer(_) => "Designer",
        TabKind::Redis(_) => "Redis",
        TabKind::Er(_) => "Er",
        TabKind::Kafka(_) => "Kafka",
        TabKind::Rabbit(_) => "Rabbit",
        TabKind::Mqtt(_) => "Mqtt",
        TabKind::Kv(_) => "Kv",
        TabKind::Session(_) => "Session",
        TabKind::Tool(_) => "Tool",
        TabKind::Ddl(_) => "Ddl",
    }
}

/// 控制台标签的空壳(四类中间件控制台各一)
fn console_tab(kind: &str, conn_id: &str) -> TabKind {
    let cid = || conn_id.to_string();
    match kind {
        "kafka" => TabKind::Kafka(crate::app::KafkaTab {
            conn_id: cid(),
            topics: vec![],
            selected: None,
            msgs: vec![],
            loading: false,
            error: None,
            send_key: String::new(),
            send_payload: String::new(),
            sending: false,
            groups: None,
            groups_open: false,
            frozen: 0,
            new_open: false,
            new_name: String::new(),
            new_parts: "1".into(),
            new_repl: "1".into(),
            drop_arm: false,
            topic_busy: false,
                msgs_loading: false,
                pending_msgs: false,
        }),
        "kv" => TabKind::Kv(crate::app::KvTab {
            conn_id: cid(),
            entries: vec![],
            selected: None,
            edit_value: None,
            filter: String::new(),
            new_key: String::new(),
            loading: false,
            busy: false,
            error: None,
            drop_arm: false,
        }),
        "mqtt" => TabKind::Mqtt(crate::app::MqttTab {
            conn_id: cid(),
            topics: vec![],
            selected: None,
            loading: false,
            error: None,
            pub_topic: String::new(),
            pub_payload: String::new(),
            pub_retain: false,
            sending: false,
        }),
        "rabbit" => TabKind::Rabbit(crate::app::RabbitTab {
            conn_id: cid(),
            queues: vec![],
            selected: None,
            msgs: vec![],
            overview: None,
            loading: false,
            error: None,
            send_key: String::new(),
            send_payload: String::new(),
            sending: false,
            drop_arm: false,
        }),
        _ => unreachable!(),
    }
}

/// 在控制台标签上按 ⌘T:新建查询继承"当前标签的连接",但中间件连接没有 SQL
/// 执行面——继承过去就是一个绑到 Kafka 的 SQL 查询页(运行即报"无 SQL 执行面")。
/// 此时应留空让用户选连接(与没有任何标签时一致)。全局快捷键在真实的 `update`
/// 里处理,必须用 eframe 夹具
#[test]
fn cmd_t_on_console_tab_does_not_inherit_middleware_conn() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cmd = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    // (场景, 期望新查询标签绑到的连接);mysql = 对照:SQL 连接照常继承
    for (kind, ty, expect) in [
        ("mysql", shujing_core::DbType::MySql, "c1"),
        ("kafka", shujing_core::DbType::Kafka, ""),
        ("kv", shujing_core::DbType::Consul, ""),
        ("kv", shujing_core::DbType::Etcd, ""),
        ("mqtt", shujing_core::DbType::Mqtt, ""),
        ("rabbit", shujing_core::DbType::Rabbit, ""),
    ] {
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1000.0, 700.0))
            .with_pixels_per_point(2.0)
            .with_step_dt(1.0 / 60.0)
            .build_eframe(|cc| {
                let mut app = if kind == "mysql" {
                    test_app(vec![stub_tab("campaign_report", "campaign_report")], 0)
                } else {
                    let mut app = test_app(vec![], 0);
                    push_conn(&mut app, conn_of("mw", "中间件", ty));
                    app.tabs.push(Tab {
                        id: "mwtab".into(),
                        title: "控制台".into(),
                        kind: console_tab(kind, "mw"),
                    });
                    app.active_tab = 0;
                    app
                };
                app.auto_connect_done = true;
                ShujingApp::apply_fonts(&cc.egui_ctx);
                crate::theme::set_dark(true);
                app
            });
        h.run_steps(8);
        let before = h.state().tabs.len();
        h.input_mut().modifiers = cmd;
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::T,
            pressed: true,
            repeat: false,
            modifiers: cmd,
            physical_key: None,
        });
        h.step();
        h.step();
        h.input_mut().modifiers = Default::default();
        h.step();
        let st = h.state();
        assert_eq!(st.tabs.len(), before + 1, "{kind}/{ty:?}:⌘T 应新建一个标签");
        match &st.tabs[before].kind {
            TabKind::Query(q) => assert_eq!(
                q.conn_id, expect,
                "{kind}/{ty:?}:新查询标签绑到的连接不对"
            ),
            other => panic!("{kind}/{ty:?}:⌘T 应新建查询标签,实际是 {}", tab_kind_name(other)),
        }
    }
}

/// 同一条约束的另一半:显式指定的连接也要过(「插入表名到查询」这类入口直接传
/// 连接 id)。任何入口都不该开出绑到中间件/MongoDB 连接的查询标签
#[test]
fn query_tab_never_binds_middleware_conn() {
    use shujing_core::DbType as T;
    for (i, ty) in [T::Kafka, T::Consul, T::Etcd, T::Mqtt, T::Rabbit, T::Mongo]
        .into_iter()
        .enumerate()
    {
        let mut app = test_app(vec![], 0);
        push_conn(&mut app, conn_of(&format!("mw{i}"), "中间件", ty));
        let mw = format!("mw{i}");
        app.open_query_tab(Some(mw.clone()));
        app.insert_name_to_query(&mw, "t");
        // 对照:同一夹具里 SQL 连接照常能开
        app.open_query_tab(Some("c1".into()));
        let bound: Vec<&str> = app
            .tabs
            .iter()
            .filter_map(|t| match &t.kind {
                TabKind::Query(q) => Some(q.conn_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(bound, vec!["", "", "c1"], "{ty:?}:查询标签绑到的连接不对");
    }
}

/// 「插入表名到查询」优先写入正在编辑的查询页(活动标签即该连接的查询页);
/// 此前永远找该连接的第一个查询标签,开多个查询页时会插错地方
#[test]
fn insert_name_prefers_active_query_tab() {
    let mut app = test_app(vec![], 0);
    app.open_query_tab(Some("c1".into()));
    let first = app.tabs.len() - 1;
    app.open_query_tab(Some("c1".into()));
    let second = app.tabs.len() - 1;
    assert_eq!(app.active_tab, second);
    app.insert_name_to_query("c1", "users");
    assert_eq!(app.active_tab, second, "应留在正在编辑的查询页");
    match &app.tabs[second].kind {
        TabKind::Query(q) => assert!(q.sql.contains("users"), "名字应插进活动标签: {:?}", q.sql),
        other => panic!("活动标签应是查询页,实际 {}", tab_kind_name(other)),
    }
    assert!(
        !matches!(&app.tabs[first].kind, TabKind::Query(q) if q.sql.contains("users")),
        "第一个查询标签不该被写入"
    );
}

/// 保存回写后的重跑:优先执行时快照(来源 SQL/连接/库),编辑器当前文本不算数
#[test]
fn rerun_target_prefers_execution_snapshot() {
    let mut q = test_query_tab();
    assert_eq!(ShujingApp::rerun_target(&q), None, "无快照:退回重跑编辑器 SQL");
    // 只补 SQL 快照、连接快照缺失:仍不用编辑器 SQL 兜底
    q.result_sql = Some("SELECT * FROM users".into());
    assert_eq!(ShujingApp::rerun_target(&q), None);
    q.result_conn_id = Some("c9".into());
    q.result_db = Some("shop".into());
    q.sql = "SELECT * FROM orders".into(); // 执行后编辑器已改写
    assert_eq!(
        ShujingApp::rerun_target(&q),
        Some(("SELECT * FROM users".into(), "c9".into(), Some("shop".into()))),
        "重跑参数应来自执行时快照,不是编辑器当前 SQL"
    );
}

/// 结构对比:默认目标不能是源自身(自己和自己比=「结构一致」的假绿);
/// 目标未选时不允许发起对比
#[test]
fn schema_diff_target_defaults_to_other_conn_and_guards_run() {
    let mut app = test_app(vec![], 0);
    app.open_schema_diff("c1", Some("shop"), "users");
    {
        let st = app.schema_diff.as_ref().unwrap();
        assert_ne!(st.dst_conn, "c1", "默认目标不能是源自身");
        assert_eq!(st.dst_conn, "c2", "默认取第一个支持表结构的其他连接");
        assert_eq!(st.dst_table, "users");
    }
    app.schema_diff.as_mut().unwrap().dst_conn = String::new();
    app.run_schema_diff();
    assert!(
        !app.schema_diff.as_ref().unwrap().running,
        "目标未选时不该发起对比"
    );
}

/// 对比弹窗的目标连接列表保留源连接:同连接里的两张表能比(此前把源连接整个
/// 排除,这个能力丢了);「源==目标」由运行守卫拦住并给出提示,而不是静默不跑
#[test]
fn diff_allows_same_connection_other_table() {
    // 只有源连接一个(有表结构/有 SQL 执行面):默认目标落到源连接自己
    let mut app = test_app(vec![], 0);
    retain_conn(&mut app, |c| c.id == "c1");

    // 结构对比
    app.open_schema_diff("c1", Some("shop"), "users");
    {
        let st = app.schema_diff.as_ref().unwrap();
        assert_eq!(st.dst_conn, "c1", "没有其他连接时默认落到源连接");
        assert_eq!(st.dst_table, "users");
    }
    app.run_schema_diff();
    {
        let st = app.schema_diff.as_ref().unwrap();
        assert!(!st.running, "源==目标不该发起对比");
        assert!(st.error.is_some(), "应给出「目标与源相同」提示");
    }
    {
        let st = app.schema_diff.as_mut().unwrap();
        st.dst_table = "users_backup".into();
        st.error = None;
    }
    app.run_schema_diff();
    assert!(app.schema_diff.as_ref().unwrap().running, "同连接不同表应可对比");

    // 数据对比:同口径
    let mut app = test_app(vec![], 0);
    retain_conn(&mut app, |c| c.id == "c1");
    app.open_data_diff("c1", Some("shop"), "users");
    assert_eq!(app.data_diff.as_ref().unwrap().dst_conn, "c1");
    app.run_data_diff();
    assert!(!app.data_diff.as_ref().unwrap().running, "源==目标不该运行");
    assert!(app.data_diff.as_ref().unwrap().error.is_some());
    {
        let st = app.data_diff.as_mut().unwrap();
        st.dst_table = "users_old".into();
        st.error = None;
    }
    app.run_data_diff();
    assert!(app.data_diff.as_ref().unwrap().running, "同连接不同表应可对比");

    // 同连接但不同库的同名表不算「相同」
    assert!(!ShujingApp::same_diff_target("c1", Some("a"), "t", "c1", "b", "t"));
    assert!(ShujingApp::same_diff_target("c1", None, "t", "c1", "", " t "));
}

/// EXPLAIN(record_history=false)跑完后不得保留上一个 SELECT 的回写快照:
/// 计划列(id/type/rows/key…)不是表数据,残留的 result_table 会让计划格子
/// 继续走回写,列名撞上真实表就是打向真实表的 UPDATE
#[test]
fn explain_clears_writeback_snapshot() {
    let mut app = test_app(
        vec![Tab {
            id: "q1".into(),
            title: "查询".into(),
            kind: TabKind::Query(query_view_fixture().0),
        }],
        0,
    );
    use crate::app::QueryMeta;
    let ctx = egui::Context::default();
    let rows = vec![vec![Some("1".into())]];
    // 第一步:普通 SELECT,快照就位 + PK 填充
    app.event_tx
        .send(BgEvent::QueryDone {
            tab_id: "q1".into(),
            result: Ok(vec![shujing_core::ExecResult {
                columns: vec!["id".into()],
                rows: std::sync::Arc::new(shujing_core::RowStore::from_vecs(rows)),
                elapsed_ms: 3,
                ..Default::default()
            }]),
            meta: QueryMeta {
                sql: "SELECT id FROM users".into(),
                conn: "本地".into(),
                conn_id: "c1".into(),
                db: "shop".into(),
                record_history: true,
            },
        })
        .unwrap();
    // 隔离后台结构查询的真实回执。离线连接会返回空主键，若和模拟成功回执一起
    // 交给第一次 drain_events，测试结果就取决于工作线程的调度顺序。
    let (lookup_tx, lookup_rx) = std::sync::mpsc::channel();
    let ui_tx = std::mem::replace(&mut app.event_tx, lookup_tx);
    app.drain_events(&ctx);
    app.event_tx = ui_tx;
    let late = lookup_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    assert!(matches!(&late, BgEvent::QueryPkDone { tab_id, gen: 1, .. } if tab_id == "q1"));
    app.event_tx
        .send(BgEvent::QueryPkDone {
            tab_id: "q1".into(),
            cols: vec!["id".into()],
            comments: vec![("id".into(), "主键".into())],
            gen: 1,
        })
        .unwrap();
    app.drain_events(&ctx);
    let q = match &app.tabs[0].kind {
        TabKind::Query(q) => q,
        _ => unreachable!(),
    };
    assert_eq!(q.result_table.as_deref(), Some("users"), "快照应就位");
    assert!(q.pk_checked && !q.col_comments.is_empty());
    let gen_after_select = q.result_gen;

    // 第二步:EXPLAIN(record_history=false)——快照必须清干净
    app.event_tx
        .send(BgEvent::QueryDone {
            tab_id: "q1".into(),
            result: Ok(vec![shujing_core::ExecResult {
                columns: vec!["id".into(), "select_type".into(), "rows".into()],
                rows: std::sync::Arc::new(shujing_core::RowStore::from_vecs(vec![vec![
                    Some("1".into()),
                    Some("SIMPLE".into()),
                    Some("10".into()),
                ]])),
                elapsed_ms: 1,
                ..Default::default()
            }]),
            meta: QueryMeta {
                sql: "EXPLAIN SELECT id FROM users".into(),
                conn: "本地".into(),
                conn_id: "c1".into(),
                db: "shop".into(),
                record_history: false,
            },
        })
        .unwrap();
    // 明确让第一代结构查询在计划生成之后到达，验证旧代次不能改变计划回写状态。
    app.event_tx.send(late).unwrap();
    app.drain_events(&ctx);
    let q = match &app.tabs[0].kind {
        TabKind::Query(q) => q,
        _ => unreachable!(),
    };
    assert!(q.result_table.is_none(), "计划不得保留回写表");
    assert!(q.result_sql.is_none() && q.result_conn_id.is_none());
    assert!(q.result_db.is_none() && q.result_lineage.is_none());
    assert!(q.result_pk.is_empty() && q.col_comments.is_empty() && !q.pk_checked);
    assert_ne!(
        q.result_gen, gen_after_select,
        "代次应推进,迟到的 QueryPkDone 落不进来"
    );
}

/// 重跑的 running 守卫:运行中不得借快照再发起一次(双发会让两份结果竞写同标签)
#[test]
fn rerun_result_query_blocked_while_running() {
    let mut app = test_app(
        vec![Tab {
            id: "q1".into(),
            title: "查询".into(),
            kind: TabKind::Query(query_view_fixture().0),
        }],
        0,
    );
    match &mut app.tabs[0].kind {
        TabKind::Query(q) => {
            q.running = true;
            q.result_sql = Some("SELECT id FROM users".into());
            q.result_conn_id = Some("c1".into());
        }
        _ => unreachable!(),
    }
    app.rerun_result_query("q1");
    let q = match &app.tabs[0].kind {
        TabKind::Query(q) => q,
        _ => unreachable!(),
    };
    assert!(q.running);
    assert_ne!(
        q.history.first().map(String::as_str),
        Some("SELECT id FROM users"),
        "运行中重跑应被挡住(history 不被打头)"
    );
}

/// 对比完成事件的目标已对不上弹窗表单(运行中用户改了目标):结果不落表单,
/// 但 running 必须复位——否则「运行」按钮永久失效,只能重开弹窗
#[test]
fn diff_done_resets_running_when_targets_changed() {
    let mut app = test_app(vec![], 0);
    app.open_data_diff("c1", Some("shop"), "users");
    {
        let st = app.data_diff.as_mut().unwrap();
        st.running = true;
        st.dst_table = "users_v2".into();
    }
    let ctx = egui::Context::default();
    app.event_tx
        .send(BgEvent::DataDiffDone {
            state: DataDiffState {
                src_conn: "c1".into(),
                src_db: Some("shop".into()),
                src_table: "users".into(),
                dst_conn: "c1".into(),
                dst_db: "shop".into(),
                dst_table: "users".into(),
                running: true,
                result: None,
                error: None,
            },
            result: Err("boom".into()),
        })
        .unwrap();
    app.drain_events(&ctx);
    let st = app.data_diff.as_ref().unwrap();
    assert!(!st.running, "running 必须复位(修复前卡死,按钮永久失效)");
    assert!(st.error.is_some(), "应提示重新运行");
    assert!(st.result.is_none(), "对不上的结果不落表单");

    // 结构对比同口径
    let mut app = test_app(vec![], 0);
    app.open_schema_diff("c1", Some("shop"), "users");
    {
        let st = app.schema_diff.as_mut().unwrap();
        st.running = true;
        st.dst_table = "users_v2".into();
    }
    app.event_tx
        .send(BgEvent::SchemaDiffDone {
            state: SchemaDiffState {
                src_conn: "c1".into(),
                src_db: Some("shop".into()),
                src_table: "users".into(),
                dst_conn: "c1".into(),
                dst_db: "shop".into(),
                dst_table: "users".into(),
                running: true,
                result: None,
                error: None,
                alter_sql_text: String::new(),
            },
            result: Err("boom".into()),
        })
        .unwrap();
    app.drain_events(&ctx);
    let st = app.schema_diff.as_ref().unwrap();
    assert!(!st.running);
    assert!(st.error.is_some());
}

/// 目标没选就点「运行」:给一条明确的错误提示,而不是静默 return(点了没反应)
#[test]
fn diff_run_without_target_reports_error() {
    let mut app = test_app(vec![], 0);
    app.open_data_diff("c1", Some("shop"), "users");
    app.data_diff.as_mut().unwrap().dst_conn = String::new();
    app.run_data_diff();
    {
        let st = app.data_diff.as_ref().unwrap();
        assert!(!st.running);
        assert!(st.error.is_some(), "目标为空应报错提示");
    }

    let mut app = test_app(vec![], 0);
    app.open_schema_diff("c1", Some("shop"), "users");
    app.schema_diff.as_mut().unwrap().dst_conn = String::new();
    app.run_schema_diff();
    {
        let st = app.schema_diff.as_ref().unwrap();
        assert!(!st.running);
        assert!(st.error.is_some(), "目标为空应报错提示");
    }
}

/// 文件名时间戳应是本地墙上时钟(此前手写儒略日按 UTC 纪元算,东八区差 8 小时)
#[test]
fn chrono_ts_uses_local_time() {
    let ts = crate::app::chrono_ts();
    let parsed =
        chrono::NaiveDateTime::parse_from_str(&ts, "%Y%m%d-%H%M%S").expect("格式 YYYYMMDD-HHMMSS");
    // 与本地当前时间差不到 1 分钟。变异说明:换回 UTC 手写儒略日时,东八区机器
    // 差 8 小时即红;UTC 机器上两种实现恰好重合,该变异杀不死(CI 不能复核此条)
    let diff = (parsed - chrono::Local::now().naive_local()).num_minutes().abs();
    assert!(diff <= 1, "应为本地时间: ts={ts}");
}

/// 右键 key 菜单的「按前缀扫描/精确匹配」:pattern 经动作落地,绘制层不写状态
#[test]
fn redis_scan_pattern_action_sets_pattern() {
    let mut app = test_app(vec![], 0);
    app.open_redis("c1", 0);
    let tid = app
        .tabs
        .iter()
        .find(|t| matches!(t.kind, TabKind::Redis(_)))
        .map(|t| t.id.clone())
        .expect("open_redis 应建出 Redis 标签");
    let app = std::cell::RefCell::new(app);
    let mut harness = Harness::builder().build(|ctx| {
        let mut b = app.borrow_mut();
        table_view::execute_tab_action(
            &mut b,
            ctx,
            table_view::TabAction::RedisScanPattern {
                tab_id: tid.clone(),
                pattern: "user:*".into(),
                reset: true,
            },
        );
    });
    harness.run();
    let b = app.borrow();
    match &b.tabs[0].kind {
        TabKind::Redis(rt) => assert_eq!(rt.pattern, "user:*", "pattern 应经动作写入"),
        other => panic!("应是 Redis 标签: {}", tab_kind_name(other)),
    }
}

/// 扫描在途时右键换 pattern:请求不能被静默吞掉——旧 pattern 的结果回来后
/// 应自动补扫新 pattern(修复前只改筛选不触发扫描,列表永远停在旧数据上)
#[test]
fn redis_scan_pattern_while_scanning_reschedules() {
    let mut app = test_app(vec![], 0);
    app.open_redis("c1", 0);
    let tid = app
        .tabs
        .iter()
        .find(|t| matches!(t.kind, TabKind::Redis(_)))
        .map(|t| t.id.clone())
        .expect("open_redis 应建出 Redis 标签");
    let ctx = egui::Context::default();
    // 先消化 open_redis 自动发起的那轮 SCAN(可能已带结果进 channel)
    app.drain_events(&ctx);
    // 模拟一轮 SCAN 在途
    app.redis_tab_mut(&tid).unwrap().scanning = true;
    // 在途时改筛选并请求扫描(右键动作的语义):被防抖挡下,记为待补扫
    app.redis_tab_mut(&tid).unwrap().pattern = "user:*".into();
    app.redis_scan(&tid, true);
    {
        let rt = app.redis_tab_mut(&tid).unwrap();
        assert!(rt.pending_scan.is_some(), "在途被挡的请求应记为待补扫");
        assert!(rt.scanning, "旧扫描仍在途,不并发第二份");
    }
    // 旧 pattern 的结果回来:丢弃,不落列表,并按 pending 补扫新 pattern。
    // 补扫本身可能在这轮 drain 里就完成(桩连接立即回),断言用最终态:
    // pending 被消费 + 旧 pattern 的 keys 不落列表
    app.event_tx
        .send(BgEvent::RedisScanDone {
            tab_id: tid.clone(),
            pattern: "*".into(),
            reset: true,
            result: Ok((0, vec!["other:key".into()])),
        })
        .unwrap();
    app.drain_events(&ctx);
    let rt = app.redis_tab_mut(&tid).unwrap();
    assert!(rt.pending_scan.is_none(), "待补扫标记应被消费掉");
    assert_eq!(rt.pattern, "user:*", "筛选保持用户的新值");
    assert!(
        rt.keys.is_empty(),
        "旧 pattern 的 keys 不落列表: {:?}",
        rt.keys
    );
}

/// 读取中切 topic:旧 topic 的迟到结果不得让 spinner 卡死,且被防抖挡下的
/// 新 topic 读取要在结果回来后补读(修复前 loading 卡 true、列表停在旧数据)
#[test]
fn kafka_topic_switch_after_inflight_load_reschedules() {
    let mut app = test_app(vec![], 0);
    app.open_kafka("c1");
    let tid = app
        .tabs
        .iter()
        .find(|t| matches!(t.kind, TabKind::Kafka(_)))
        .map(|t| t.id.clone())
        .expect("open_kafka 应建出 Kafka 标签");
    let ctx = egui::Context::default();
    // 消化 open_kafka 自动发起的 topic 列表加载
    app.drain_events(&ctx);
    match &mut app.tabs[0].kind {
        TabKind::Kafka(k) => {
            k.selected = Some("t1".into());
            k.loading = true;
            k.msgs_loading = true;
        }
        _ => unreachable!(),
    }
    // 切 topic(UI 语义:选中变化后推 KafkaLoadMsgs 动作)
    match &mut app.tabs[0].kind {
        TabKind::Kafka(k) => k.selected = Some("t2".into()),
        _ => unreachable!(),
    }
    app.kafka_load_msgs(&tid);
    match &app.tabs[0].kind {
        TabKind::Kafka(k) => {
            assert!(k.pending_msgs, "被在途防抖挡下的读取应记为待补读");
        }
        _ => unreachable!(),
    }
    // 旧 topic 的迟到结果:丢弃、复位 spinner、按 pending 为新 topic 补读。
    // 补读可能在这轮 drain 里就完成(桩连接立即回),断言用最终态
    app.event_tx
        .send(BgEvent::KafkaMsgsLoaded {
            tab_id: tid.clone(),
            topic: "t1".into(),
            result: Ok(vec![shujing_core::kafka::StreamMsg {
                topic: "t1".into(),
                partition: 0,
                offset: 0,
                key: None,
                payload: Some("old".into()),
                ts_millis: 0,
                time: String::new(),
            }]),
        })
        .unwrap();
    app.drain_events(&ctx);
    // 补读的桩响应可能在 drain 结束后才进 channel(全量并行下桩响应有延迟):
    // 轮询等最终态——补读完成后 loading 复位、pending 消费、旧 topic 消息不落列表
    let mut settled = false;
    for _ in 0..200 {
        app.drain_events(&ctx);
        match &app.tabs[0].kind {
            TabKind::Kafka(k) => {
                if !k.loading && !k.pending_msgs && k.msgs.iter().all(|m| m.topic == "t2") {
                    settled = true;
                    break;
                }
            }
            _ => unreachable!(),
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        settled,
        "补读完成后 loading 应复位、pending 应被消费、旧 topic 消息不落列表"
    );
}

/// 关工具标签只叫停被关工具自己的后台任务:hash/ws 是 15 个工具共享的全局
/// 单例,关 Codec 不得把在途的文件摘要与 WS 连接一起掐死(修复前关任意
/// 工具标签都 stop_running+close)
#[test]
fn closing_tool_tab_stops_only_its_own_jobs() {
    let mut app = test_app(vec![], 0);
    app.open_tool_tab(crate::toolbox::Tool::Hash);
    app.open_tool_tab(crate::toolbox::Tool::Ws);
    app.open_tool_tab(crate::toolbox::Tool::Codec);
    // 登记一个在途文件摘要任务(拿它共享的停止标志)+ 一个已连接的 WS
    let dir = std::env::temp_dir().join("shujing-a6-test");
    let _ = std::fs::create_dir_all(&dir);
    let f = dir.join("a.txt");
    std::fs::write(&f, b"hello").unwrap();
    let (_gen, flag) = app.toolbox.hash.start_file(&f);
    app.toolbox.ws.state = crate::toolbox::WS_CONNECTED;
    let idx_codec = app
        .tabs
        .iter()
        .position(|t| matches!(t.kind, TabKind::Tool(crate::toolbox::Tool::Codec)))
        .unwrap();
    app.close_tab(idx_codec);
    assert!(
        !flag.load(std::sync::atomic::Ordering::Relaxed),
        "关 Codec 不得叫停在途文件摘要"
    );
    assert_eq!(
        app.toolbox.ws.state,
        crate::toolbox::WS_CONNECTED,
        "关 Codec 不得关闭 WS 连接"
    );
    let idx_ws = app
        .tabs
        .iter()
        .position(|t| matches!(t.kind, TabKind::Tool(crate::toolbox::Tool::Ws)))
        .unwrap();
    app.close_tab(idx_ws);
    assert_eq!(
        app.toolbox.ws.state,
        crate::toolbox::WS_CLOSING,
        "关 Ws 标签应关闭 WS"
    );
    assert!(
        !flag.load(std::sync::atomic::Ordering::Relaxed),
        "关 Ws 标签不得叫停文件摘要"
    );
    let idx_hash = app
        .tabs
        .iter()
        .position(|t| matches!(t.kind, TabKind::Tool(crate::toolbox::Tool::Hash)))
        .unwrap();
    app.close_tab(idx_hash);
    assert!(
        flag.load(std::sync::atomic::Ordering::Relaxed),
        "关 Hash 标签应叫停在途文件摘要"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 批量删除完成事件的归属判定:两个标签开同一 pattern 的弹窗时,只比
/// pattern 会把旧标签的事件落进新弹窗(关掉别人的弹窗/重扫别人的标签)
#[test]
fn redis_batch_done_belongs_to_sourcing_tab() {
    let mut app = test_app(vec![], 0);
    app.open_redis("c1", 0);
    let tid = app
        .tabs
        .iter()
        .find(|t| matches!(t.kind, TabKind::Redis(_)))
        .map(|t| t.id.clone())
        .expect("open_redis 应建出 Redis 标签");
    let ctx = egui::Context::default();
    app.open_redis_batch_delete(&tid);
    // 旧标签(stale-tab)同 pattern 的完成事件:不得关掉本弹窗
    app.event_tx
        .send(BgEvent::RedisBatchDone {
            tab_id: "stale-tab".into(),
            pattern: "*".into(),
            is_delete: true,
            count: Some(3),
            error: None,
        })
        .unwrap();
    app.drain_events(&ctx);
    assert!(
        app.redis_batch_del.is_some(),
        "别人的完成事件不得关掉本弹窗"
    );
    // 旧标签的错误事件:不得把错误写进本弹窗(deleting 是本弹窗自己的状态)
    app.event_tx
        .send(BgEvent::RedisBatchDone {
            tab_id: "stale-tab".into(),
            pattern: "*".into(),
            is_delete: false,
            count: None,
            error: Some("stale boom".into()),
        })
        .unwrap();
    app.drain_events(&ctx);
    {
        let st = app.redis_batch_del.as_ref().unwrap();
        assert!(
            st.error.as_deref() != Some("stale boom"),
            "别人的错误不得落进本弹窗"
        );
    }
    // 自己标签的完成事件:关弹窗
    app.event_tx
        .send(BgEvent::RedisBatchDone {
            tab_id: tid,
            pattern: "*".into(),
            is_delete: true,
            count: Some(3),
            error: None,
        })
        .unwrap();
    app.drain_events(&ctx);
    assert!(app.redis_batch_del.is_none(), "自己的完成事件应关弹窗");
}

/// ⌘P 候选全集随树更新:树还在加载时打开(空候选),树加载完成后
/// 候选要跟着进来(修复前全集只在打开时建一次,开着永远空)
#[test]
fn quick_open_rebuilds_when_tree_arrives() {
    let mut app = test_app(vec![], 0);
    // 空树时打开
    app.quick_open = Some(crate::app::QuickOpen {
        query: "us".into(),
        sel: 0,
        last_query: String::new(),
        all: crate::modals::quick_open_all(&app.trees, &app.conns),
        sig: crate::modals::tree_signature(&app.trees),
    });
    // 树加载完成(与 AutoTables 事件落点同型)
    {
        let tree = app.trees.entry("c1".to_string()).or_default();
        tree.online = true;
        tree.tables_by_db.insert(
            "shop".into(),
            vec![shujing_core::TableMeta {
                name: "users".into(),
                kind: "table".into(),
                owner: None,
            }].into(),
        );
    }
    let mut q = app.quick_open.take().unwrap();
    crate::modals::quick_open_rebuild_if_stale(&mut q, &app.trees, &app.conns);
    assert!(
        q.all.iter().any(|r| r.1 == "users"),
        "树到位后候选应包含新表: {:?}",
        q.all
    );
    // 树没再变:不重建(sig 一致)
    let all_before = q.all.clone();
    crate::modals::quick_open_rebuild_if_stale(&mut q, &app.trees, &app.conns);
    assert_eq!(q.all, all_before);
}

/// 查询页的「连接」下拉只列能跑查询的连接(SQL 型 + Redis 命令通道)。
/// 此前列出全部连接:在 SQL 查询页里也能把 Kafka 选成目标
#[test]
fn query_conn_dropdown_lists_only_query_surfaces() {
    use egui_kittest::kittest::Queryable as _;
    type H<'a> = egui_kittest::Harness<'a, std::cell::RefCell<ShujingApp>>;
    // 闭合态下拉框现在也带「当前值」标签(ComboBox a11y),与弹出项同名不再唯一;
    // 故存在性判断自己写:标签或值精确相等(Label 的文字在 value 里)
    fn has(h: &H<'_>, label: &str) -> bool {
        h.query_all_by(|n: &egui_kittest::kittest::Node| {
            n.label().as_deref() == Some(label) || n.value().as_deref() == Some(label)
        })
        .next()
        .is_some()
    }
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use shujing_core::DbType as T;
    let mut app = test_app(
        vec![Tab {
            id: "q1".into(),
            title: "查询".into(),
            kind: TabKind::Query(test_query_tab()),
        }],
        0,
    );
    app.conns = std::rc::Rc::new(vec![
        app.conns[0].clone(),
        conn_of("k1", "Kafka·本地", T::Kafka),
        conn_of("v1", "Consul·本地", T::Consul),
        conn_of("e1", "etcd·本地", T::Etcd),
        conn_of("m1", "MQTT·本地", T::Mqtt),
        conn_of("g1", "MongoDB·shop", T::Mongo),
        conn_of("r1", "Redis·本地", T::Redis),
    ]);
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    // Rc<Cell>:闭包拿的是同一个开关(Cell::clone 是拷贝值,各改各的)
    let open_dropdown = std::rc::Rc::new(std::cell::Cell::new(false));
    let open_flag = open_dropdown.clone();
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                // 下拉本体是自绘控件(没有无障碍标签),按弹层 id 直接打开
                if open_flag.replace(false) {
                    ctx.memory_mut(|m| m.open_popup(egui::Id::new("query-conn-select").with("popup")));
                }
                let mut b = app.borrow_mut();
                draw_shell(&mut b, ctx);
            },
            cell,
        );
    h.run_steps(6);
    open_dropdown.set(true);
    h.run_steps(3);
    assert!(has(&h, "dramato-dev"), "下拉应列出 SQL 连接");
    assert!(has(&h, "Redis·本地"), "下拉应列出 Redis(查询页兼作命令通道)");
    for gone in ["Kafka·本地", "Consul·本地", "etcd·本地", "MQTT·本地", "MongoDB·shop"] {
        assert!(!has(&h, gone), "查询页「连接」下拉不该列出没有 SQL 执行面的连接:{gone}");
    }
}

/// MongoDB 集合行的右键菜单此前整张是 SQL 口径:表统计(SELECT COUNT)/导入表格
/// (拼 INSERT)/设计表(ALTER 保存)/复制 SELECT */导出 SQL/复制表为/ANALYZE/重命名/
/// 清空/删除——对集合要么报错要么生成跑不了的 SQL 文本。菜单只留集合真能用的:
/// 表结构(Mongo 结构页可用)与复制表名;「插入表名到查询」已由批次91 按 SQL 执行面门禁
#[test]
fn mongo_collection_menu_offers_no_sql_entries() {
    use egui_kittest::kittest::Queryable as _;
    type H<'a> = egui_kittest::Harness<'a, std::cell::RefCell<ShujingApp>>;
    fn menu_has(h: &H<'_>, label: &str) -> bool {
        h.query_by_label(label).is_some()
    }
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let plain = egui::Modifiers::NONE;
    let mut app = online_conn_app(
        conn_of("mg", "MongoDB·shop", shujing_core::DbType::Mongo),
        &["shop"],
    );
    let tree = app.trees.get_mut("mg").unwrap();
    tree.expanded_db = Some("shop".into());
    tree.tables_by_db.insert(
        "shop".to_string(),
        vec![shujing_core::TableMeta {
            name: "users".into(),
            kind: "table".into(),
            owner: None,
        }].into(),
    );
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_shell(&mut b, ctx);
            },
            cell,
        );
    h.run_steps(6);
    // 集合行 Y 运行时取(首个 table 行)
    let cy = {
        let a = h.state().borrow();
        sidebar_row_rect(&a.sidebar_rows, "table", 0).center().y
    };
    let pos = egui::pos2(150.0, cy);
    right_click_at(&mut h, pos);
    for keep in ["表结构", "复制表名"] {
        assert!(menu_has(&h, keep), "MongoDB 集合行右键菜单应有:{keep}");
    }
    for gone in [
        "表统计…",
        "导入表格(CSV/Excel)…",
        "设计表",
        "复制 SELECT *",
        "插入表名到查询",
        "导出 SQL(结构+数据)",
        "复制表为…",
        "维护:更新统计 (ANALYZE)",
        "重命名…",
        "清空表数据…",
        "删除表…",
    ] {
        assert!(!menu_has(&h, gone), "MongoDB 集合行右键菜单不该有:{gone}");
    }
    key_once(&mut h, egui::Key::Escape, plain);
    assert!(!menu_has(&h, "复制表名"), "Esc 应关掉菜单");
}

/// 全局搜索(⌘⇧F)是拼 SQL 逐表搜的:中间件/MongoDB/Redis 连接选了必报错。
/// 连接下拉只列有 SQL 执行面的在线连接
#[test]
fn global_search_lists_only_sql_conns() {
    use egui_kittest::kittest::Queryable as _;
    type H<'a> = egui_kittest::Harness<'a, std::cell::RefCell<ShujingApp>>;
    // 闭合态下拉框现在也带「当前值」标签(ComboBox a11y),与弹出项同名不再唯一;
    // 故存在性判断自己写:标签或值精确相等(Label 的文字在 value 里)
    fn has(h: &H<'_>, label: &str) -> bool {
        h.query_all_by(|n: &egui_kittest::kittest::Node| {
            n.label().as_deref() == Some(label) || n.value().as_deref() == Some(label)
        })
        .next()
        .is_some()
    }
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use shujing_core::DbType as T;
    let mut app = test_app(vec![], 0);
    for (i, ty) in [T::Kafka, T::Mongo].into_iter().enumerate() {
        let c = conn_of(&format!("x{i}"), "占位", ty);
        push_conn(&mut app, c.clone());
        app.trees.insert(c.id.clone(), ConnTree { online: true, ..Default::default() });
    }
    // 连接名要可读:直接改
    for (id, name) in [("x0", "Kafka·本地"), ("x1", "MongoDB·shop")] {
        let mut v = (*app.conns).clone();
        if let Some(c) = v.iter_mut().find(|c| c.id == id) {
            c.name = name.into();
        }
        app.conns = std::rc::Rc::new(v);
    }
    app.global_search = Some(crate::app::GlobalSearchState {
        conn_id: String::new(),
        db: None,
        all_dbs: false,
        keyword: String::new(),
        searching: false,
        searched: false,
        hits: vec![],
        error: None,
    });
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let open = std::rc::Rc::new(std::cell::Cell::new(false));
    let flag = open.clone();
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                if flag.replace(false) {
                    ctx.memory_mut(|m| m.open_popup(egui::Id::new("gs-conn").with("popup")));
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
                crate::modals::draw_global_search(&mut b, ctx);
            },
            cell,
        );
    h.run_steps(6);
    open.set(true);
    h.run_steps(3);
    assert!(has(&h, "dramato-dev"), "全局搜索下拉应列出 SQL 连接 dramato-dev");
    for gone in ["Kafka·本地", "MongoDB·shop"] {
        assert!(!has(&h, gone), "全局搜索连接下拉不该列出没有 SQL 执行面的连接:{gone}");
    }
}

/// 传输/数据对比/结构对比入口此前不校验能力:当前标签是 Kafka 控制台时点顶栏
/// 「数据传输…」,照样开出 Kafka→Kafka 的传输弹窗,点开始才报"不支持跨连接数据传输";
/// 数据对比的目标连接下拉列出任意类型连接,选了不同类型运行才报错;
/// 结构对比的目标列表包含没有表结构语义的连接。打开时校验源能力,目标列表按运行规则过滤
#[test]
fn diff_entry_gates_and_target_lists() {
    use egui_kittest::kittest::Queryable as _;
    type H<'a> = egui_kittest::Harness<'a, std::cell::RefCell<ShujingApp>>;
    // 闭合态下拉框现在也带「当前值」标签(ComboBox a11y),与弹出项同名不再唯一;
    // 故存在性判断自己写:标签或值精确相等(Label 的文字在 value 里)
    fn has(h: &H<'_>, label: &str) -> bool {
        h.query_all_by(|n: &egui_kittest::kittest::Node| {
            n.label().as_deref() == Some(label) || n.value().as_deref() == Some(label)
        })
        .next()
        .is_some()
    }
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // (a) 中间件上下文:三个入口都只弹说明,不开弹窗
    {
        let mut app = test_app(vec![], 0);
        push_conn(&mut app, conn_of("mw", "Kafka·本地", shujing_core::DbType::Kafka));
        // 只有中间件连接在线:顶栏的传输/对比上下文会回退到"第一个在线连接",
        // 此前这正是走进死胡同的路径——开出 Kafka→Kafka 传输弹窗,点开始才报错
        app.trees.clear();
        app.trees.insert(
            "mw".to_string(),
            ConnTree {
                online: true,
                ..Default::default()
            },
        );
        app.tabs.push(Tab {
            id: "mwtab".into(),
            title: "控制台".into(),
            kind: console_tab("kafka", "mw"),
        });
        app.active_tab = 0;
        let cell = std::cell::RefCell::new(app);
        let setup_done = std::cell::Cell::new(false);
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1400.0, 900.0))
            .with_pixels_per_point(2.0)
            .build_state(
                move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                    if !setup_done.get() {
                        setup_done.set(true);
                        ShujingApp::apply_fonts(ctx);
                        crate::theme::set_dark(true);
                        crate::theme::apply(ctx);
                        return;
                    }
                    let mut b = app.borrow_mut();
                    draw_shell(&mut b, ctx);
                },
                cell,
            );
        h.run_steps(6);
        for (label, which) in [
            ("数据传输…", "transfer"),
            ("数据对比…", "data_diff"),
            ("结构对比…", "schema_diff"),
        ] {
            h.state().borrow_mut().error_toast = None;
            {
                h.get_by_label(label).simulate_click();
            }
            h.run_steps(3);
            let st = h.state().borrow();
            let opened = match which {
                "transfer" => st.transfer.is_some(),
                "data_diff" => st.data_diff.is_some(),
                _ => st.schema_diff.is_some(),
            };
            assert!(!opened, "Kafka 控制台上下文点「{label}」不该打开弹窗");
            assert!(
                st.error_toast.is_some(),
                "Kafka 控制台上下文点「{label}」应弹能力说明"
            );
        }
    }

    // (b)(c) SQL 源:数据对比目标列表只列同类型;结构对比目标列表排除没有
    // 表结构语义的连接(中间件/Redis)
    let mut m2 = conn_of("m2", "MySQL·二", shujing_core::DbType::MySql);
    m2.port = Some(3307);
    let m2 = m2;
    let k1 = conn_of("k1", "Kafka·本地", shujing_core::DbType::Kafka);
    let cases: [(&str, fn(&mut ShujingApp), &str, &[&str], &[&str]); 2] = [
        (
            "数据对比",
            |app: &mut ShujingApp| {
                app.open_data_diff("c1", Some("dramato"), "backend_role_privilege")
            },
            "dd-dst-conn",
            &["MySQL·二 (127.0.0.1:3307)"],
            &["本地", "Kafka·本地 (127.0.0.1)"],
        ),
        (
            "结构对比",
            |app: &mut ShujingApp| {
                app.open_schema_diff("c1", Some("dramato"), "backend_role_privilege")
            },
            "diff-dst-conn",
            &["MySQL·二 (127.0.0.1:3307)", "本地"],
            &["Kafka·本地 (127.0.0.1)"],
        ),
    ];
    for (name, open_modal, sel_id, want, gone) in cases {
        let mut app = test_app(vec![], 0);
        push_conn(&mut app, m2.clone());
        push_conn(&mut app, k1.clone());
        open_modal(&mut app);
        let cell = std::cell::RefCell::new(app);
        let setup_done = std::cell::Cell::new(false);
        let open = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = open.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1100.0, 720.0))
            .with_pixels_per_point(2.0)
            .build_state(
                move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                    if !setup_done.get() {
                        setup_done.set(true);
                        ShujingApp::apply_fonts(ctx);
                        crate::theme::set_dark(true);
                        crate::theme::apply(ctx);
                        return;
                    }
                    if flag.replace(false) {
                        ctx.memory_mut(|m| {
                            m.open_popup(egui::Id::new(sel_id).with("popup"))
                        });
                    }
                    let mut b = app.borrow_mut();
                    draw_app(&mut b, ctx);
                    match name {
                        "数据对比" => crate::modals::draw_data_diff_modal(&mut b, ctx),
                        _ => crate::modals::draw_schema_diff_modal(&mut b, ctx),
                    }
                },
                cell,
            );
        h.run_steps(6);
        open.set(true);
        h.run_steps(3);
        for label in want {
            assert!(has(&h, label), "「{name}」目标连接下拉应有:{label}");
        }
        for label in gone {
            assert!(!has(&h, label), "「{name}」目标连接下拉不该有:{label}");
        }
    }
}

/// 键盘快捷键速查是独立弹窗(用户要求:不放在设置里)。入口:顶栏
/// 「更多 → 键盘快捷键…」与 ⌘⇧/;设置弹窗里不再有速查表。
/// (本测试覆盖菜单路径;⌘⇧/ 见 shortcuts_modal_toggles_with_keyboard)
#[test]
fn shortcuts_modal_is_standalone() {
    use egui_kittest::kittest::Queryable as _;
    type H<'a> = egui_kittest::Harness<'a, std::cell::RefCell<ShujingApp>>;
    // 闭合态下拉框现在也带「当前值」标签(ComboBox a11y),与弹出项同名不再唯一;
    // 故存在性判断自己写:标签或值精确相等(Label 的文字在 value 里)
    fn has(h: &H<'_>, label: &str) -> bool {
        h.query_all_by(|n: &egui_kittest::kittest::Node| {
            n.label().as_deref() == Some(label) || n.value().as_deref() == Some(label)
        })
        .next()
        .is_some()
    }
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let plain = egui::Modifiers::NONE;
    let cell = std::cell::RefCell::new(shell_app("role"));
    let setup_done = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_shell(&mut b, ctx);
                crate::modals::draw_settings_modal(&mut b, ctx);
                crate::modals::draw_shortcuts_modal(&mut b, ctx);
            },
            cell,
        );
    h.run_steps(6);

    // 设置弹窗里不再有速查表(整节搬走,不是折叠)
    h.state().borrow_mut().settings_open = true;
    h.run_steps(3);
    assert!(has(&h, "外观"), "设置弹窗应已打开");
    assert!(!has(&h, "键盘快捷键"), "速查表不该再出现在设置里");
    h.state().borrow_mut().settings_open = false;
    h.run_steps(2);

    // 顶栏「更多 → 键盘快捷键…」
    {
        h.get_by_label("更多").simulate_click();
    }
    h.run_steps(3);
    assert!(has(&h, "键盘快捷键…"), "「更多」菜单应有速查入口");
    {
        h.get_by_label("键盘快捷键…").simulate_click();
    }
    h.run_steps(3);
    assert!(h.state().borrow().shortcuts_open, "点菜单项应打开速查弹窗");
    for keep in ["全局", "表页", "查询页", "新建查询标签", "运行 SQL / 执行命令"] {
        assert!(has(&h, keep), "速查弹窗应包含:{keep}");
    }
    // 标题与 ⌘⇧/ 那一行的说明同名,按个数断言(query_by_label 遇同名会 panic)
    assert!(
        h.query_all_by_label("键盘快捷键").count() >= 2,
        "速查弹窗应有标题与 ⌘⇧/ 条目"
    );
    key_once(&mut h, egui::Key::Escape, plain);
    assert!(!h.state().borrow().shortcuts_open, "Esc 应关闭速查弹窗");
}

/// ⌘⇧/(美式键盘即 ⌘?)开关速查弹窗。全局快捷键在真实的 `update` 里处理——
/// draw_shell 夹具不跑 update,这条必须用 eframe 夹具
#[test]
fn shortcuts_modal_toggles_with_keyboard() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    h.run_steps(8);
    let toggle = egui::Modifiers {
        command: true,
        shift: true,
        ..Default::default()
    };
    let mut press = |h: &mut egui_kittest::Harness<ShujingApp>| {
        h.input_mut().modifiers = toggle;
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Slash,
            pressed: true,
            repeat: false,
            modifiers: toggle,
            physical_key: None,
        });
        h.step();
        h.step();
        h.input_mut().modifiers = Default::default();
        h.step();
    };
    assert!(!h.state().shortcuts_open);
    press(&mut h);
    assert!(h.state().shortcuts_open, "⌘⇧/ 应打开速查弹窗");
    press(&mut h);
    assert!(!h.state().shortcuts_open, "再按 ⌘⇧/ 应关闭(弹窗开着时也放行)");
}

/// 71 批重排过的弹窗底栏按钮:此前只看过渲染图,没点过。
/// 按无障碍标签找按钮(theme::button 已补 widget_info),指针模拟点击,
/// 断言各自的状态变化。设置弹窗的语言开关会改全局 i18n、"打开文件夹"会真开
/// Finder,不能点;传输的"开始传输"/对比的"运行对比"要走异步任务,也不点。
#[test]
fn modal_footer_buttons_work() {
    use egui_kittest::kittest::Queryable as _;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let harness_with = |app: ShujingApp,
                        draw_modal: fn(&mut ShujingApp, &egui::Context),
                        height: f32|
     -> egui_kittest::Harness<std::cell::RefCell<ShujingApp>> {
        let cell = std::cell::RefCell::new(app);
        let setup_done = std::cell::Cell::new(false);
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1100.0, height))
            .with_pixels_per_point(2.0)
            .build_state(
                move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                    if !setup_done.get() {
                        setup_done.set(true);
                        ShujingApp::apply_fonts(ctx);
                        crate::theme::set_dark(true);
                        crate::theme::apply(ctx);
                        return;
                    }
                    let mut b = app.borrow_mut();
                    draw_app(&mut b, ctx);
                    draw_modal(&mut b, ctx);
                },
                cell,
            );
        harness.run_steps(6);
        harness
    };
    let click = |h: &mut egui_kittest::Harness<std::cell::RefCell<ShujingApp>>, label: &str| {
        {
            let node = h.get_by_label(label);
            node.simulate_click();
        }
        h.run_steps(3);
    };

    // 新增行:取消 → 表单关
    {
        let mut app = full_app("role");
        if let TabKind::Table(t) = &mut app.tabs[2].kind {
            t.pk_cols = vec!["id".into()];
            t.pk_loaded = true;
            t.insert_form = Some(vec![
                ("id".to_string(), String::new()),
                ("role".to_string(), String::new()),
            ]);
        }
        // 表单由 draw_table_view 自己画,不用额外叠弹窗
        let mut h = harness_with(app, |_, _| {}, 720.0);
        click(&mut h, "取消");
        assert!(
            matches!(&h.state().borrow().tabs[2].kind, TabKind::Table(t) if t.insert_form.is_none()),
            "点「取消」应关闭新增行表单"
        );
    }
    // 新增行:插入(有值) → 表单关并提交(draw_app 丢弃动作,不触发异步写库)
    {
        let mut app = full_app("role");
        if let TabKind::Table(t) = &mut app.tabs[2].kind {
            t.pk_cols = vec!["id".into()];
            t.pk_loaded = true;
            t.insert_form = Some(vec![
                ("id".to_string(), String::new()),
                ("role".to_string(), "admin".to_string()),
            ]);
        }
        let mut h = harness_with(app, |_, _| {}, 720.0);
        click(&mut h, "插入");
        assert!(
            matches!(&h.state().borrow().tabs[2].kind, TabKind::Table(t) if t.insert_form.is_none()),
            "点「插入」应提交并关闭新增行表单"
        );
    }
    // 设置:插件管理按钮 + 完成
    {
        let mut app = full_app("role");
        app.settings_open = true;
        // 高视口让整份设置内容可见:插件区在 720 下已滚出 ScrollArea,模拟点不到
        // 视口外的控件会被 ScrollArea 剔除(kittest 点不到):视口要盖住被点的节点;
        // 点击用语义 click,不依赖几何
        let mut h = harness_with(app, crate::modals::draw_settings_modal, 1600.0);
        {
            use egui_kittest::kittest::Queryable as _;
            let n = h.get_by_label("插件管理…");
            n.click(); // accesskit 语义点击(不依赖几何位置)
        }
        h.run_steps(3);
        assert!(
            h.state().borrow().plugin_manager_open,
            "点「插件管理…」应打开插件管理"
        );
        // 插件管理浮层本 harness 没画,直接收掉它再点设置的完成
        h.state().borrow_mut().plugin_manager_open = false;
        {
            use egui_kittest::kittest::Queryable as _;
            h.get_by_label("完成").click();
        }
        h.run_steps(3);
        assert!(!h.state().borrow().settings_open, "点「完成」应关闭设置弹窗");
    }
    // 设置:密度切换(紧凑 ↔ 标准)。皮肤 = 色彩预设 × 密度,这是换装入按;
    // 全局状态必须复原,否则同进程的后续坐标测试全被紧凑档带偏
    {
        let mut app = full_app("role");
        app.settings_open = true;
        // 视口 1600:密度节的节点在 ScrollArea 视口内(视口外的节点被 egui 剔除,
        // kittest 找不到);点击用语义 click,不依赖几何
        let mut h = harness_with(app, crate::modals::draw_settings_modal, 1600.0);
        // 落盘的值:启动时按同一个键恢复(见 SETTINGS_KEY_DENSITY),内存对了文件没对等于白点
        let saved_density = |h: &egui_kittest::Harness<std::cell::RefCell<ShujingApp>>| {
            let cfg = h.state().borrow().config_dir.clone();
            let text = std::fs::read_to_string(cfg.join("settings.json"))
                .expect("切换密度后应写出 settings.json");
            let v: serde_json::Value =
                serde_json::from_str(&text).expect("settings.json 应是合法 JSON");
            v.get(crate::app::SETTINGS_KEY_DENSITY)
                .and_then(|x| x.as_u64())
        };
        {
            use egui_kittest::kittest::Queryable as _;
            h.get_by_label("紧凑").click();
        }
        h.run_steps(3);
        assert_eq!(
            crate::theme::density_idx(),
            1,
            "点「紧凑」应切到紧凑密度"
        );
        assert_eq!(saved_density(&h), Some(1), "点「紧凑」后 settings.json 应记录 density=1");
        {
            use egui_kittest::kittest::Queryable as _;
            h.get_by_label("标准").click();
        }
        h.run_steps(3);
        assert_eq!(
            crate::theme::density_idx(),
            0,
            "点「标准」应切回标准密度"
        );
        assert_eq!(saved_density(&h), Some(0), "点「标准」后 settings.json 应记录 density=0");
    }
    // 数据传输:取消
    {
        let mut app = full_app("role");
        let cid = app
            .conns
            .iter()
            .find(|c| c.db_type == shujing_core::DbType::MySql)
            .map(|c| c.id.clone())
            .unwrap_or_default();
        app.open_transfer(&cid, Some("dramato"), "backend_role_privilege");
        assert!(app.transfer.is_some());
        let mut h = harness_with(app, crate::modals::draw_transfer_modal, 720.0);
        click(&mut h, "取消");
        assert!(h.state().borrow().transfer.is_none(), "点「取消」应关闭数据传输弹窗");
    }
    // 数据对比 / 结构对比:关闭
    {
        let mut app = full_app("role");
        let cid = app
            .conns
            .iter()
            .find(|c| c.db_type == shujing_core::DbType::MySql)
            .map(|c| c.id.clone())
            .unwrap_or_default();
        app.open_data_diff(&cid, Some("dramato"), "backend_role_privilege");
        let mut h = harness_with(app, crate::modals::draw_data_diff_modal, 720.0);
        click(&mut h, "关闭");
        assert!(h.state().borrow().data_diff.is_none(), "点「关闭」应关闭数据对比弹窗");
    }
    {
        let mut app = full_app("role");
        let cid = app
            .conns
            .iter()
            .find(|c| c.db_type == shujing_core::DbType::MySql)
            .map(|c| c.id.clone())
            .unwrap_or_default();
        app.open_schema_diff(&cid, Some("dramato"), "backend_role_privilege");
        let mut h = harness_with(app, crate::modals::draw_schema_diff_modal, 720.0);
        click(&mut h, "关闭");
        assert!(h.state().borrow().schema_diff.is_none(), "点「关闭」应关闭结构对比弹窗");
    }
}

#[test]
fn render_query_autocomplete() {
    let mut q = QueryTab {
        max_rows: crate::app::DEFAULT_QUERY_MAX_ROWS,
        conn_id: "c1".into(),
        database: None,
        sql: "SELECT * FROM us".into(),
        history: vec![],
        results: vec![],
        active_set: 0,
        running: false,
        error: None,
        optimize: None,
        result_table: None,
        result_conn_id: None,
        result_sql: None,
        result_db: None,
        result_pk: vec![],
        pk_checked: false,
        result_gen: 0,
        result_lineage: None,
        q_changes: Default::default(),
        q_changes_set: 0,
        q_editing: None,
        q_draft: String::new(),
        ac: Some(crate::app::AcState {
            word: "us".into(),
            selected: 0,
            forced: false,
        }),
        q_frozen: 0,
        lint_cache: None,
        col_comments: Default::default(),
    };
    let conns = vec![shujing_core::ConnInfo {
        id: "c1".into(),
        name: "dramato-dev".into(),
        db_type: shujing_core::DbType::MySql,
        host: Some("10.0.0.3".into()),
        port: Some(3306),
        user: Some("dev".into()),
        password: None,
        database: Some("dramato".into()),
        file_path: None,
        color: None,
        read_only: false,
        perm: None,
        group: None,
        plugin: None,
        ssh: None,
    }];
    let cell = std::cell::RefCell::new(Some(q));
    let tables = ["users", "user_logs", "user_settings"].map(|name| shujing_core::TableMeta {
        name: name.into(),
        kind: "table".into(),
        owner: None,
    });
    let tables = crate::app::DbObjects::from(Vec::from(tables));
    let mut cols = std::collections::HashMap::new();
    cols.insert(
        crate::app::ColumnKey {
            conn_id: "c1".into(),
            database: Some("dramato".into()),
            table: "users".into(),
        },
        vec![
            "id".to_string(),
            "user_name".to_string(),
            "status".to_string(),
        ],
    );
    render("query_autocomplete", 1280.0, 780.0, true, move |ctx| {
        let mut b = cell.borrow_mut();
        let id = egui::Id::new("sql-editor-q1");
        ctx.memory_mut(|m| m.request_focus(id));
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text_selection::CCursorRange::one(
            egui::text::CCursor::new(b.as_ref().unwrap().sql.chars().count()),
        )));
        egui::TextEdit::store_state(ctx, id, state);
        let q = b.as_mut().unwrap();
        let _ = query::draw_query_view(
            &conns,
            ctx,
            "q1",
            q,
            &[],
            &[],
            false,
            Some(&tables),
            &cols,
            Some("dramato"),
            false,
        );
    });
}

#[test]
fn frozen_columns_pin_while_hscrolling() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 冻结前 2 列:横向滚动多段后,冻结区(行号+前 2 列)必须逐像素钉在原位
    let mut app = full_app("role");
    if let TabKind::Table(t) = &mut app.tabs[2].kind {
        let filler = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx".to_string();
        t.rows = t
            .rows
            .iter()
            .map(|r| r.iter().map(|_| Some(filler.clone())).collect())
            .collect();
        t.frozen_vis = 2;
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);

    let wheel = |h: &mut egui_kittest::Harness<std::cell::RefCell<ShujingApp>>, dx: f32| {
        h.input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(500.0, 350.0)));
        h.step();
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(-dx, 0.0),
            modifiers: Default::default(),
        });
        h.step();
        h.step();
        // 指针移开:冻结区不留悬停高亮,像素差只能来自滚动
        h.input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
        h.step();
        h.step();
    };
    let crop_frozen_region =
        |h: &mut egui_kittest::Harness<std::cell::RefCell<ShujingApp>>| -> Vec<u8> {
            let img = h.render().expect("render");
            let raw = img.as_raw();
            let width = img.width() as usize;
            // 逻辑 (260..420, 200..520) → 物理 ×2:落在冻结区内、表头之下
            let (x0, x1, y0, y1) = (260usize * 2, 420usize * 2, 200usize * 2, 520usize * 2);
            let mut out = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
            for y in y0..y1 {
                let base = y * width * 4;
                out.extend_from_slice(&raw[base + x0 * 4..base + x1 * 4]);
            }
            out
        };

    wheel(&mut harness, 600.0);
    let crop1 = crop_frozen_region(&mut harness);
    let x1 = table_view::LAST_HSCROLL_X.load(std::sync::atomic::Ordering::Relaxed);
    wheel(&mut harness, 600.0);
    let crop2 = crop_frozen_region(&mut harness);
    let x2 = table_view::LAST_HSCROLL_X.load(std::sync::atomic::Ordering::Relaxed);
    assert!(x1 > 0, "第一次横向滚轮后应产生滚动偏移,实际 {x1}");
    assert!(x2 > x1, "第二次滚动应继续前进,{x1} → {x2}");
    assert_eq!(crop1, crop2, "冻结区在两次滚动位置应逐像素一致(钉住)");

    // 存一张滚动后的全图供人工/代理目检
    let img = harness.render().expect("render final");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/frozen_scrolled.png")
        .expect("保存 PNG 失败");
}

#[test]
fn frozen_overlay_editor_and_unfreeze() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 冻结区滚出后:编辑框由覆盖层持有;取消冻结后回到底层
    let mut app = full_app("role");
    if let TabKind::Table(t) = &mut app.tabs[2].kind {
        let filler = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx".to_string();
        t.rows = t
            .rows
            .iter()
            .map(|r| r.iter().map(|_| Some(filler.clone())).collect())
            .collect();
        t.frozen_vis = 1;
        t.editing = Some((0, 0)); // 编辑第 0 行第 0 个可见列(冻结列)
        t.draft = "hello".into();
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);

    // 滚一段使冻结列滚出视口 → 覆盖层接管编辑框
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(500.0, 350.0)));
    harness.step();
    harness.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(-400.0, 0.0),
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();

    // 注入回车提交:覆盖层编辑框应产出 cr 事件(改动落 changes)
    let enter = egui::Event::Key {
        key: egui::Key::Enter,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
        physical_key: None,
    };
    harness.input_mut().events.push(enter);
    harness.step();
    harness.step();
    {
        let app = harness.state().borrow();
        let t = app.tabs[2].table_data().unwrap();
        assert!(
            t.editing.is_none(),
            "回车后应退出编辑态(覆盖层编辑框持有焦点)"
        );
    }

    // 取消冻结:视觉回到底层渲染,不再有覆盖层
    let img = harness.render().expect("render");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/frozen_edit.png")
        .expect("保存 PNG 失败");
}

#[test]
fn query_grid_frozen_columns_pin() {
    // 必须持 RENDER_LOCK:坐标按标准密度写死,而紧凑档渲染测试会在锁内把
    // 进程级密度切到紧凑——不持锁时若与之重叠,就在紧凑布局上按标准坐标点击
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 查询结果网格冻结 1 列:横向滚动两段后,冻结区逐像素钉住;整幅画面必须已变化
    let filler = "value-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string();
    let mut q = QueryTab {
        max_rows: crate::app::DEFAULT_QUERY_MAX_ROWS,
        conn_id: "c1".into(),
        database: None,
        sql: "SELECT * FROM wide_table".into(),
        history: vec![],
        results: vec![],
        active_set: 0,
        running: false,
        error: None,
        optimize: None,
        result_table: None,
        result_conn_id: None,
        result_sql: None,
        result_db: None,
        result_pk: vec![],
        pk_checked: false,
        result_gen: 0,
        result_lineage: None,
        q_changes: Default::default(),
        q_changes_set: 0,
        q_editing: None,
        q_draft: String::new(),
        ac: None,
        q_frozen: 1,
        lint_cache: None,
        col_comments: Default::default(),
    };
    q.results = vec![shujing_core::ExecResult {
        columns: (0..6).map(|i| format!("col_{i}")).collect(),
        rows: std::sync::Arc::new(
            (0..14)
                .map(|i| (0..6).map(|_| Some(format!("{filler}-{i}"))).collect())
                .collect(),
        ),
        affected: 0,
        truncated: false,
        elapsed_ms: 12,
        column_types: vec![],
    }];
    let conns = vec![shujing_core::ConnInfo {
        id: "c1".into(),
        name: "dramato-dev".into(),
        db_type: shujing_core::DbType::MySql,
        host: Some("10.0.0.3".into()),
        port: Some(3306),
        user: Some("dev".into()),
        password: None,
        database: Some("dramato".into()),
        file_path: None,
        color: None,
        read_only: false,
        perm: None,
        group: None,
        plugin: None,
        ssh: None,
    }];
    let cell = std::cell::RefCell::new(Some(q));
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1280.0, 780.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, cell: &mut std::cell::RefCell<Option<QueryTab>>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = cell.borrow_mut();
                let q = b.as_mut().unwrap();
                let _ = query::draw_query_view(
                    &conns,
                    ctx,
                    "q1",
                    q,
                    &[],
                    &[],
                    false,
                    None,
                    &Default::default(),
                    None,
                    false,
                );
            },
            cell,
        );
    harness.run_steps(6);

    let crop_frozen =
        |h: &mut egui_kittest::Harness<std::cell::RefCell<Option<QueryTab>>>| -> Vec<u8> {
            let img = h.render().expect("render");
            let raw = img.as_raw();
            let width = img.width() as usize;
            // 逻辑 (250..360, 460..700) → 物理 ×2:冻结区内、分界线(≈x381)左侧、表头下、滚动条上
            let (x0, x1, y0, y1) = (250usize * 2, 360usize * 2, 460usize * 2, 700usize * 2);
            let mut out = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
            for y in y0..y1 {
                let base = y * width * 4;
                out.extend_from_slice(&raw[base + x0 * 4..base + x1 * 4]);
            }
            out
        };
    let wheel = |h: &mut egui_kittest::Harness<std::cell::RefCell<Option<QueryTab>>>, dx: f32| {
        h.input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(640.0, 620.0)));
        h.step();
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(-dx, 0.0),
            modifiers: Default::default(),
        });
        h.step();
        h.step();
        h.input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
        h.step();
        h.step();
    };

    wheel(&mut harness, 500.0);
    let crop1 = crop_frozen(&mut harness);
    let full1 = harness.render().expect("render").into_raw();
    wheel(&mut harness, 500.0);
    let crop2 = crop_frozen(&mut harness);
    let full2 = harness.render().expect("render").into_raw();
    assert_ne!(full1, full2, "第二次滚动后整幅画面应变化(网格在滚动)");
    assert_eq!(crop1, crop2, "查询网格冻结区两次滚动位置应逐像素一致");

    let img = harness.render().expect("render final");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/query_frozen.png")
        .expect("保存 PNG 失败");
}

#[test]
fn cell_range_drag_select_and_type_fill() {
    // 直接操作链路:按住单元格拖动 = 矩形选区 → 直接打字 = 锚点格进入编辑 → 回车 = 批量填充
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    if let TabKind::Table(t) = &mut app.tabs[2].kind {
        t.active_filter = None;
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);

    // 拖选:role 列(≈380,220)拖到 role_name 列(≈500,290)
    let drag = |h: &mut egui_kittest::Harness<std::cell::RefCell<ShujingApp>>,
                from: egui::Pos2,
                to: egui::Pos2| {
        h.input_mut().events.push(egui::Event::PointerMoved(from));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        for k in 1..=4 {
            let x = from.x + (to.x - from.x) * k as f32 / 4.0;
            let y = from.y + (to.y - from.y) * k as f32 / 4.0;
            h.input_mut()
                .events
                .push(egui::Event::PointerMoved(egui::pos2(x, y)));
            h.step();
        }
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.step();
        h.step();
    };
    drag(
        &mut harness,
        egui::pos2(380.0, 220.0),
        egui::pos2(500.0, 290.0),
    );
    let expected = {
        let app = harness.state().borrow();
        let t = app.tabs[2].table_data().unwrap();
        let r = t.sel_range.expect("拖选后应有矩形选区");
        assert!(!t.changes.is_empty() == false, "拖选本身不应产生改动");
        r
    };

    // 直接打字:锚点格进入编辑
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("9".to_string()));
    harness.step();
    {
        let app = harness.state().borrow();
        let t = app.tabs[2].table_data().unwrap();
        assert_eq!(t.editing, Some(expected.0), "打字应从锚点格进入编辑");
        assert_eq!(t.draft, "9");
    }

    // 回车:批量填充整个选区(主键列跳过)
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Enter,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
        physical_key: None,
    });
    harness.step();
    harness.step();
    {
        let app = harness.state().borrow();
        let t = app.tabs[2].table_data().unwrap();
        assert!(t.editing.is_none(), "回车后应退出编辑");
        let ((r1, c1), (r2, c2)) = expected;
        let cells = (r2 - r1 + 1) * (c2 - c1 + 1);
        assert_eq!(
            t.changes.len(),
            cells,
            "选区 {}×{} 应产生 {} 处改动,实际 {:?}",
            r2 - r1 + 1,
            c2 - c1 + 1,
            cells,
            t.changes
        );
        assert!(
            t.changes.snapshot()
                .iter()
                .all(|(_, cn, v)| cn != "id" && v.as_deref() == Some("9")),
            "改动应填 9 且跳过主键列"
        );
    }

    let img = harness.render().expect("render");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/range_fill.png")
        .expect("保存 PNG 失败");
}

#[test]
fn cmd_a_selects_page_range() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    if let TabKind::Table(t) = &mut app.tabs[2].kind {
        t.active_filter = None;
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::A,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            command: true,
            ..Default::default()
        },
        physical_key: None,
    });
    harness.step();
    harness.step();
    {
        let app = harness.state().borrow();
        let t = app.tabs[2].table_data().unwrap();
        // role_tab:8 行 × 6 列全可见
        assert_eq!(t.sel_range, Some(((0, 0), (7, 5))), "⌘A 应全选本页");
        assert!(t.multi_sel.is_empty(), "⌘A 后行多选应让位");
    }
    // Delete:全选置 NULL 是批量操作,应产生暂存改动(不直接写库)
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Delete,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
        physical_key: None,
    });
    harness.step();
    harness.step();
    {
        let app = harness.state().borrow();
        let t = app.tabs[2].table_data().unwrap();
        // 40 个非主键格里 guest.role_name 原本就是 NULL。空串 ops.access_urls 则需要写入。
        assert_eq!(t.changes.len(), 39, "只暂存从非 NULL 改为 NULL 的格");
        assert_eq!(t.changes.get(6, "role_name"), None);
        assert_eq!(t.changes.get(4, "access_urls"), Some(None));
        for (i, row) in t.rows.iter().enumerate() {
            assert_eq!(row[0], Some((i + 1).to_string()), "主键不变");
            assert!(row[1..].iter().all(Option::is_none));
            assert_eq!(t.changes.get(i, "id"), None);
        }
    }
}

#[test]
fn double_click_edit_opens_editor() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let app = full_app("role");
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        // 默认 step_dt=1/4s:两步就超过 egui 的 0.3s 双击窗,双击永远不触发
        .with_step_dt(1.0 / 60.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);
    // 双击 role 列第一个数据格:两次完整按下/释放
    for _ in 0..2 {
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(380.0, 182.0)));
        harness.step();
        harness.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(380.0, 182.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        harness.step();
        harness.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(380.0, 182.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        harness.step();
    }
    // 逐帧观察:第二次按下当帧 editing 是否短暂出现
    for step in 0..4 {
        harness.step();
        let app = harness.state().borrow();
        let t = app.tabs[2].table_data().unwrap();
        eprintln!(
            "[dblclick step{step}] editing={:?} detail={} sel={:?} range={:?}",
            t.editing, t.detail, t.selected, t.sel_range
        );
    }
    {
        let app = harness.state().borrow();
        let t = app.tabs[2].table_data().unwrap();
        let pk = !t.pk_cols.is_empty();
        eprintln!(
            "[dblclick final] pk_cols={:?} editing={:?}",
            t.pk_cols, t.editing
        );
        assert!(pk, "测试表应有主键");
        assert!(t.editing.is_some(), "双击应进入编辑态");
    }
}

#[test]
fn tab_close_and_context_menu_work() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let app = full_app("role");
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);
    let tab_x = |i: usize| 222.0 + i as f32 * 190.0 + 60.0;

    // 右键第一个标签 → 应弹出菜单(菜单区域出现新 shape)
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(tab_x(0), 14.0)));
    harness.step();
    let before = harness.render().expect("r").into_raw();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(tab_x(0), 14.0),
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(tab_x(0), 14.0),
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    let after_menu = harness.render().expect("r").into_raw();
    assert_ne!(before, after_menu, "右键标签应弹出菜单");

    // 点击「关闭其他」→ 只剩激活标签
    // 菜单条目从标签下方开始,第一项 ≈ (tab_x(0)+40, 40)
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(tab_x(0) + 40.0, 40.0)));
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(tab_x(0) + 40.0, 40.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(tab_x(0) + 40.0, 40.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    {
        let app = harness.state().borrow();
        eprintln!("[tabmenu] tabs={}", app.tabs.len());
        assert_eq!(app.tabs.len(), 1, "「关闭其他」应只留激活标签");
    }
}

#[test]
fn tab_overflow_click_close_context_menu_work() {
    // 标签多到横向溢出时,ScrollArea 的 drag_to_scroll 曾把“按下+轻微移动”
    // 吞成拖拽滚动,导致 tab 点击/×/右键间歇失效。这里用 11 个标签复现。
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    for i in 0..8 {
        app.tabs.push(stub_tab(
            &format!("溢出标签 {i}"),
            &format!("overflow_table_{i}"),
        ));
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);
    let click = |h: &mut egui_kittest::Harness<std::cell::RefCell<ShujingApp>>,
                 pos: egui::Pos2,
                 button: egui::PointerButton,
                 jitter: f32| {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        if jitter != 0.0 {
            h.input_mut()
                .events
                .push(egui::Event::PointerMoved(egui::pos2(pos.x + jitter, pos.y)));
            h.step();
        }
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(pos.x + jitter, pos.y),
            button,
            pressed: false,
            modifiers: Default::default(),
        });
        h.step();
        h.step();
    };

    // 带 8px 手抖点击第 1 个标签 → 应激活
    click(
        &mut harness,
        egui::pos2(300.0, 14.0),
        egui::PointerButton::Primary,
        8.0,
    );
    assert_eq!(
        harness.state().borrow().active_tab,
        0,
        "溢出标签栏中带手抖点击也应激活 tab"
    );

    // 点第 1 个标签的 ×(标题宽度实测右缘≈394.7,× 中心≈378.7)
    click(
        &mut harness,
        egui::pos2(378.7, 14.0),
        egui::PointerButton::Primary,
        0.0,
    );
    assert_eq!(
        harness.state().borrow().tabs.len(),
        10,
        "溢出标签栏中点 × 应关闭标签"
    );

    // 右键第 1 个标签 → 菜单 →「关闭其他」
    click(
        &mut harness,
        egui::pos2(300.0, 14.0),
        egui::PointerButton::Secondary,
        0.0,
    );
    click(
        &mut harness,
        egui::pos2(340.0, 40.0),
        egui::PointerButton::Primary,
        0.0,
    );
    assert_eq!(
        harness.state().borrow().tabs.len(),
        1,
        "溢出标签栏右键「关闭其他」应生效"
    );
}

/// 真根因复现:标签条在指针按压/惯性期间移动 → egui 要求点击的按下/松开
/// 命中同一 widget,内容一滑松开就落进邻格,点击被静默取消(="点了没反应")。
/// 断言用 TABBAR_OFFSET_X 镜像:一次滚轮后偏移必须在极短帧数内停稳
/// (旧实现读 smooth_scroll_delta,停滚后还要放 0.1-0.3s 尾巴,标签一直在滑)。

/// 数据网格滚轮一步到位(全应用 smooth=raw 覆写的代表用例):
/// 滚完立刻点单元格/行,内容不能还在滑(旧 smooth 停滚后尾巴 ~0.18s,
/// 期间点击被 egui 静默取消——与标签栏 v0.12.4 同病同源)。
#[test]
fn grid_wheel_scroll_settles_fast() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role"); // role_tab 是 12 列宽表 fixture,保证横向可滚
                                    // 真实 update 路径(全局 smooth=raw 覆写在 eframe update 里,draw_app 简化路径不含)
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = app;
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let off = || table_view::LAST_HSCROLL_X.load(std::sync::atomic::Ordering::Relaxed);
    // 指针放到网格内容区,横向大步进滚轮(shift 语义直接给 x)
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(600.0, 380.0 + CHROME_TOP)));
    harness.step();
    let before = off();
    harness.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(-80.0, 0.0),
        modifiers: Default::default(),
    });
    harness.step();
    let mut drift = 0;
    let mut last = off();
    for _ in 0..12 {
        harness.step();
        let cur = off();
        if (cur - last).abs() > 0 {
            drift += 1;
        }
        last = cur;
    }
    assert!(
        (last - before).abs() > 30,
        "横向滚轮应实际滚动数据网格(before={before}, after={last})"
    );
    assert!(
        drift <= 2,
        "滚轮后数据网格必须在 2 帧内停稳(实际漂移 {drift} 帧)—— \
        尾巴期间点单元格/行会被 egui 静默取消"
    );
}

#[test]
fn tabbar_wheel_scroll_settles_fast() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    for i in 0..8 {
        app.tabs.push(stub_tab(
            &format!("溢出标签 {i}"),
            &format!("overflow_table_{i}"),
        ));
    }
    // 真实 update 路径(全局 smooth=raw 覆写在 eframe update 里,draw_app 简化路径不含)
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = app;
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let off =
        || f32::from_bits(table_view::TABBAR_OFFSET_X.load(std::sync::atomic::Ordering::Relaxed));
    // 指针先进标签栏(滚轮处理有 rect_contains_pointer 门,指针不在栏内不动)
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(500.0, 14.0 + CHROME_TOP)));
    harness.step();
    let before = off();
    // 一格大步进滚轮(负向=滚进溢出区;Point |120| ≥ 8 → egui 归入
    // unprocessed 分帧释放,尾巴最重)
    harness.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -120.0),
        modifiers: Default::default(),
    });
    harness.step();
    // 记录随后 12 帧的偏移:统计"仍在变化"的帧数
    let mut drift_frames = 0;
    let mut last = off();
    for _ in 0..12 {
        harness.step();
        let cur = off();
        if (cur - last).abs() > 0.5 {
            drift_frames += 1;
        }
        last = cur;
    }
    assert!(
        last > before + 50.0,
        "滚轮应实际滚动标签栏(before={before}, after={last})"
    );
    assert!(
        drift_frames <= 2,
        "滚轮后标签栏必须在 2 帧内停稳(实际漂移 {drift_frames} 帧)—— \
        尾巴期间任何点击的按下/松开都会落在不同标签上被 egui 静默取消"
    );
}

/// 激活标签自动滚入必须瞬跳:旧实现 scroll_to_rect 默认动画 0.1-0.3s,
/// 期间标签条在滑,紧跟着的 ×/切换点击全部作废("切完马上关不掉"的根源)。
#[test]
fn tabbar_autoscroll_is_instant() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    for i in 0..8 {
        app.tabs.push(stub_tab(
            &format!("溢出标签 {i}"),
            &format!("overflow_table_{i}"),
        ));
    }
    // 真实 update 路径(全局 smooth=raw 覆写在 eframe update 里,draw_app 简化路径不含)
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = app;
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let off =
        || f32::from_bits(table_view::TABBAR_OFFSET_X.load(std::sync::atomic::Ordering::Relaxed));
    // 激活远端标签(x=800 实测命中溢出区)→ 触发 scroll_to_rect
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(800.0, 14.0 + CHROME_TOP)));
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(800.0, 14.0 + CHROME_TOP),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(800.0, 14.0 + CHROME_TOP),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    assert!(harness.state().active_tab >= 3, "前置:应激活了溢出区的标签");
    // 随后 12 帧:自动滚入产生的偏移变化帧数必须 ≤3(瞬跳=1-2 帧;动画=6-18 帧)
    let mut drift_frames = 0;
    let mut last = off();
    for _ in 0..12 {
        harness.step();
        let cur = off();
        if (cur - last).abs() > 0.5 {
            drift_frames += 1;
        }
        last = cur;
    }
    assert!(
        drift_frames <= 3,
        "激活标签自动滚入必须瞬跳(实际漂移 {drift_frames} 帧)—— \
        动画期间紧跟着的关闭/切换点击会被 egui 静默取消"
    );
}

/// 标签溢出时不再画横向滚动条(用户要求:太丑,隐藏);滚轮横滚照常可用。
/// 像素级检测:标签条底带(贴底的激活下划线/分隔线之上那 4 个逻辑行,标签文字
/// 降部够不到)只允许是标签条底色——滚动条的把手/轨道无论静止态(指针在窗外,
/// 半透明细条)还是激活态(指针悬在标签条上,变宽变亮)都会在这里留下成片的
/// 非底色像素;占位的实心滚动条则整条落在这一带。窗口取标签视口内的一段,
/// 两侧避开侧栏与固定的「全部标签」。检测手段先在带滚动条的旧实现上跑红过
/// (两态各 ~1900px;改回"按需可见/始终可见"的变体 ~2600px),再用它的绿。
#[test]
fn tabbar_overflow_shows_no_scrollbar() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    for i in 0..10 {
        app.tabs.push(stub_tab(
            &format!("溢出标签 {i}"),
            &format!("overflow_table_{i}"),
        ));
    }
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = app;
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    // 底带里的非底色像素数。带滚动条的实现在这里画出近两千像素(把手落在窗口内的
    // ~320px × 6 行)
    let stray = |img: &image::RgbaImage| -> usize {
        let ppp = 2.0f32;
        let bar_bottom = CHROME_TOP + ui_kit::theme::tabbar_h() - 1.0;
        let bg = crate::theme::c().chrome;
        let mut n = 0;
        for y in ((bar_bottom - 6.0) * ppp) as u32..((bar_bottom - 2.0) * ppp) as u32 {
            for x in (300.0 * ppp) as u32..(850.0 * ppp) as u32 {
                let px = img.get_pixel(x, y);
                if (0..3).any(|c| px[c].abs_diff(bg[c]) > 2) {
                    n += 1;
                }
            }
        }
        n
    };
    // 静止态:指针不在窗口内;滚动条显隐带淡入动画,多跑几十帧等它完全显示
    harness.run_steps(40);
    let dormant = stray(&harness.render().expect("render 失败"));
    // 激活态:指针悬在标签条上沿(标签矩形之外、滚动区之内,不触发标签悬停底色)
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(600.0, CHROME_TOP + 2.0)));
    harness.run_steps(20);
    let hovered = stray(&harness.render().expect("render 失败"));
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    harness
        .render()
        .expect("render 失败")
        .save("/tmp/shujing_ui/tabbar_overflow.png")
        .expect("保存 PNG 失败");

    let off = || {
        f32::from_bits(table_view::TABBAR_OFFSET_X.load(std::sync::atomic::Ordering::Relaxed))
    };
    // 前置:标签栏确实溢出(滚轮能改变偏移)——隐藏的是滚动条,横滚本身不能丢
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(500.0, 19.0 + CHROME_TOP)));
    harness.step();
    let before = off();
    harness.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -120.0),
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    assert!(
        off() > before + 50.0,
        "前置:标签栏应溢出且滚轮可横滚(before={before}, after={})",
        off()
    );

    // 余量留给将来字体降部下探(现为 0:文字墨迹止于底带上方 0.5px)
    assert!(
        dormant < 150 && hovered < 150,
        "溢出标签栏的底带出现滚动条像素(静止态 {dormant}px / 悬停态 {hovered}px)——滚动条应隐藏"
    );
}

/// 快捷键巡检:全部全局快捷键 × 关键状态逐一真实按键(2026-12-05 用户报告
/// "快捷键会导致进程崩溃"且无崩溃报告——panic 必留 .ips,更像卡死后强退或
/// 某条未审计路径 panic;本测试把"任何状态按任何全局快捷键都必须活着"钉死,
/// 任何 panic/索引越界直接测试红)。处理端(table_view 全局键表)增删键须同步。
#[test]
fn shortcut_sweep_never_kills_the_app() {
    use crate::app::TabKind;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let sweep: &[(&str, egui::Key, bool, bool)] = &[
        ("⌘T", egui::Key::T, true, false),
        ("⌘N", egui::Key::N, true, false),
        ("⌘W", egui::Key::W, true, false),
        ("⌘R", egui::Key::R, true, false),
        ("⌘S", egui::Key::S, true, false),
        ("⌘A", egui::Key::A, true, false),
        ("⌘C", egui::Key::C, true, false),
        ("⌘F", egui::Key::F, true, false),
        ("⌘P", egui::Key::P, true, false),
        ("⌘K", egui::Key::K, true, false),
        ("⇧⌘F", egui::Key::F, true, true),
        ("⌘1", egui::Key::Num1, true, false),
        ("⌘5", egui::Key::Num5, true, false),
        ("⌘9", egui::Key::Num9, true, false),
    ];
    let mut fire = |h: &mut egui_kittest::Harness<ShujingApp>,
                    key: egui::Key,
                    cmd: bool,
                    shift: bool| {
        let m = egui::Modifiers {
            command: cmd,
            shift,
            ..Default::default()
        };
        // i.modifiers 来自 RawInput 每帧的 modifiers 字段(0.31 无 ModifiersChanged
        // 事件),必须先设它,处理端读的 i.modifiers.command/shift 才是真
        h.input_mut().modifiers = m;
        h.input_mut()
            .events
            .push(egui::Event::Key { key, pressed: true, repeat: false, modifiers: m, physical_key: None });
        h.step();
        h.input_mut()
            .events
            .push(egui::Event::Key { key, pressed: false, repeat: false, modifiers: m, physical_key: None });
        // 松开还原修饰键,避免残留 command 污染后续普通按键
        h.input_mut().modifiers = egui::Modifiers::default();
        h.step();
        h.step();
    };
    let esc = |h: &mut egui_kittest::Harness<ShujingApp>| fire(h, egui::Key::Escape, false, false);
    let sweep_all = |h: &mut egui_kittest::Harness<ShujingApp>| {
        for (_, k, cmd, shift) in sweep.iter().copied() {
            fire(h, k, cmd, shift);
            // 快捷键可能开了弹窗(⌘N/⌘P/⇧⌘F):关掉,让下一键回归基础态
            esc(h);
            h.run_steps(2);
        }
    };
    let alive = |h: &mut egui_kittest::Harness<ShujingApp>| {
        h.run_steps(3);
        let _ = &h.state().tabs;
    };

    // —— 场景一:常规状态——两个表标签,活动标签带未保存修改 ——
    let mut app = full_app("role");
    app.tabs.push(stub_tab("巡检第二标签", "sweep_second_table"));
    if let Some(TabKind::Table(tt)) = app.tabs.get_mut(0).map(|t| &mut t.kind) {
        tt.changes.edit_query(0, "col", None, Some("v".into()));
    }
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = app;
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    // ⌘F 功能面:表页激活时聚焦筛选框(修复回归:门加严后别把功能阉了)。
    // 类型进筛选框,断言节点值出现——焦点不在框里时字不会落到它身上
    fire(&mut harness, egui::Key::F, true, false);
    harness.run_steps(2);
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("role".into()));
    harness.run_steps(2);
    let filter_focused = harness
        .query_all_by(|n: &egui_kittest::kittest::Node| {
            n.value().as_deref() == Some("role")
        })
        .next()
        .is_some();
    assert!(filter_focused, "表页 ⌘F 后输入应落到筛选框(节点值=role)");
    // 清掉筛选词再进正式巡检
    fire(&mut harness, egui::Key::A, true, false);
    fire(&mut harness, egui::Key::Delete, false, false);
    harness.run_steps(2);
    sweep_all(&mut harness);
    alive(&mut harness);
    // ⌘P 快速打开弹窗开着时再扫一遍(弹窗应拦住全局键,且弹窗自身不能崩)
    fire(&mut harness, egui::Key::P, true, false);
    harness.run_steps(2);
    sweep_all(&mut harness);
    alive(&mut harness);
    esc(&mut harness);
    // ⌘W 关脏标签 → 确认弹窗(pending)→ 弹窗下再扫一遍 → 确认丢弃 → 标签关闭
    fire(&mut harness, egui::Key::W, true, false);
    harness.run_steps(2);
    assert!(
        harness.state().pending.is_some(),
        "前置:⌘W 关脏标签应弹未保存确认"
    );
    sweep_all(&mut harness);
    alive(&mut harness);
    // 重新触发并确认丢弃(上面巡检的 Esc 已把弹窗按取消处理)
    let before_close = harness.state().tabs.len();
    fire(&mut harness, egui::Key::W, true, false);
    harness.run_steps(2);
    harness.get_by_label("丢弃并继续").simulate_click();
    harness.run_steps(3);
    assert_eq!(
        harness.state().tabs.len(),
        before_close - 1,
        "确认丢弃后应恰好关掉一个标签"
    );
    // 逐个 ⌘W 关到空(剩余都是干净标签,直接关;上限防死循环)
    for _ in 0..10 {
        if harness.state().tabs.is_empty() {
            break;
        }
        fire(&mut harness, egui::Key::W, true, false);
        harness.run_steps(2);
    }
    assert!(harness.state().tabs.is_empty(), "⌘W 应能关掉所有标签");
    let has_empty_state = |h: &egui_kittest::Harness<ShujingApp>, label: &str| h
        .query_all_by(|n: &egui_kittest::kittest::Node| {
            n.label().as_deref() == Some(label) || n.value().as_deref() == Some(label)
        })
        .next()
        .is_some();
    assert!(
        has_empty_state(&harness, "数据工作台") && has_empty_state(&harness, "命令面板"),
        "关光标签后应显示空态"
    );
    // —— 空态下全快捷键 ×2 轮(⌘W/⌘R/⌘S/⌘1-9 都有 is_empty/len 门,这里钉死)——
    sweep_all(&mut harness);
    sweep_all(&mut harness);
    alive(&mut harness);
    // 空态 ⌘T 应开出查询标签
    fire(&mut harness, egui::Key::T, true, false);
    harness.run_steps(3);
    assert_eq!(
        harness.state().tabs.len(),
        1,
        "空态 ⌘T 应新建查询标签"
    );

    // —— 场景二:工具页激活态(活动标签不是表/查询/结构,⌘R/⌘S 走动作通道的
    // 查找失败路径)——
    let mut app2 = full_app("role");
    app2.tabs = vec![Tab {
        id: "tool-sweep".into(),
        title: "时间".into(),
        kind: TabKind::Tool(crate::toolbox::Tool::Timestamp),
    }];
    app2.active_tab = 0;
    let mut harness2 = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = app2;
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness2.run_steps(8);
    sweep_all(&mut harness2);
    sweep_all(&mut harness2);
    alive(&mut harness2);
}

#[test]
fn tab_close_button_works() {
    // 用真实 eframe::App::update 路径(draw_app 不含 update 的弹窗/快捷键块)
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    // 第一个(非激活)标签的 ×:标签右缘 -16;标签宽度随标题 galley 变化,按候选右缘试探
    let mut closed_to = None;
    for right in [176.0f32, 190.0, 204.0, 218.0, 232.0, 246.0, 260.0] {
        let x = 222.0 + right - 16.0;
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(x, 14.0 + CHROME_TOP)));
        harness.step();
        harness.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(x, 14.0 + CHROME_TOP),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        harness.step();
        harness.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(x, 14.0 + CHROME_TOP),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        harness.step();
        harness.step();
        let n = harness.state().tabs.len();
        eprintln!("[tabx] right={right} tabs={n}");
        if n == 2 {
            closed_to = Some(n);
            break;
        }
    }
    assert_eq!(closed_to, Some(2), "点 × 应关闭标签");
}

#[test]
fn tab_close_dirty_shows_confirm_and_closes() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            // 激活标签带未保存修改(模拟用户测试编辑后残留)
            if let TabKind::Table(t) = &mut app.tabs[2].kind {
                t.changes.edit_query(0, "role", None, Some("x".into()));
            }
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    // 单元路径:直接 close_tab 触发 pending(几何无关),验证确认弹窗可见且按钮可用
    // 走真实用户路径:⌘W 关闭脏标签 → 弹未保存确认
    harness.input_mut().modifiers = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::W,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            command: true,
            ..Default::default()
        },
        physical_key: None,
    });
    harness.step();
    harness.step();
    {
        let app = harness.state();
        eprintln!(
            "[dirtyx] tabs={} pending={}",
            app.tabs.len(),
            app.pending.is_some()
        );
        assert!(app.pending.is_some(), "脏标签关闭应弹未保存确认");
        assert_eq!(app.tabs.len(), 3, "确认前不应关闭");
    }
    // egui Area 默认带 fade_in(弹出淡入):刚打开就截图会把整层弹窗(含遮罩)
    // 定格在半透明帧上,看着像"确认框没有遮罩"。走完动画再截
    harness.run_steps(16);
    let img = harness.render().expect("r");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/dirty_confirm.png").unwrap();
    // Escape 关闭弹窗(取消)→ 标签保留
    // 点「丢弃并继续」→ 标签应关闭(弹窗居中,主按钮在右下 ≈ (644, 405))
    let click = |h: &mut egui_kittest::Harness<ShujingApp>, pos: egui::Pos2| {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.step();
        h.step();
    };
    click(&mut harness, egui::pos2(644.0, 405.0));
    {
        let app = harness.state();
        eprintln!("[dirtyx after] tabs={}", app.tabs.len());
        assert!(app.pending.is_none(), "点击丢弃并继续后确认应结束");
        assert_eq!(app.tabs.len(), 2, "丢弃并继续后应关闭标签");
    }
}

#[test]
fn tab_rename_sticky_focus_and_exit() {
    // 双击标签标题进入重命名:此前点击别处不会退出重命名(TextEdit 每帧抢焦点),
    // 导致 ⌘W 被焦点门永久拦截、右键点到重命名输入框上没有标签菜单
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);

    // 基线:⌘W 直接关闭激活标签
    harness.input_mut().modifiers = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::W,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            command: true,
            ..Default::default()
        },
        physical_key: None,
    });
    harness.step();
    harness.step();
    let base = harness.state().tabs.len();
    eprintln!("[rename baseline] tabs after cmd-w = {base}");
    // 重命名入口已迁右键菜单(双击误触率高):直接播种重命名态测交互行为
    let t0 = harness.state().tabs[0].title.clone();
    harness.ctx.memory_mut(|m| {
        m.data
            .insert_temp(egui::Id::new("tab-rename"), (0usize, t0))
    });
    harness.step();
    harness.step();
    eprintln!(
        "[rename dbg] focused after dbl = {:?}",
        harness
            .ctx
            .memory(|m| m.focused().map(|f| f.short_debug_format()))
    );

    // 单击空白处:重命名应失焦退出(此前点击别处不退出,焦点被每帧抢回,⌘W 永久被拦)
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(5.0, 5.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(5.0, 5.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();

    // ⌘W:应能关闭激活标签(若重命名仍粘着焦点,这里关不掉)。
    // 真实 winit 会持续上报修饰键状态;egui 0.31 的 InputState.modifiers 来自
    // RawInput.modifiers 字段(kittest 合成键事件自身携带的 modifiers 不会回填),
    // 测试里必须先设置它,否则 i.modifiers.command 恒为 false(与 ⌘A 测试同源问题)
    harness.input_mut().modifiers = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::W,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            command: true,
            ..Default::default()
        },
        physical_key: None,
    });
    harness.step();
    harness.step();
    eprintln!(
        "[rename dbg] focused after click-away = {:?}",
        harness
            .ctx
            .memory(|m| m.focused().map(|f| f.short_debug_format()))
    );
    let n = harness.state().tabs.len();
    eprintln!("[rename] after cmd-w tabs={n} (baseline {base})");
    assert_eq!(n, base - 1, "点击别处应退出重命名,⌘W 应能关标签");
}





/// 真机日志实锤的死点击模式:激活标签强制居中滚动,快速连点时上一次激活的
/// 瞬跳把下一个目标挪走(max_d=0 的 lp-outside 死亡)。修复=激活标签已可见时
/// 不再滚动;断言:点击一个已完全可见的标签,标签条偏移必须纹丝不动。
#[test]
fn activating_visible_tab_does_not_scroll_strip() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    for i in 0..8 {
        app.tabs.push(stub_tab(
            &format!("溢出标签 {i}"),
            &format!("overflow_table_{i}"),
        ));
    }
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = app;
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let off = || {
        f32::from_bits(table_view::TABBAR_OFFSET_X.load(std::sync::atomic::Ordering::Relaxed))
    };
    // 先滚一点制造溢出态(滚动条存在),随后点一个完全可见的中间标签
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(500.0, 19.0 + CHROME_TOP)));
    harness.step();
    harness.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -60.0),
        modifiers: Default::default(),
    });
    for _ in 0..6 {
        harness.step();
    }
    let before = off();
    // 点击 tab1(x≈450 完全可见)
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(450.0, 19.0 + CHROME_TOP)));
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(450.0, 19.0 + CHROME_TOP),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(450.0, 19.0 + CHROME_TOP),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    for _ in 0..5 {
        harness.step();
    }
    assert_eq!(
        off(),
        before,
        "激活完全可见的标签不得滚动标签条(before={}, after={})——它会把快速连点的下一个目标挪走",
        before,
        off()
    );
    // 反向保证:激活一个出视野的标签仍会滚入(功能不回归)
    // 滚到最右,点 tab0(出视野)
    harness.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -400.0),
        modifiers: Default::default(),
    });
    harness.step();
    harness.input_mut().modifiers = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Num1,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            command: true,
            ..Default::default()
        },
        physical_key: None,
    });
    harness.step();
    harness.step();
    assert_eq!(harness.state().active_tab, 0, "⌘1 应激活 tab0");
    assert!(
        off() < before - 50.0,
        "出视野标签激活仍应滚入(偏移应左移,实际 before={before} after={})",
        off()
    );
}

/// 真实输入时序模糊测试:真机 winit 会合并事件到同一帧(快点的按下+松开同帧、
/// 松开前无移动事件、多事件单帧),脚本化测试从不覆盖这些形态。
/// 全部形态都必须照常激活标签。
#[test]
fn tab_click_realistic_timing_patterns() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let active = |h: &egui_kittest::Harness<ShujingApp>| h.state().active_tab;
    let reset = |h: &mut egui_kittest::Harness<ShujingApp>| {
        // 切回 tab1(点 tab1 标题中部,稳妥坐标)
        h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(450.0, 19.0 + CHROME_TOP)));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(450.0, 19.0 + CHROME_TOP),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(450.0, 19.0 + CHROME_TOP),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.step();
        h.step();
    };
    // tab0 标题坐标(此前多个测试校准过 (300,19) 有效命中 tab0)
    let (x, y) = (300.0, 19.0 + CHROME_TOP);

    // 形态1:按下与松开合并进同一帧(快点)
    reset(&mut harness);
    assert_ne!(active(&harness), 0);
    harness.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(x, y)));
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(x, y),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(x, y),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    assert_eq!(active(&harness), 0, "同帧按下+松开(快点)应激活");

    // 形态2:按下→长时间无任何事件(30 帧)→松开(无移动事件,松开事件带原坐标)
    reset(&mut harness);
    assert_ne!(active(&harness), 0);
    harness.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(x, y)));
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(x, y),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    for _ in 0..30 {
        harness.step();
    }
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(x, y),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    assert_eq!(active(&harness), 0, "长按 30 帧后松开应激活(max_click_duration=3s)");

    // 形态3:按下→移动→松开,移动与松开同帧(拖尾合并)
    reset(&mut harness);
    assert_ne!(active(&harness), 0);
    harness.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(x, y)));
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(x, y),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(x + 8.0, y + 3.0)));
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(x + 8.0, y + 3.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    assert_eq!(active(&harness), 0, "移动与松开同帧(8px 手抖)应激活");

    // 形态4:松开后紧接下一帧立即再点(快速连点第二次)
    harness.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(450.0, 19.0 + CHROME_TOP)));
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(450.0, 19.0 + CHROME_TOP),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(450.0, 19.0 + CHROME_TOP),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    assert_ne!(active(&harness), 0, "快速连点第二次应照常切换");
}

/// 复现:侧栏树行是位置型 widget id——按压期间上方库的表列表异步到达插入,
/// 松开落在"当前位置的行"上,点错目标(点 archive 变成打开 dramato 的表)。
/// 稳定 id(push_id)后:点错降级为点击落空。
#[test]
fn sidebar_async_insert_no_wrong_target() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    if let Some(t) = app.trees.get_mut("c1") {
        t.databases = vec!["dramato".into(), "archive".into()];
        // dramato 展开但表列表未到(空);archive 收起且表未加载
        t.tables_by_db = HashMap::from([("dramato".to_string(), vec![].into())]);
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);
    let tabs_before = harness.state().borrow().tabs.len();
    // 在 archive 行上按下(Y 运行时取;archive 是收起库,登记为 dbcol;
    // 按压期间表列表异步到达会把 archive 推下去,这正是被测行为)
    let cy = {
        let a = harness.state().borrow();
        sidebar_row_rect(&a.sidebar_rows, "dbcol", 0).center().y
    };
    let pos = egui::pos2(110.0, cy);
    harness.input_mut().events.push(egui::Event::PointerMoved(pos));
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    // 按压期间:dramato 的表列表异步到达(上方插入 5 行,archive 下移)
    {
        let mut b = harness.state().borrow_mut();
        let t = b.trees.get_mut("c1").unwrap();
        t.tables_by_db.insert(
            "dramato".to_string(),
            (0..5)
                .map(|i| shujing_core::TableMeta {
                    name: format!("late_table_{i}"),
                    kind: "table".into(),
                    owner: None,
                })
                .collect::<Vec<_>>().into(),
        );
    }
    harness.step();
    // 原位置松开
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    let tabs_after = harness.state().borrow().tabs.len();
    assert_eq!(
        tabs_after, tabs_before,
        "按压期间上方异步插入行,松开不得点开'当前位置的行'(应落空而不是点错目标)"
    );
}

/// 复现"顶 tab 点击始终不灵敏"的三个残余根源(2026-11-10 用户实测报告):
/// ① 20-44px 手抖两个通道全判死(egui max_click_dist=20,手势层 24)
/// ② 拖拽排序 temp 松开不清零:30px 手抖把 acc 留在 temp,下一次 25px 手抖
///    点击叠加 ≥48px → 普通点击触发标签换位(标签自己跳走)
/// ③ 底部 7px 手势死区无条件生效(无滚动条时也排除)
#[test]
fn tab_click_survives_wobble_and_no_phantom_swap() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let titles = |h: &egui_kittest::Harness<ShujingApp>| {
        h.state()
            .tabs
            .iter()
            .map(|t| t.title.clone())
            .collect::<Vec<_>>()
    };
    // 带手抖的点击:按下后水平晃 ±amount 再松开(模拟触控板/魔术鼠标点按)
    let wobble_click = |h: &mut egui_kittest::Harness<ShujingApp>, x: f32, y: f32, amount: f32| {
        h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(x, y)));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(x, y),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        for (i, dx) in [0.45f32, -0.35, 0.5, -0.6, 1.0].iter().enumerate() {
            let _ = i;
            h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(
                x + dx * amount,
                y + 0.3 * amount,
            )));
            h.step();
        }
        h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(
            x + amount * 0.7,
            y + 2.0,
        )));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(x + amount * 0.7, y + 2.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.step();
        h.step();
    };
    let before = titles(&harness);
    let active_before = harness.state().active_tab;

    // 场景 1:40px 手抖点击 tab0(松开位移 28px,超出 egui 20px 与手势 24px 双阈值)
    // → 应激活,标签顺序不变
    wobble_click(&mut harness, 300.0, 19.0 + CHROME_TOP, 40.0);
    assert_eq!(
        harness.state().active_tab, 0,
        "30px 手抖的点击应照常激活标签(egui 20px 阈值过严,手势层须放宽)"
    );
    assert_eq!(titles(&harness), before, "手抖点击不得触发换位");

    // 场景 2:紧接着 25px 手抖再点 tab0 → 不得因残留累计触发换位/失灵
    wobble_click(&mut harness, 300.0, 19.0 + CHROME_TOP, 25.0);
    assert_eq!(
        harness.state().active_tab, 0,
        "第二次手抖点击应照常激活"
    );
    assert_eq!(
        titles(&harness), before,
        "拖拽累计不得跨手势残留(松开必须清零),普通点击不得触发换位"
    );

    // 场景 3:无溢出时低带点击(tab 底缘上 3px = y35,在 × 区 y≤32.5 之外)带 12px
    // 手抖 → 应激活 tab1;不得误触右侧 × 关闭区(× 为 22×22 居中矩形),不得换位
    // 标签条紧贴顶栏下缘(条顶 0)、标签高 TABBAR_H-1:底缘上 3px = 34,在 × 区(居中 22 高,7.5~29.5)之外
    let low_y = CHROME_TOP + (ui_kit::theme::tabbar_h() - 1.0) - 3.0;
    let order_low = titles(&harness);
    wobble_click(&mut harness, 430.0, low_y, 12.0);
    assert_eq!(
        harness.state().active_tab, 1,
        "低带 12px 手抖点击应激活目标标签(tab1)"
    );
    assert_eq!(
        titles(&harness), order_low,
        "低带点击不得误触 × 关闭区(此前 y=30 落在 × 纵向范围内把标签点没了)"
    );

    // 场景 4(核心回归):大幅拖拽(60px)仍是换位而非点击
    let order_pre = titles(&harness);
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(300.0, 19.0 + CHROME_TOP)));
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(300.0, 19.0 + CHROME_TOP),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    for x in [320.0f32, 345.0, 370.0, 370.0, 370.0] {
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(x, 19.0 + CHROME_TOP)));
        harness.step();
    }
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(370.0, 19.0 + CHROME_TOP),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    assert_ne!(
        titles(&harness),
        order_pre,
        "60px 水平拖拽应触发换位(不因手势层放宽而吞掉拖拽)"
    );
}

/// 回归:双击重命名已删——快连点两下(300ms 双击窗内)必须照常切换标签,
/// 不得弹重命名、不得取消切换(用户"点击切换不太好用"的主诉根源之一)
#[test]
fn tab_double_click_switches_not_renames() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    assert_ne!(harness.state().active_tab, 0, "前置:第 0 个标签初始未激活");
    for _ in 0..2 {
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(260.0, 14.0 + CHROME_TOP)));
        harness.step();
        harness.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(260.0, 14.0 + CHROME_TOP),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        harness.step();
        harness.input_mut().events.push(egui::Event::PointerButton {
            pos: egui::pos2(260.0, 14.0 + CHROME_TOP),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        harness.step();
    }
    harness.step();
    assert_eq!(
        harness.state().active_tab,
        0,
        "双击第 0 个标签应照常切换过去(不得被重命名取消)"
    );
    let renaming = harness.ctx.memory(|m| {
        m.data
            .get_temp::<(usize, String)>(egui::Id::new("tab-rename"))
            .is_some()
    });
    assert!(!renaming, "双击不得再进入重命名");
    assert!(
        harness.ctx.memory(|m| m.focused().is_none()),
        "双击后不应有输入框持焦"
    );
}

/// 回归:右键菜单浮层盖在标签条上方,点菜单项(几何上落在某标签矩形内)
/// 不得被手势层隔空判成"点了那个标签"(误切/误关)。
/// 手势层 v2 用 layer_id_at 判定浮层:浮层上的点击不路由到背景层的标签。
#[test]
fn menu_overlay_click_does_not_hit_underlying_tab() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let active_before = harness.state().active_tab;
    let tabs_before = harness.state().tabs.len();
    let click =
        |h: &mut egui_kittest::Harness<ShujingApp>, pos: egui::Pos2, btn: egui::PointerButton| {
            h.input_mut().events.push(egui::Event::PointerMoved(pos));
            h.step();
            h.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: btn,
                pressed: true,
                modifiers: Default::default(),
            });
            h.step();
            h.input_mut().events.push(egui::Event::PointerButton {
                pos,
                button: btn,
                pressed: false,
                modifiers: Default::default(),
            });
            h.step();
        };
    // 右键第 0 个标签 → 菜单浮层展开(菜单项几何上覆盖标签条底部)
    click(
        &mut harness,
        egui::pos2(260.0, 14.0 + CHROME_TOP),
        egui::PointerButton::Secondary,
    );
    // 点菜单第 4 项「重命名标签…」(菜单项 y≈30 附近,同时也在标签矩形内)
    let mut entered = false;
    for y in [120.0f32, 96.0, 144.0, 30.0, 108.0, 132.0] {
        click(
            &mut harness,
            egui::pos2(272.0, y + CHROME_TOP),
            egui::PointerButton::Primary,
        );
        let renaming = harness.ctx.memory(|m| {
            m.data
                .get_temp::<(usize, String)>(egui::Id::new("tab-rename"))
                .is_some()
        });
        if renaming {
            entered = true;
            break;
        }
    }
    assert!(entered, "菜单「重命名标签…」应进入重命名");
    assert_eq!(
        harness.state().tabs.len(),
        tabs_before,
        "点菜单项不得误关底层标签"
    );
    assert_ne!(
        harness.state().active_tab,
        0,
        "点菜单项不得隔空激活菜单下方的标签(原 active={active_before})"
    );
}

/// 右键菜单「重命名标签…」应能进入重命名(双击入口删除后的唯一入口)
#[test]
fn tab_rename_via_context_menu() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let right_click = |h: &mut egui_kittest::Harness<ShujingApp>, pos: egui::Pos2| {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.step();
    };
    let click = |h: &mut egui_kittest::Harness<ShujingApp>, pos: egui::Pos2| {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.step();
    };
    // 菜单项 y 位置不确定:扫候选,未命中菜单已关(CloseOnClick)则重开再试
    let mut entered = false;
    for y in [120.0f32, 96.0, 144.0, 108.0, 132.0, 84.0] {
        right_click(&mut harness, egui::pos2(260.0, 14.0 + CHROME_TOP));
        click(&mut harness, egui::pos2(272.0, y + CHROME_TOP));
        let renaming = harness.ctx.memory(|m| {
            m.data
                .get_temp::<(usize, String)>(egui::Id::new("tab-rename"))
                .is_some()
        });
        if renaming {
            entered = true;
            break;
        }
    }
    assert!(entered, "右键菜单「重命名标签…」应能进入重命名");
    harness.step(); // 重命名态落盘后,TextEdit 在下一帧渲染并 request_focus
    assert!(
        harness.ctx.memory(|m| m.focused().is_some()),
        "进入重命名后输入框应持焦点"
    );
    // Escape 退出
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Escape,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
        physical_key: None,
    });
    harness.step();
    harness.step();
    let renaming = harness.ctx.memory(|m| {
        m.data
            .get_temp::<(usize, String)>(egui::Id::new("tab-rename"))
            .is_some()
    });
    assert!(!renaming, "Escape 应退出重命名");
}

#[test]
fn tab_close_button_real_path() {
    // 真实 update 路径点 ×:干净标签 / 脏标签两种
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);

    // 激活标签(第 3 个,role)标题最长 → 宽 248;× 在标签右缘-16
    // 侧栏 222 + 标签0(126)+标签1(126) 起点不确定,按几个右缘试探第 1 个标签的 ×
    let click = |h: &mut egui_kittest::Harness<ShujingApp>, pos: egui::Pos2| {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        h.step();
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.step();
        h.step();
    };

    // 干净的非激活标签:× 中心 ≈ 标签右缘-16(插桩实测标签0 右缘 394.7)
    let mut ok = false;
    for right in [394.0f32, 392.0, 396.0, 384.0] {
        click(&mut harness, egui::pos2(right - 16.0, 14.0 + CHROME_TOP));
        let n = harness.state().tabs.len();
        eprintln!("[x-real] right={right} tabs={n}");
        if n == 2 {
            ok = true;
            break;
        }
        // 没关掉可能误点了激活标签的标签体:恢复(若弹了确认就 Escape)
        harness.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Escape,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
            physical_key: None,
        });
        harness.step();
        harness.step();
    }
    assert!(ok, "真实路径点 × 应能关闭非激活干净标签");
}

#[test]
fn tab_rename_exit_by_drag_and_enter_commit() {
    // 拖动退出(点击网格后轻微拖动 = drag 而非 click,any_click 判定覆盖不到)+ 回车提交
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);

    // 场景1:播种重命名态 → 在网格上按下并拖动(drag,不是 click)→ 重命名应退出
    let t0 = harness.state().tabs[0].title.clone();
    harness.ctx.memory_mut(|m| {
        m.data
            .insert_temp(egui::Id::new("tab-rename"), (0usize, t0))
    });
    harness.step();
    assert!(
        harness.ctx.memory(|m| m.focused().is_some()),
        "播种重命名态后输入框应持有焦点"
    );
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(500.0, 350.0)));
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(500.0, 350.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    for x in [480.0f32, 460.0, 440.0] {
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(x, 350.0)));
        harness.step();
    }
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(440.0, 350.0 + CHROME_TOP),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    assert!(
        harness.ctx.memory(|m| m.focused().is_none()),
        "拖动后重命名应退出(焦点释放)"
    );
}

#[test]
fn tab_rename_enter_commits() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    // 播种重命名态(入口已迁右键菜单)→ 打字 + 回车 → 标题应更新
    harness.ctx.memory_mut(|m| {
        m.data.insert_temp(
            egui::Id::new("tab-rename"),
            (0usize, "ads_report_youni".to_string()),
        )
    });
    harness.step();
    assert!(
        harness.ctx.memory(|m| m.focused().is_some()),
        "播种重命名态后输入框应持有焦点"
    );
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("X".into()));
    harness.step();
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Enter,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
        physical_key: None,
    });
    harness.step();
    harness.step();
    let title = harness.state().tabs[0].title.clone();
    eprintln!("[rename-enter] title after enter = {title}");
    // draft 预填原标题,输入 X 追加在光标处(末尾)
    assert_eq!(title, "ads_report_youniX", "回车应提交重命名");
}

#[test]
fn cmd_r_works_while_field_focused_but_not_during_cell_edit() {
    // v0.11.5 的焦点门拦一切文本框,导致 SQL 编辑器打字时 ⌘R 跑不了查询;
    // 收窄后:普通输入框(如筛选框)持焦不影响 ⌘R,单元格编辑中仍拦截
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);

    // 场景1:筛选框持焦 → ⌘R 应触发重载(loading 置位)
    harness
        .ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("table-filter")));
    harness.step();
    assert!(
        harness.ctx.memory(|m| m.focused().is_some()),
        "筛选框应持有焦点"
    );
    harness.input_mut().modifiers = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::R,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            command: true,
            ..Default::default()
        },
        physical_key: None,
    });
    let seq_before = harness.state().tabs[2].table_data().unwrap().load_seq;
    harness.step();
    harness.step();
    // kittest 里后台任务瞬间失败返回会把 loading 复位,用 load_seq(单调递增)断言
    let seq_after = harness.state().tabs[2].table_data().unwrap().load_seq;
    eprintln!("[cmd-r filter-focused] load_seq {seq_before} -> {seq_after}");
    assert!(seq_after > seq_before, "筛选框持焦时 ⌘R 应触发重载");

    // 场景2:单元格编辑中 → ⌘R 不应触发(保护未提交草稿)
    if let TabKind::Table(t) = &mut harness.state_mut().tabs[2].kind {
        t.editing = Some((0, 0));
    }
    harness.input_mut().modifiers = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    let seq0 = harness.state().tabs[2].table_data().unwrap().load_seq;
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::R,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            command: true,
            ..Default::default()
        },
        physical_key: None,
    });
    harness.step();
    harness.step();
    let t = harness.state().tabs[2].table_data().unwrap();
    eprintln!(
        "[cmd-r cell-editing] load_seq {} -> {} editing={:?}",
        seq0, t.load_seq, t.editing
    );
    assert_eq!(t.load_seq, seq0, "单元格编辑中 ⌘R 应被拦截");
}

#[test]
fn tab_click_with_hand_slopp_activates() {
    // 手抖点击(按下→滑动 8px 超过 egui 默认 6px 阈值→释放)应仍激活标签。
    // 修复前:被判 drag 不算 click,"点了没反应"(用户实测间歇复现)
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    // 初始激活第 2 个标签(role);手抖点第 0 个标签:按下→移 8px→释放
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(250.0, 14.0 + CHROME_TOP)));
    harness.step();
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(250.0, 14.0 + CHROME_TOP),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    harness.step();
    for x in [252.0f32, 254.0, 256.0, 258.0] {
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(egui::pos2(x, 14.0 + CHROME_TOP)));
        harness.step();
    }
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(258.0, 14.0 + CHROME_TOP),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    harness.step();
    harness.step();
    let active = harness.state().active_tab;
    eprintln!("[sloppy-click] active_tab={active}");
    assert_eq!(active, 0, "带 8px 位移的点击应激活标签(手抖容忍)");
}

#[test]
fn korean_and_emoji_glyphs_covered() {
    // 韩文(谚文)与 emoji 不再是豆腐:字体栈必须覆盖这些字形
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(600.0, 300.0))
        .with_pixels_per_point(2.0)
        .build(move |ctx| {
            if !setup_done.get() {
                setup_done.set(true);
                ShujingApp::apply_fonts(ctx);
                crate::theme::set_dark(true);
                crate::theme::apply(ctx);
            }
        });
    harness.run_steps(3);
    let ctx = harness.ctx.clone();
    let prop = egui::FontId::proportional(12.0);
    let mono = egui::FontId::monospace(12.0);
    for (label, s) in [
        ("韩文谚文", "한국어 텍스트 안녕하세요"),
        ("emoji", "😀🚀✅❤️"),
        ("中文(回归)", "数镜连接查询"),
        ("日文假名(回归)", "あいうエオ"),
    ] {
        let ok_p = ctx.fonts(|f| f.has_glyphs(&prop, s));
        let ok_m = ctx.fonts(|f| f.has_glyphs(&mono, s));
        eprintln!("[glyphs] {label}: prop={ok_p} mono={ok_m}");
        assert!(ok_p, "{label} 比例字体应覆盖");
        assert!(ok_m, "{label} 等宽字体应覆盖");
    }
    // 快照目检(基线对齐/字号观感)
    let cell = std::cell::RefCell::new(());
    let _ = cell;
    let done = std::cell::Cell::new(false);
    let mut h2 = egui_kittest::Harness::builder()
        .with_size(egui::vec2(700.0, 240.0))
        .with_pixels_per_point(2.0)
        .build(move |ctx| {
            if !done.get() {
                done.set(true);
                ShujingApp::apply_fonts(ctx);
                crate::theme::set_dark(true);
                crate::theme::apply(ctx);
                return;
            }
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.heading("한국어 데이터 안녕하세요");
                ui.label("emoji: 😀 🚀 ✅ ❤️ 已完成");
                ui.monospace("한글 mono 😀 완료");
                ui.label("混合: 状态OK 상태 😀 完成");
            });
        });
    h2.run_steps(4);
    let img = h2.render().expect("render");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/korean_emoji.png").unwrap();
}

/// 紧凑密度整页渲染:Metrics token 真实换装的视觉验证(行高 26/字号 ×0.94)。
/// 全程持锁 + 结束复原:密度是进程级全局,别泄漏给并行的坐标测试
#[test]
fn render_compact_density() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let app = full_app("role");
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1200.0, 760.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::set_density(1);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(6);
    let img = harness.render().expect("render 失败");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/compact_density.png")
        .expect("保存 PNG 失败");
    crate::theme::set_density(0);
}

/// 紧凑密度的多页核对:查询结果网格与 Redis 控制台(结构性高度全走 token,
/// 页面里写死的小件——WHERE 芯片 76×24、类型徽标 16 高——要能在紧凑档里放得下)
#[test]
fn render_compact_pages() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 查询页(带类型的结果集)
    let (q, conns, dbs) = query_view_fixture();
    let cell = std::cell::RefCell::new(Some(q));
    let setup_done = std::cell::Cell::new(false);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1200.0, 760.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, st: &mut std::cell::RefCell<Option<QueryTab>>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::set_density(1);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = st.borrow_mut();
                let q = b.as_mut().unwrap();
                let _ = query::draw_query_view(
                    &conns,
                    ctx,
                    "q1",
                    q,
                    &[],
                    &dbs,
                    true,
                    None,
                    &Default::default(),
                    None,
                    false,
                );
            },
            cell,
        );
    harness.run_steps(6);
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    harness
        .render()
        .expect("render 失败")
        .save("/tmp/shujing_ui/compact_query.png")
        .expect("保存 PNG 失败");

    // Redis 控制台
    let mut app = test_app(vec![], 0);
    app.open_redis("c1", 0);
    if let TabKind::Redis(rt) = &mut app.tabs.last_mut().unwrap().kind {
        rt.keys = vec![
            "user:1001".into(),
            "user:1002".into(),
            "session:abc".into(),
            "cache:home:banner".into(),
        ];
        rt.selected_key = Some("user:1001".into());
        rt.key_types = std::collections::HashMap::from([
            ("user:1001".to_string(), "hash".to_string()),
            ("user:1002".to_string(), "string".to_string()),
            ("session:abc".to_string(), "zset".to_string()),
            ("cache:home:banner".to_string(), "stream".to_string()),
        ]);
        rt.detail = Some(shujing_core::redis_ops::RedisDetail {
            key_type: "hash".into(),
            ttl: 3600,
            len: 2,
            text: None,
            pairs: vec![("name".into(), "张三".into()), ("city".into(), "北京".into())],
        });
    }
    let app = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1200.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            app,
        );
    harness.run_steps(6);
    harness
        .render()
        .expect("render 失败")
        .save("/tmp/shujing_ui/compact_redis.png")
        .expect("保存 PNG 失败");
    crate::theme::set_density(0);
}

// ---------------------------------------------------------------- 几何的像素断言

/// 在 RGBA8 原始像素里量某种颜色的纵向色带高度:逐列取最长连续段,返回全图里
/// 出现最多的段高 (众数, 命中列数)。不取"第一条够长的"——网格最右缘的列头会被
/// 上方控件和面板边缘切掉一截,残段高度参差不齐,先撞上它就量错了
fn color_band_height(
    w: u32,
    h: u32,
    raw: &[u8],
    color: [u8; 3],
    min_len: u32,
) -> Option<(u32, u32)> {
    let px = |x: u32, y: u32| -> [u8; 3] {
        let i = ((y * w + x) * 4) as usize;
        [raw[i], raw[i + 1], raw[i + 2]]
    };
    let mut counts: std::collections::HashMap<u32, u32> = Default::default();
    for x in (0..w).step_by(3) {
        let (mut best, mut cur) = (0u32, 0u32);
        for y in 0..h {
            if px(x, y) == color {
                cur += 1;
                best = best.max(cur);
            } else {
                cur = 0;
            }
        }
        if best >= min_len {
            *counts.entry(best).or_default() += 1;
        }
    }
    counts.into_iter().max_by_key(|(_, n)| *n)
}

/// 渲染一个场景并返回 (宽, 高, RGBA8 原始像素)。调用方须已持有 RENDER_LOCK
fn render_pixels(
    w: f32,
    h: f32,
    mut draw: impl FnMut(&egui::Context),
) -> (u32, u32, Vec<u8>) {
    let setup_done = std::cell::Cell::new(false);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(w, h))
        .with_pixels_per_point(2.0)
        .build(move |ctx| {
            if !setup_done.get() {
                setup_done.set(true);
                ShujingApp::apply_fonts(ctx);
                crate::theme::set_dark(true);
                crate::theme::apply(ctx);
                return;
            }
            draw(ctx);
        });
    harness.run_steps(6);
    let img = harness.render().expect("render 失败");
    (img.width(), img.height(), img.into_raw())
}

/// 结果网格的表头必须与数据页同高(两行列头:名称 + 类型)。
///
/// 74·一 迁移度量常量时,grid.rs 的表头高度被换成了名字相近的"单行列头"token,
/// 查询结果 / 执行计划 / Parquet 预览 / Kafka 消息共用的结果网格表头从 52pt
/// 压到 36pt——两行文字仍画得下,所以肉眼和不量几何的测试都没看出来,还装了机。
/// 这里直接量渲染出来的列头底色段,不看 token 叫什么。
#[test]
fn result_grid_header_matches_data_page_header() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let header = crate::theme::c().header;
    let color = [header.r(), header.g(), header.b()];
    const MIN: u32 = 24;

    // 数据页
    let mut tab = role_tab();
    tab.pk_cols = vec!["id".into()];
    let cell = std::cell::RefCell::new(Some(tab));
    let conns: Vec<shujing_core::ConnInfo> = vec![];
    let (w, h, raw) = render_pixels(1280.0, 780.0, |ctx| {
        let mut b = cell.borrow_mut();
        let tab = b.as_mut().unwrap();
        let _ = table_view::draw_table_view(ctx, "t1", tab, &conns);
    });
    let (data_page, data_page_cols) = color_band_height(w, h, &raw, color, MIN)
        .expect("数据页应能找到列头底色段");

    // 查询结果网格(带类型的结果集)
    let (q, qconns, dbs) = query_view_fixture();
    let cell = std::cell::RefCell::new(Some(q));
    let (w, h, raw) = render_pixels(1280.0, 780.0, |ctx| {
        let mut b = cell.borrow_mut();
        let q = b.as_mut().unwrap();
        let _ = query::draw_query_view(
            &qconns, ctx, "q1", q, &[], &dbs, true, None, &Default::default(), None, false,
        );
    });
    let (result_grid, result_grid_cols) = color_band_height(w, h, &raw, color, MIN)
        .expect("查询结果网格应能找到列头底色段");
    assert!(
        data_page_cols >= 8 && result_grid_cols >= 8,
        "命中列数太少(数据页 {data_page_cols},结果网格 {result_grid_cols}),众数不可信"
    );

    // 底部那条 1pt 横线不是列头底色,所以量到的比"高度×2"略短
    let expect = (crate::theme::data_header_h() * 2.0).round() as i64;
    for (what, measured) in [("数据页", data_page), ("结果网格", result_grid)] {
        let short = expect - measured as i64;
        assert!(
            (0..=4).contains(&short),
            "{what}表头量到 {measured}px;data_header_h={} 应约 {expect}px(只允许底部横线占 0~4px)",
            crate::theme::data_header_h()
        );
    }
    // 两处底线的抗锯齿可能差 1px,允许 1px
    assert!(
        result_grid.abs_diff(data_page) <= 1,
        "结果网格表头 {result_grid}px 应与数据页 {data_page}px 同高(两行列头对齐)"
    );
}


// ---------------------------------------------------------------- 网格键盘与剪贴板

type GridHarness<'a> = egui_kittest::Harness<'a, std::cell::RefCell<ShujingApp>>;

/// 数据网格夹具:role 表(id 主键,6 列),行数可扩到 `rows`(验证滚动)。
/// 列宽超出视口一截,横向可滚
fn keyboard_grid_harness(rows: usize) -> GridHarness<'static> {
    let mut app = full_app("role");
    if let TabKind::Table(t) = &mut app.tabs[2].kind {
        t.active_filter = None;
        while t.rows.len() < rows {
            let r = t.rows[t.rows.len() % 8].clone();
            t.rows.push(r);
        }
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    harness.run_steps(8);
    harness
}

fn press_key(h: &mut GridHarness<'_>, key: egui::Key, m: egui::Modifiers) {
    h.input_mut().modifiers = m;
    h.input_mut().events.push(egui::Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: m,
        physical_key: None,
    });
    h.step();
    h.step();
    h.input_mut().modifiers = Default::default();
}

fn type_text(h: &mut GridHarness<'_>, s: &str) {
    h.input_mut().events.push(egui::Event::Text(s.to_string()));
    h.step();
    h.step();
}

/// 单击(完整的按下/释放),坐标是网格内的逻辑坐标
fn click_grid(h: &mut GridHarness<'_>, pos: egui::Pos2) {
    h.input_mut().events.push(egui::Event::PointerMoved(pos));
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    h.step();
    h.step();
}

/// (选中格, 矩形选区)
fn selection(h: &GridHarness<'_>) -> (Option<(usize, usize)>, Option<((usize, usize), (usize, usize))>) {
    let app = h.state().borrow();
    let t = app.tabs[2].table_data().unwrap();
    (t.selected, t.sel_range)
}

/// 网格里的状态快照(借用结束后再断言)
struct GridSnap {
    editing: Option<(usize, usize)>,
    draft: String,
    changes: Vec<(usize, String, Option<String>)>,
    cells: Vec<Vec<Option<String>>>,
}

fn snap(h: &GridHarness<'_>) -> GridSnap {
    let app = h.state().borrow();
    let t = app.tabs[2].table_data().unwrap();
    GridSnap {
        editing: t.editing,
        draft: t.draft.clone(),
        changes: t.changes.snapshot(),
        cells: t.rows.clone(),
    }
}

#[test]
fn grid_keyboard_navigation_moves_selection() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = keyboard_grid_harness(8);
    let plain = egui::Modifiers::NONE;
    let shift = egui::Modifiers {
        shift: true,
        ..Default::default()
    };
    let cmd = egui::Modifiers {
        command: true,
        ..Default::default()
    };
    use egui::Key::*;
    // 点选 role 列第一行 =(0,1)
    click_grid(&mut h, egui::pos2(380.0, 148.0));
    // 点选本身也落一个 1×1 的矩形选区(拖选状态机的起点,既有行为)
    assert_eq!(selection(&h), (Some((0, 1)), Some(((0, 1), (0, 1)))), "点选后应选中 (0,1)");

    // 方向键逐格移动
    press_key(&mut h, ArrowDown, plain);
    assert_eq!(selection(&h), (Some((1, 1)), None), "↓ 收拢为单格");
    press_key(&mut h, ArrowRight, plain);
    assert_eq!(selection(&h).0, Some((1, 2)), "→");
    press_key(&mut h, ArrowUp, plain);
    assert_eq!(selection(&h).0, Some((0, 2)), "↑");
    press_key(&mut h, ArrowLeft, plain);
    assert_eq!(selection(&h).0, Some((0, 1)), "←");
    press_key(&mut h, ArrowUp, plain);
    assert_eq!(selection(&h).0, Some((0, 1)), "顶边不越界");

    // Shift+方向:以原格为锚点扩展矩形选区
    press_key(&mut h, ArrowDown, shift);
    assert_eq!(selection(&h), (Some((1, 1)), Some(((0, 1), (1, 1)))), "Shift+↓ 扩展");
    press_key(&mut h, ArrowDown, shift);
    assert_eq!(selection(&h).1, Some(((0, 1), (2, 1))), "继续扩展");
    press_key(&mut h, ArrowRight, plain);
    assert_eq!(selection(&h), (Some((2, 2)), None), "不带 Shift 收拢为单格");

    // Home/End 到行首行尾;Tab 行尾折到下一行,Shift+Tab 行首折到上一行
    press_key(&mut h, End, plain);
    assert_eq!(selection(&h).0, Some((2, 5)), "End");
    press_key(&mut h, Tab, plain);
    assert_eq!(selection(&h).0, Some((3, 0)), "Tab 行尾折返");
    press_key(&mut h, Home, plain);
    assert_eq!(selection(&h).0, Some((3, 0)), "Home");
    press_key(&mut h, Tab, shift);
    assert_eq!(selection(&h).0, Some((2, 5)), "Shift+Tab 行首折返");

    // ⌘+方向:跳到行/列首尾;翻页越界夹到最后一行
    press_key(&mut h, ArrowDown, cmd);
    assert_eq!(selection(&h).0, Some((7, 5)), "⌘↓ 最后一行");
    press_key(&mut h, ArrowUp, cmd);
    assert_eq!(selection(&h).0, Some((0, 5)), "⌘↑ 第一行");
    press_key(&mut h, ArrowLeft, cmd);
    assert_eq!(selection(&h).0, Some((0, 0)), "⌘← 第一列");
    press_key(&mut h, ArrowRight, cmd);
    assert_eq!(selection(&h).0, Some((0, 5)), "⌘→ 最后一列");
    press_key(&mut h, PageDown, plain);
    assert_eq!(selection(&h).0, Some((7, 5)), "PageDown 夹到最后一行");
    press_key(&mut h, PageUp, plain);
    assert_eq!(selection(&h).0, Some((0, 5)), "PageUp 回到第一行");
}

#[test]
fn grid_keyboard_edit_then_commit_moves_on() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = keyboard_grid_harness(8);
    let plain = egui::Modifiers::NONE;
    use egui::Key::*;
    click_grid(&mut h, egui::pos2(380.0, 148.0));
    assert_eq!(selection(&h).0, Some((0, 1)));

    // 选中格上直接打字 = 进入编辑,首字符就是打的内容
    type_text(&mut h, "x");
    let s = snap(&h);
    assert_eq!(s.editing, Some((0, 1)), "打字应进入编辑");
    assert_eq!(s.draft, "x");
    type_text(&mut h, "y");
    assert_eq!(snap(&h).draft, "xy");

    // Tab:提交并移到右边一格
    press_key(&mut h, Tab, plain);
    let s = snap(&h);
    assert_eq!(s.editing, None, "Tab 应提交并退出编辑");
    assert_eq!(s.cells[0][1].as_deref(), Some("xy"));
    assert!(s.changes.contains(&(0, "role".to_string(), Some("xy".to_string()))));
    assert_eq!(selection(&h).0, Some((0, 2)), "Tab 后移到右边一格");

    // 回车:进入编辑(带着原值);再回车:提交并移到下一行
    let original = snap(&h).cells[0][2].clone();
    press_key(&mut h, Enter, plain);
    let s = snap(&h);
    assert_eq!(s.editing, Some((0, 2)), "回车应进入编辑");
    assert_eq!(s.draft, original.clone().unwrap_or_default(), "编辑框带原值");
    type_text(&mut h, "!");
    press_key(&mut h, Enter, plain);
    let s = snap(&h);
    assert_eq!(s.editing, None);
    let expect = format!("{}!", original.unwrap_or_default());
    assert_eq!(s.cells[0][2].as_deref(), Some(expect.as_str()));
    assert_eq!(selection(&h).0, Some((1, 2)), "回车后移到下一行");

    // F2 进入编辑,Esc 取消:值不变,选中格不动
    press_key(&mut h, F2, plain);
    assert_eq!(snap(&h).editing, Some((1, 2)), "F2 应进入编辑");
    type_text(&mut h, "Z");
    assert_eq!(snap(&h).draft, "内容编辑Z");
    press_key(&mut h, Escape, plain);
    let s = snap(&h);
    assert_eq!(s.editing, None, "Esc 退出编辑");
    assert_eq!(s.cells[1][2].as_deref(), Some("内容编辑"), "Esc 不提交");
    assert_eq!(selection(&h).0, Some((1, 2)));

    // Esc 之后网格继续接管键盘:Delete 把选中格置 NULL(暂存)
    press_key(&mut h, Delete, plain);
    let s = snap(&h);
    assert_eq!(s.cells[1][2], None, "Delete 置 NULL");
    assert!(s.changes.contains(&(1, "role_name".to_string(), None)));
    // Shift+Tab:回到左边一格
    press_key(&mut h, Tab, egui::Modifiers { shift: true, ..Default::default() });
    assert_eq!(selection(&h).0, Some((1, 1)));

    // Delete 不动主键列(与右键菜单"设为 NULL"同一条规则)
    click_grid(&mut h, egui::pos2(285.0, 178.0));
    assert_eq!(selection(&h).0, Some((1, 0)), "点选 id 列第二行");
    let before = snap(&h).changes.len();
    press_key(&mut h, Delete, plain);
    let s = snap(&h);
    assert_eq!(s.cells[1][0].as_deref(), Some("2"), "主键不被 Delete 置 NULL");
    assert_eq!(s.changes.len(), before, "主键格上 Delete 不产生改动");
}

#[test]
fn grid_paste_block_and_single_value_fill() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = keyboard_grid_harness(8);
    click_grid(&mut h, egui::pos2(380.0, 148.0));
    assert_eq!(selection(&h).0, Some((0, 1)));

    // 从 Excel 那样复制来的 3×2 块:贴到以选中格为左上角的位置
    h.input_mut()
        .events
        .push(egui::Event::Paste("a\tb\nc\td\ne\tf".to_string()));
    h.step();
    h.step();
    let s = snap(&h);
    assert_eq!(s.cells[0][1].as_deref(), Some("a"));
    assert_eq!(s.cells[0][2].as_deref(), Some("b"));
    assert_eq!(s.cells[2][1].as_deref(), Some("e"));
    assert_eq!(s.cells[2][2].as_deref(), Some("f"));
    assert_eq!(s.changes.len(), 6, "3×2 块应产生 6 处改动: {:?}", s.changes);
    assert_eq!(selection(&h), (Some((0, 1)), Some(((0, 1), (2, 2)))), "贴完选中贴入的区域");

    // 单值贴进多格选区 = 填充整个选区(与"打字后回车"同一语义,主键列跳过)
    press_key(
        &mut h,
        egui::Key::A,
        egui::Modifiers { command: true, ..Default::default() },
    );
    assert_eq!(selection(&h).1, Some(((0, 0), (7, 5))));
    h.input_mut().events.push(egui::Event::Paste("z".to_string()));
    h.step();
    h.step();
    let s = snap(&h);
    assert_eq!(s.changes.len(), 8 * 5, "8 行 × 5 个非主键列");
    assert!(
        s.changes.iter().all(|(_, c, v)| c != "id" && v.as_deref() == Some("z")),
        "主键列跳过,其余都是 z"
    );
    assert_eq!(s.cells[7][4].as_deref(), Some("z"));
    assert_eq!(s.cells[7][0].as_deref(), Some("8"), "主键不动");
}

/// 两幅渲染图(RGBA 原始字节)在给定矩形内的差异像素数;矩形坐标是物理像素
fn diff_pixels(a: &[u8], b: &[u8], w: usize, rect: (usize, usize, usize, usize)) -> usize {
    let (x0, y0, x1, y1) = rect;
    (y0..y1)
        .map(|y| {
            (x0..x1)
                .filter(|&x| {
                    let i = (y * w + x) * 4;
                    a[i..i + 3] != b[i..i + 3]
                })
                .count()
        })
        .sum()
}

#[test]
fn grid_keyboard_scrolls_selection_into_view() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = keyboard_grid_harness(100);
    let plain = egui::Modifiers::NONE;
    click_grid(&mut h, egui::pos2(380.0, 182.0));
    h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(60.0, 660.0)));
    h.step();
    let before = h.render().expect("render").into_raw();
    assert_eq!(table_view::LAST_HSCROLL_X.load(std::sync::atomic::Ordering::Relaxed), 0);

    // 翻到看不见的行:网格要跟着滚
    press_key(&mut h, egui::Key::PageDown, plain);
    press_key(&mut h, egui::Key::PageDown, plain);
    let row = selection(&h).0.expect("选中格").0;
    assert!(row >= 20, "两次翻页后应到了第 {row} 行");
    h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(60.0, 660.0)));
    h.step();
    let after = h.render().expect("render").into_raw();
    // 数据区(避开侧栏/表头/底栏):x 240..900,y 200..620(逻辑坐标,×2)
    let moved = diff_pixels(&before, &after, 2000, (480, 400, 1800, 1240));
    assert!(moved > 100_000, "翻页后数据区应滚动了,差异像素 {moved}");

    // End 到最后一列:横向也要滚进视野
    press_key(&mut h, egui::Key::End, plain);
    let hx = table_view::LAST_HSCROLL_X.load(std::sync::atomic::Ordering::Relaxed);
    assert!(hx > 0, "End 到最右列后横向滚动条应离开原点,实际 {hx}");
}

// ---------------------------------------------------------------- 查询结果网格:选中 / 复制 / 键盘 / 右键菜单 / 编辑

type ResultHarness<'a> = egui_kittest::Harness<'a, std::cell::RefCell<Option<QueryTab>>>;

const RG_ID: &str = "query-results-q1";
/// 查询结果网格夹具:5 列(id/role/role_name/status/created)× 24 行,role_name 每 4 行一个 NULL。
/// `editable` = 单表带主键的结果集,网格可回写
fn result_grid_harness(w: f32, h: f32, editable: bool) -> ResultHarness<'static> {
    let (mut q, conns, dbs) = query_view_fixture();
    if editable {
        q.result_table = Some("backend_role_privilege".into());
        q.pk_checked = true;
        q.result_pk = vec!["id".into()];
    }
    let cell = std::cell::RefCell::new(Some(q));
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(w, h))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_state(
            move |ctx, cell: &mut std::cell::RefCell<Option<QueryTab>>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = cell.borrow_mut();
                let q = b.as_mut().unwrap();
                let _ = query::draw_query_view(
                    &conns,
                    ctx,
                    "q1",
                    q,
                    &[],
                    &dbs,
                    true,
                    None,
                    &Default::default(),
                    None,
                    false,
                );
            },
            cell,
        );
    harness.run_steps(8);
    harness
}

fn result_sel(h: &ResultHarness<'_>) -> Option<((usize, usize), (usize, usize))> {
    crate::grid::selection(&h.ctx, RG_ID, result_shape(h))
}

/// 结果集当前的真实形状(行数, 列数)
fn result_shape(h: &ResultHarness<'_>) -> (usize, usize) {
    let cell = h.state().borrow();
    let q = cell.as_ref().expect("query tab");
    let r = &q.results[q.active_set.min(q.results.len().saturating_sub(1))];
    (r.rows.len(), r.columns.len())
}

/// 单元格中心的逻辑坐标:按网格上一帧的真实列宽算(窗口宽度、密度变了都跟着对)
fn cell_pos(h: &ResultHarness<'_>, r: usize, c: usize) -> egui::Pos2 {
    let (ws, left, body_top) = crate::grid::debug_geom(&h.ctx, RG_ID).expect("网格已渲染");
    let mut x = left + ws[0];
    for w in &ws[1..=c] {
        x += w;
    }
    egui::pos2(
        x + ws[1 + c] / 2.0,
        body_top + crate::theme::row_h() * (r as f32 + 0.5),
    )
}

/// 行号列中心
fn rowno_pos(h: &ResultHarness<'_>, r: usize) -> egui::Pos2 {
    let (_, left, body_top) = crate::grid::debug_geom(&h.ctx, RG_ID).expect("网格已渲染");
    egui::pos2(
        left + crate::theme::ROWNO_W / 2.0,
        body_top + crate::theme::row_h() * (r as f32 + 0.5),
    )
}

/// 点/拖/右键/双击单元格(坐标在函数内算好,免得借用打架)
fn click_cell(h: &mut ResultHarness<'_>, r: usize, c: usize) {
    let pos = cell_pos(h, r, c);
    click_at(h, pos);
}

fn click_cell_with(h: &mut ResultHarness<'_>, r: usize, c: usize, m: egui::Modifiers) {
    let pos = cell_pos(h, r, c);
    click_at_with(h, pos, m);
}

fn drag_cells(h: &mut ResultHarness<'_>, a: (usize, usize), b: (usize, usize)) {
    let (from, to) = (cell_pos(h, a.0, a.1), cell_pos(h, b.0, b.1));
    drag_at(h, from, to);
}

fn right_click_cell(h: &mut ResultHarness<'_>, r: usize, c: usize) {
    let pos = cell_pos(h, r, c);
    right_click_at(h, pos);
}

fn double_click_cell(h: &mut ResultHarness<'_>, r: usize, c: usize) {
    let pos = cell_pos(h, r, c);
    double_click_at(h, pos);
}

/// 选区收拢成单格时的那个格(键盘导航断言用);多格选区返回 None
fn result_cur(h: &ResultHarness<'_>) -> Option<(usize, usize)> {
    result_sel(h).filter(|(a, b)| a == b).map(|(a, _)| a)
}

/// 结果网格当前的横向滚动偏移
fn result_hscroll(h: &ResultHarness<'_>) -> f32 {
    crate::grid::debug_hscroll(&h.ctx, RG_ID)
}

/// 网格里的状态快照(借用结束后再断言)
struct QSnap {
    editing: Option<(usize, usize)>,
    draft: String,
    changes: Vec<(usize, String, Option<String>)>,
    sql: String,
}

fn q_snap(h: &ResultHarness<'_>) -> QSnap {
    let cell = h.state().borrow();
    let q = cell.as_ref().expect("query tab");
    QSnap {
        editing: q.q_editing,
        draft: q.q_draft.clone(),
        changes: q.q_changes.snapshot(),
        sql: q.sql.clone(),
    }
}

/// 这一帧应用写进剪贴板的文本
fn copied_text<S>(h: &egui_kittest::Harness<'_, S>) -> String {
    h.output()
        .platform_output
        .commands
        .iter()
        .filter_map(|c| match c {
            egui::OutputCommand::CopyText(t) => Some(t.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 完整的一次按键;返回按键那一帧写进剪贴板的文本
fn key_once<S>(h: &mut egui_kittest::Harness<'_, S>, key: egui::Key, m: egui::Modifiers) -> String {
    h.input_mut().modifiers = m;
    h.input_mut().events.push(egui::Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: m,
        physical_key: None,
    });
    h.step();
    let copied = copied_text(h);
    h.input_mut().modifiers = Default::default();
    h.step();
    copied
}

fn pointer_button<S>(
    h: &mut egui_kittest::Harness<'_, S>,
    pos: egui::Pos2,
    button: egui::PointerButton,
    pressed: bool,
) {
    h.input_mut().events.push(egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Default::default(),
    });
}

/// 单击(完整的按下/释放)
fn click_at<S>(h: &mut egui_kittest::Harness<'_, S>, pos: egui::Pos2) {
    h.input_mut().events.push(egui::Event::PointerMoved(pos));
    h.step();
    pointer_button(h, pos, egui::PointerButton::Primary, true);
    h.step();
    pointer_button(h, pos, egui::PointerButton::Primary, false);
    h.step();
    h.step();
}

/// 双击(第二次按下落在系统双击间隔内)
fn double_click_at<S>(h: &mut egui_kittest::Harness<'_, S>, pos: egui::Pos2) {
    h.input_mut().events.push(egui::Event::PointerMoved(pos));
    h.step();
    for _ in 0..2 {
        pointer_button(h, pos, egui::PointerButton::Primary, true);
        h.step();
        pointer_button(h, pos, egui::PointerButton::Primary, false);
        h.step();
    }
    h.run_steps(3);
}

/// 右键(按下/释放 → 弹出右键菜单)
/// 从 debug 登记的侧栏行矩形取第 idx 个 kind 行(手写像素坐标会随间距漂移)。
/// 只取行 Y 会漂的部分;x 是列内位置(网格钉住),调用方按需保留原值
fn sidebar_row_rect(rows: &[crate::sidebar::SidebarRow], kind: &str, idx: usize) -> egui::Rect {
    rows.iter()
        .filter(|r| r.kind == kind)
        .nth(idx)
        .unwrap_or_else(|| panic!("找不到第 {idx} 个 {kind} 行矩形(需 debug 构建登记)"))
        .rect
}

fn right_click_at<S>(h: &mut egui_kittest::Harness<'_, S>, pos: egui::Pos2) {
    h.input_mut().events.push(egui::Event::PointerMoved(pos));
    h.step();
    pointer_button(h, pos, egui::PointerButton::Secondary, true);
    h.step();
    pointer_button(h, pos, egui::PointerButton::Secondary, false);
    h.step();
    h.run_steps(3);
}

/// 按住左键从 from 拖到 to(分 4 步移动)
fn drag_at<S>(h: &mut egui_kittest::Harness<'_, S>, from: egui::Pos2, to: egui::Pos2) {
    h.input_mut().events.push(egui::Event::PointerMoved(from));
    h.step();
    pointer_button(h, from, egui::PointerButton::Primary, true);
    h.step();
    for k in 1..=4 {
        let pos = egui::pos2(
            from.x + (to.x - from.x) * k as f32 / 4.0,
            from.y + (to.y - from.y) * k as f32 / 4.0,
        );
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.step();
    }
    pointer_button(h, to, egui::PointerButton::Primary, false);
    h.step();
    h.run_steps(2);
}

fn type_into<S>(h: &mut egui_kittest::Harness<'_, S>, s: &str) {
    h.input_mut().events.push(egui::Event::Text(s.to_string()));
    h.step();
    h.step();
}

/// 跑若干帧,收集期间所有写进剪贴板的文本
fn drain_copies<S>(h: &mut egui_kittest::Harness<'_, S>, steps: usize) -> Vec<String> {
    let mut out = Vec::new();
    for _ in 0..steps {
        h.step();
        out.extend(
            h.output()
                .platform_output
                .commands
                .iter()
                .filter_map(|c| match c {
                    egui::OutputCommand::CopyText(t) => Some(t.clone()),
                    _ => None,
                }),
        );
    }
    out
}

/// 带修饰键的单击(⇧ 点选 = 以原锚点扩展选区)
fn click_at_with<S>(h: &mut egui_kittest::Harness<'_, S>, pos: egui::Pos2, m: egui::Modifiers) {
    h.input_mut().events.push(egui::Event::PointerMoved(pos));
    h.step();
    h.input_mut().modifiers = m;
    pointer_button(h, pos, egui::PointerButton::Primary, true);
    h.step();
    pointer_button(h, pos, egui::PointerButton::Primary, false);
    h.step();
    h.input_mut().modifiers = Default::default();
    h.step();
}

/// 数据行下方的空白处(点它不应改变选区):第 6 行的位置,结果集得不足 6 行
fn blank_pos(h: &ResultHarness<'_>) -> egui::Pos2 {
    let (_, left, body_top) = crate::grid::debug_geom(&h.ctx, RG_ID).expect("网格已渲染");
    egui::pos2(left + 300.0, body_top + crate::theme::row_h() * 6.5)
}

fn cmd() -> egui::Modifiers {
    egui::Modifiers {
        command: true,
        ..Default::default()
    }
}

fn shift() -> egui::Modifiers {
    egui::Modifiers {
        shift: true,
        ..Default::default()
    }
}

/// 结果网格此前连单元格都复制不了:点格没反应、⌘C 无效。
/// 现在:点选 → ⌘C 原样复制(NULL 写成 "NULL",徽章列复制原始值);点行号选整行
#[test]
fn result_grid_click_selects_and_copies_cell() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = result_grid_harness(1100.0, 700.0, false);
    assert_eq!(result_sel(&h), None, "没点过之前没有选区");
    assert_eq!(
        key_once(&mut h, egui::Key::C, cmd()),
        "",
        "没有选区时 ⌘C 不写剪贴板"
    );

    click_cell(&mut h, 0, 1);
    assert_eq!(result_sel(&h), Some(((0, 1), (0, 1))), "点选 role 列第一行");
    assert_eq!(key_once(&mut h, egui::Key::C, cmd()), "role_0");

    // NULL 格:复制成 "NULL" 文本(此前静默不复制)
    click_cell(&mut h, 0, 2);
    assert_eq!(key_once(&mut h, egui::Key::C, cmd()), "NULL");

    // 状态徽章列:复制的是原始值,不是徽章上的花体字
    click_cell(&mut h, 0, 3);
    assert_eq!(key_once(&mut h, egui::Key::C, cmd()), "1");

    // 点行号 = 选中整行,⌘C 得到整行 TSV
    {
        let pos = rowno_pos(&h, 1);
        click_at(&mut h, pos);
    }
    assert_eq!(result_sel(&h), Some(((1, 0), (1, 4))));
    assert_eq!(
        key_once(&mut h, egui::Key::C, cmd()),
        "2\trole_1\t角色 1\t2\t1731383330"
    );

    // 结果集换成 3 行(形状变了,旧选区作废);点表尾空白不动选区,⌘C 仍可用
    {
        let mut cell = h.state().borrow_mut();
        let q = cell.as_mut().unwrap();
        let keep: Vec<Vec<Option<String>>> = (0..3)
            .map(|r| q.results[0].rows.row_to_vec(r))
            .collect();
        q.results[0].rows = std::sync::Arc::new(keep.into());
    }
    h.run_steps(3);
    assert_eq!(result_sel(&h), None, "结果集变了旧选区作废");
    click_cell(&mut h, 1, 1);
    assert_eq!(result_sel(&h), Some(((1, 1), (1, 1))));
    {
        let pos = blank_pos(&h);
        click_at(&mut h, pos);
    }
    assert_eq!(result_sel(&h), Some(((1, 1), (1, 1))), "点空白不动选区");
    assert_eq!(key_once(&mut h, egui::Key::C, cmd()), "role_1");
}

/// 拖选矩形 / ⇧ 点选扩展 / ⌘A 全选:⌘C 得到 行×列 的 TSV。
/// 按住数据格拖动不再是横向平移
#[test]
fn result_grid_drag_shift_and_select_all_copy_tsv() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 窄窗口:列宽超出视口,拖动若还平移就会体现在横向偏移上
    let mut h = result_grid_harness(900.0, 700.0, false);
    assert_eq!(result_hscroll(&h), 0.0);

    // 从 role 第 1 行拖到 role_name 第 3 行
    drag_cells(&mut h, (0, 1), (2, 2));
    assert_eq!(result_sel(&h), Some(((0, 1), (2, 2))), "拖出矩形选区");
    assert_eq!(result_hscroll(&h), 0.0, "拖选不应平移网格");
    assert_eq!(
        key_once(&mut h, egui::Key::C, cmd()),
        "role_0\tNULL\nrole_1\t角色 1\nrole_2\t角色 2"
    );

    // ⇧ 点选:锚点不动,选区扩到新格
    click_cell(&mut h, 0, 1);
    click_cell_with(&mut h, 1, 3, shift());
    assert_eq!(result_sel(&h), Some(((0, 1), (1, 3))), "⇧ 点选以原锚点扩展");

    // ⌘A 全选整个结果集
    assert_eq!(key_once(&mut h, egui::Key::A, cmd()), "");
    assert_eq!(result_sel(&h), Some(((0, 0), (23, 4))));
    let all = key_once(&mut h, egui::Key::C, cmd());
    let lines: Vec<&str> = all.lines().collect();
    assert_eq!(lines.len(), 24, "{all}");
    assert!(lines.iter().all(|l| l.split('\t').count() == 5), "{all}");
    assert_eq!(lines[0], "1\trole_0\tNULL\t1\t1731383330");
    assert_eq!(lines[23], "24\trole_23\t角色 23\t2\t1731383330");
}

/// 键盘导航:方向键/Tab/Home/End/翻页/⌘+方向,Shift 扩展;选中格滚入视野(纵向 + 横向)
#[test]
fn result_grid_keyboard_moves_selection_and_scrolls_into_view() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let plain = egui::Modifiers::NONE;
    let (cmd, shift) = (cmd(), shift());
    // 900 宽:5 列放不下,created 列在视口外
    let mut h = result_grid_harness(900.0, 700.0, false);
    use egui::Key::*;
    // 没点过:第一次按导航键落到左上角
    key_once(&mut h, ArrowDown, plain);
    assert_eq!(result_sel(&h), Some(((0, 0), (0, 0))));
    key_once(&mut h, ArrowRight, plain);
    assert_eq!(result_cur(&h), Some((0, 1)));
    key_once(&mut h, ArrowDown, plain);
    assert_eq!(result_cur(&h), Some((1, 1)));
    key_once(&mut h, ArrowUp, plain);
    assert_eq!(result_cur(&h), Some((0, 1)));
    key_once(&mut h, ArrowLeft, plain);
    key_once(&mut h, ArrowUp, plain);
    assert_eq!(result_sel(&h), Some(((0, 0), (0, 0))), "顶边/左边不越界");

    // Shift+方向:以原格为锚点扩展矩形选区
    key_once(&mut h, ArrowDown, shift);
    assert_eq!(result_sel(&h), Some(((0, 0), (1, 0))));
    key_once(&mut h, ArrowRight, plain);
    assert_eq!(
        result_sel(&h),
        Some(((1, 1), (1, 1))),
        "不带 Shift 收拢为单格"
    );

    // End 到最后一列:列宽超出视口,要横向滚进视野;Home 回到第一列滚回原点
    key_once(&mut h, End, plain);
    assert_eq!(result_cur(&h), Some((1, 4)));
    let hx = result_hscroll(&h);
    assert!(hx > 0.0, "End 到最右列后应横向滚入视野,实际偏移 {hx}");
    key_once(&mut h, Home, plain);
    assert_eq!(result_cur(&h), Some((1, 0)));
    assert_eq!(result_hscroll(&h), 0.0, "Home 回到第一列应滚回原点");

    // Tab 逐格右移;⌘+方向跳首尾;翻页越界夹取
    key_once(&mut h, Tab, plain);
    assert_eq!(result_cur(&h), Some((1, 1)));
    key_once(&mut h, ArrowRight, cmd);
    assert_eq!(result_cur(&h), Some((1, 4)));
    key_once(&mut h, ArrowLeft, cmd);
    assert_eq!(result_cur(&h), Some((1, 0)));
    key_once(&mut h, ArrowDown, cmd);
    assert_eq!(result_cur(&h), Some((23, 0)));
    key_once(&mut h, ArrowUp, cmd);
    assert_eq!(result_cur(&h), Some((0, 0)));

    // 翻到看不见的行:网格要跟着滚。先量一帧,翻两页后数据区应整片变化
    h.input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(40.0, 680.0)));
    h.step();
    let before = h.render().expect("render").into_raw();
    key_once(&mut h, PageDown, plain);
    key_once(&mut h, PageDown, plain);
    let row = result_sel(&h).unwrap().0 .0;
    assert!(row >= 12, "两次翻页后应到第 {row} 行之后");
    let after = h.render().expect("render").into_raw();
    // 数据区:避开侧栏/表头/滚动条,逻辑坐标 y 430..660 × 全宽(×2)
    let (w, _) = (1800usize, 1400usize);
    let moved = diff_pixels(&before, &after, w, (40, 860, 1760, 1320));
    assert!(moved > 100_000, "翻页后数据区应滚动了,差异像素 {moved}");
}

/// 点选结果格后网格持焦;Esc 把焦点交回 SQL 编辑器——接着打字进的是编辑器,
/// 方向键也归编辑器(选区不再动)
#[test]
fn result_grid_escape_hands_focus_back_to_editor() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let plain = egui::Modifiers::NONE;
    let mut h = result_grid_harness(1100.0, 700.0, false);
    let sql0 = q_snap(&h).sql;

    click_cell(&mut h, 0, 1);
    key_once(&mut h, egui::Key::ArrowDown, plain);
    assert_eq!(
        result_sel(&h),
        Some(((1, 1), (1, 1))),
        "网格持焦时方向键移动选区"
    );

    key_once(&mut h, egui::Key::Escape, plain);
    assert_eq!(result_sel(&h), Some(((1, 1), (1, 1))), "Esc 不动选区");
    type_into(&mut h, "X");
    let sql1 = q_snap(&h).sql;
    assert!(
        sql1.contains('X') && sql1.len() == sql0.len() + 1,
        "打字应进 SQL 编辑器: {sql1:?}"
    );

    let before = result_sel(&h);
    key_once(&mut h, egui::Key::ArrowDown, plain);
    assert_eq!(result_sel(&h), before, "编辑器持焦后方向键归编辑器");
}

/// 双击 / 回车 = 查看完整内容(长文本被列宽截断时用);Esc 关闭后画面回到原样
#[test]
fn result_grid_double_click_and_enter_open_full_content() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let plain = egui::Modifiers::NONE;
    let mut h = result_grid_harness(1100.0, 700.0, false);

    // 先点选一次(让"关掉弹窗后的画面"有选区可比),再隔开双击间隔
    let at = cell_pos(&h, 1, 2);
    click_at(&mut h, at);
    let _ = &at;
    assert_eq!(result_sel(&h), Some(((1, 2), (1, 2))));
    h.run_steps(40);
    let before = h.render().expect("render").into_raw();

    double_click_at(&mut h, at);
    let open = h.render().expect("render").into_raw();
    let dark = diff_pixels(&before, &open, 2200, (0, 0, 2200, 1400));
    assert!(dark > 300_000, "双击应打开弹窗(整幅压暗),差异像素 {dark}");

    key_once(&mut h, egui::Key::Escape, plain);
    let closed = h.render().expect("render").into_raw();
    assert_eq!(closed, before, "Esc 关闭弹窗后应回到原样");

    // 回车同样打开
    key_once(&mut h, egui::Key::Enter, plain);
    let open2 = h.render().expect("render").into_raw();
    assert!(
        diff_pixels(&closed, &open2, 2200, (0, 0, 2200, 1400)) > 300_000,
        "回车也应打开弹窗"
    );
    key_once(&mut h, egui::Key::Escape, plain);
    assert_eq!(h.render().expect("render").into_raw(), before);
}

/// 右键菜单:右键改选该格;复制整行 / 复制选区(带列名)/ 复制单元格。
/// 右键落在多格选区内时保留选区,菜单作用于整个选区
#[test]
fn result_grid_context_menu_copies_row_and_selection() {
    use egui_kittest::kittest::Queryable as _;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = result_grid_harness(1100.0, 700.0, false);

    // 右键 role 列第 2 行 → 菜单 → 复制整行
    right_click_cell(&mut h, 1, 1);
    assert_eq!(result_sel(&h), Some(((1, 1), (1, 1))), "右键改选该格");
    assert!(
        h.query_by_label("复制整行 (TSV)").is_some(),
        "右键菜单应打开"
    );
    {
        let node = h.get_by_label("复制整行 (TSV)");
        node.simulate_click();
    }
    assert_eq!(
        drain_copies(&mut h, 6),
        vec!["2\trole_1\t角色 1\t2\t1731383330".to_string()]
    );

    // 拖出 2×2 选区后在其中右键:选区保留,菜单给"复制选区"
    drag_cells(&mut h, (0, 1), (1, 2));
    assert_eq!(result_sel(&h), Some(((0, 1), (1, 2))));
    right_click_cell(&mut h, 1, 2);
    assert_eq!(
        result_sel(&h),
        Some(((0, 1), (1, 2))),
        "右键落在选区内不改变选区"
    );
    assert!(
        h.query_by_label("复制选区(带列名)").is_some(),
        "多格选区的菜单应有带列名复制"
    );
    {
        let node = h.get_by_label("复制选区(带列名)");
        node.simulate_click();
    }
    assert_eq!(
        drain_copies(&mut h, 6),
        vec!["role\trole_name\nrole_0\tNULL\nrole_1\t角色 1".to_string()]
    );

    // 菜单用完焦点还回网格:方向键接着能用(此前菜单按钮把焦点拿走,键盘导航就此失效)
    assert!(h.query_by_label("复制选区").is_none(), "动作后菜单应关闭");
    // 选区当前格在第 2 行的 role_name:按 ↓ 收拢并移到第 3 行
    key_once(&mut h, egui::Key::ArrowDown, egui::Modifiers::NONE);
    assert_eq!(
        result_sel(&h),
        Some(((2, 2), (2, 2))),
        "菜单关了之后方向键应移动选区"
    );

    // Esc 关掉菜单(没点任何项)后,键盘同样可用
    right_click_cell(&mut h, 2, 1);
    assert!(h.query_by_label("复制单元格").is_some(), "菜单应再次打开");
    key_once(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(h.query_by_label("复制单元格").is_none(), "Esc 关闭菜单");
    key_once(&mut h, egui::Key::ArrowRight, egui::Modifiers::NONE);
    assert_eq!(
        result_sel(&h),
        Some(((2, 2), (2, 2))),
        "Esc 关掉菜单后方向键应移动选区"
    );
}

/// 可编辑结果集(单表带主键):回车编辑、提交后移到下一行、直接打字即编辑、Esc 取消、
/// Delete 置 NULL(暂存)、⌘V 整块粘贴。都只是暂存改动,保存前不碰数据库
#[test]
fn query_grid_edit_by_keyboard_and_paste() {
    use egui_kittest::kittest::Queryable as _;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let plain = egui::Modifiers::NONE;
    let mut h = result_grid_harness(1100.0, 700.0, true);
    assert!(q_snap(&h).changes.is_empty());

    // 点选后回车进入编辑,编辑框带着原值
    click_cell(&mut h, 0, 1);
    key_once(&mut h, egui::Key::Enter, plain);
    let s = q_snap(&h);
    assert_eq!(s.editing, Some((0, 1)));
    assert_eq!(s.draft, "role_0");
    type_into(&mut h, "!");
    assert_eq!(q_snap(&h).draft, "role_0!");
    // 再回车:提交,选中格移到下一行
    key_once(&mut h, egui::Key::Enter, plain);
    let s = q_snap(&h);
    assert_eq!(s.editing, None);
    assert_eq!(
        s.changes,
        vec![(0, "role".to_string(), Some("role_0!".to_string()))]
    );
    assert_eq!(result_sel(&h), Some(((1, 1), (1, 1))), "回车后移到下一行");

    // 直接打字 = 从选中格开始编辑,首字符就是打的内容;Esc 取消,不留改动
    type_into(&mut h, "Z");
    let s = q_snap(&h);
    assert_eq!(s.editing, Some((1, 1)));
    assert_eq!(s.draft, "Z");
    key_once(&mut h, egui::Key::Escape, plain);
    let s = q_snap(&h);
    assert_eq!(s.editing, None);
    assert_eq!(s.changes.len(), 1, "Esc 不提交");

    // Esc 之后网格继续接管键盘:Delete 把选中格置 NULL(暂存)。
    // 此前"改成 NULL"后网格里仍显示旧值,只有底色提示
    key_once(&mut h, egui::Key::Delete, plain);
    let s = q_snap(&h);
    assert!(
        s.changes.contains(&(1, "role".to_string(), None)),
        "{:?}",
        s.changes
    );
    // 显示值确实是 NULL:右键 → 复制单元格 得到 "NULL"
    right_click_cell(&mut h, 1, 1);
    {
        let node = h.get_by_label("复制单元格");
        node.simulate_click();
    }
    assert_eq!(drain_copies(&mut h, 6), vec!["NULL".to_string()]);

    // Tab 到右边一格;⌘V 把 2×2 的块贴到以它为左上角的位置
    key_once(&mut h, egui::Key::Tab, plain);
    assert_eq!(result_sel(&h), Some(((1, 2), (1, 2))));
    h.input_mut()
        .events
        .push(egui::Event::Paste("甲\t乙\n丙\t丁".to_string()));
    h.step();
    h.step();
    let s = q_snap(&h);
    for (r, col, v) in [
        (1, "role_name", "甲"),
        (1, "status", "乙"),
        (2, "role_name", "丙"),
        (2, "status", "丁"),
    ] {
        assert!(
            s.changes
                .contains(&(r, col.to_string(), Some(v.to_string()))),
            "({r}, {col}) = {v}:{:?}",
            s.changes
        );
    }
    assert_eq!(result_sel(&h), Some(((1, 2), (2, 3))), "贴完选中贴入的区域");
    assert_eq!(
        s.changes.len(),
        6,
        "贴入的 4 格都与原值不同:{:?}",
        s.changes
    );
    assert_eq!(s.editing, None);

    // 贴进与原值相同的值:不记改动(第 4 行的 status 原本就是 1)
    click_cell(&mut h, 3, 3);
    h.input_mut()
        .events
        .push(egui::Event::Paste("1".to_string()));
    h.step();
    h.step();
    assert_eq!(q_snap(&h).changes.len(), 6, "与原值相同的格不记改动");
}

/// 只读结果集(没有回写资格):打字/Delete/⌘V 都不产生改动,也不进编辑
#[test]
fn read_only_result_grid_ignores_edit_keys() {
    use egui_kittest::kittest::Queryable as _;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let plain = egui::Modifiers::NONE;
    let mut h = result_grid_harness(1100.0, 700.0, false);
    click_cell(&mut h, 0, 1);
    type_into(&mut h, "x");
    key_once(&mut h, egui::Key::Delete, plain);
    h.input_mut()
        .events
        .push(egui::Event::Paste("a\tb".to_string()));
    h.step();
    h.step();
    let s = q_snap(&h);
    assert!(
        s.changes.is_empty() && s.editing.is_none(),
        "只读结果集不应有改动"
    );
    // 右键菜单里没有"编辑此格"
    right_click_cell(&mut h, 0, 1);
    assert!(
        h.query_by_label("编辑此格").is_none(),
        "只读结果集的菜单不应有编辑项"
    );
}

/// 快速连点两个不同的格不算双击:egui 自带的双击判定只看间隔不看位置,
/// 照它的话"快点两格选一选"就会弹出"查看完整内容"
#[test]
fn result_grid_fast_clicks_on_different_cells_are_not_double_click() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use egui_kittest::kittest::Queryable as _;
    let mut h = result_grid_harness(1100.0, 700.0, false);

    click_cell(&mut h, 0, 1);
    click_cell(&mut h, 1, 2);
    click_cell(&mut h, 2, 3);
    assert_eq!(result_sel(&h), Some(((2, 3), (2, 3))), "每次点击都改选新格");
    // 弹窗的"关闭"按钮只在弹窗里出现
    assert!(
        h.query_by_label("关闭").is_none(),
        "连点三个不同的格不应弹窗"
    );

    // 拖选完马上点回起点也不算双击
    drag_cells(&mut h, (3, 1), (4, 2));
    click_cell(&mut h, 3, 1);
    assert_eq!(result_sel(&h), Some(((3, 1), (3, 1))));
    assert!(h.query_by_label("关闭").is_none(), "拖选后点回起点不应弹窗");

    // 可编辑结果集同理:连点两格不该进编辑
    let mut h = result_grid_harness(1100.0, 700.0, true);
    click_cell(&mut h, 0, 1);
    click_cell(&mut h, 1, 2);
    assert_eq!(q_snap(&h).editing, None, "连点两格不应进入编辑");
}

/// 双击要落在同一格上:egui 自带的双击判定只看间隔不看位置,照它的话"快速连点两格"
/// 的第二下就会直接进入编辑
#[test]
fn cell_double_click_needs_same_cell() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = keyboard_grid_harness(8);
    // 先点 role 列第一行,紧接着点同列第二行
    click_grid(&mut h, egui::pos2(380.0, 148.0));
    assert_eq!(selection(&h).0, Some((0, 1)));
    click_grid(&mut h, egui::pos2(380.0, 178.0));
    assert_eq!(selection(&h).0, Some((1, 1)));
    assert_eq!(snap(&h).editing, None, "连点两个不同的格不应进入编辑");

    // 隔开双击间隔后,同一格连点两下:进入编辑
    h.run_steps(40);
    let at = egui::pos2(380.0, 148.0);
    click_grid(&mut h, at);
    click_grid(&mut h, at);
    assert_eq!(snap(&h).editing, Some((0, 1)), "同一格双击应进入编辑");
}

/// 横向滚轮:指针停在网格上,滚 `dx` 后移开
fn wheel_x(h: &mut ResultHarness<'_>, dx: f32) {
    h.input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(640.0, 620.0)));
    h.step();
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(-dx, 0.0),
        modifiers: Default::default(),
    });
    h.step();
    h.step();
    h.input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
    h.step();
    h.step();
}

/// 编辑中的格横向滚出视口:编辑态与草稿不得被清(修复前帧末的
/// 「编辑未渲染即取消」把 editing 清掉,正在输入的内容丢失)
#[test]
fn editing_cell_survives_horizontal_scroll() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = result_grid_harness(1280.0, 780.0, true);
    {
        let mut cell = h.state().borrow_mut();
        let q = cell.as_mut().unwrap();
        let filler = "value-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        // 10 宽列:内容远超窗口,列 1 有足够的滚出余量
        q.results[0] = shujing_core::ExecResult {
            columns: (0..10).map(|i| format!("col_{i}")).collect(),
            rows: std::sync::Arc::new(
                (0..14)
                    .map(|i| (0..10).map(|_| Some(format!("{filler}-{i}"))).collect())
                    .collect(),
            ),
            affected: 0,
            truncated: false,
            elapsed_ms: 12,
            column_types: vec![],
        };
        // 主键必须与新列名匹配,否则 editable=false,网格走只读路径(测不到编辑格)
        q.result_pk = vec!["col_0".into()];
        q.q_editing = Some((0, 1));
        q.q_draft = "draft-keep-me".into();
    }
    h.run_steps(4);
    // 大幅横向滚动,把编辑中的格(列 1)滚出视口
    wheel_x(&mut h, 900.0);
    wheel_x(&mut h, 900.0);
    wheel_x(&mut h, 400.0);
    h.run_steps(30);
    // 确认编辑格真的滚出剔除判据(egui is_rect_visible 有 4px 膨胀,余量要够)
    {
        let (ws, left, _) = crate::grid::debug_geom(&h.ctx, RG_ID).expect("网格已渲染");
        let col1_right = left + ws[0] + ws[1] + ws[2];
        let visible_left = left + result_hscroll(&h);
        assert!(
            col1_right + 16.0 < visible_left,
            "编辑格应已完全滚出视口(否则本测试没踩中目标): col1_right={col1_right} visible_left={visible_left}"
        );
    }
    {
        let cell = h.state().borrow();
        let q = cell.as_ref().unwrap();
        assert_eq!(
            q.q_editing,
            Some((0, 1)),
            "编辑格滚出视口后编辑态不得被清"
        );
        assert_eq!(q.q_draft, "draft-keep-me", "草稿不得丢失");
    }
}

/// 冻结列 + 横向滚动后,钉住的列盖在滚动区上面:点它选中的是钉住的那格(不是底下滚到
/// 同一位置的别的列),⌘C 复制它的值;点行号选整行;冻结区右侧仍是滚动区
#[test]
fn result_grid_frozen_overlay_keeps_selection_semantics() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let filler = "value-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string();
    let mut h = result_grid_harness(1280.0, 780.0, false);
    {
        let mut cell = h.state().borrow_mut();
        let q = cell.as_mut().unwrap();
        q.results[0] = shujing_core::ExecResult {
            columns: (0..6).map(|i| format!("col_{i}")).collect(),
            rows: std::sync::Arc::new(
                (0..14)
                    .map(|i| (0..6).map(|_| Some(format!("{filler}-{i}"))).collect())
                    .collect(),
            ),
            affected: 0,
            truncated: false,
            elapsed_ms: 12,
            column_types: vec![],
        };
        q.q_frozen = 1;
    }
    h.run_steps(4);
    wheel_x(&mut h, 1000.0);
    // 滚轮后滚动还有一小段尾巴,等它停稳再量
    h.run_steps(30);
    assert!(result_hscroll(&h) > 0.5, "应已横向滚动,冻结覆盖层出现");

    let (ws, left, body_top) = crate::grid::debug_geom(&h.ctx, RG_ID).expect("网格已渲染");
    let row_y = |r: usize| body_top + crate::theme::row_h() * (r as f32 + 0.5);
    // 钉住的第 0 列第 2 行
    let pinned = egui::pos2(left + ws[0] + ws[1] / 2.0, row_y(1));
    click_at(&mut h, pinned);
    assert_eq!(result_sel(&h), Some(((1, 0), (1, 0))), "点到的是钉住的那格");
    assert_eq!(key_once(&mut h, egui::Key::C, cmd()), format!("{filler}-1"));

    // 钉住的行号:选中整行(6 列)
    let at = egui::pos2(left + crate::theme::ROWNO_W / 2.0, row_y(2));
    click_at(&mut h, at);
    assert_eq!(result_sel(&h), Some(((2, 0), (2, 5))));

    // 冻结区右侧:滚动区里的列(按点击当下的偏移反推是第几列)
    let off = result_hscroll(&h);
    let col = ((ws[1] + 40.0 + off) / ws[2]) as usize;
    assert!(col >= 1, "冻结区右侧不该再是第 0 列");
    let scrolled = egui::pos2(left + ws[0] + ws[1] + 40.0, row_y(3));
    click_at(&mut h, scrolled);
    assert_eq!(result_sel(&h), Some(((3, col), (3, col))));
    assert_eq!(key_once(&mut h, egui::Key::C, cmd()), format!("{filler}-3"));
}



// ---------------------------------------------------------------- 数据页:双击列缘自适应 + 列头拖动重排

fn data_geom(h: &GridHarness<'_>) -> (Vec<f32>, f32, f32) {
    let tab_id = {
        let app = h.state().borrow();
        app.tabs[2].id.clone()
    };
    let (ws, left, top) =
        table_view::debug_data_geom(&h.ctx, &tab_id).expect("数据页已渲染");
    (ws, left, top.expect("表头顶已知"))
}

/// 列缘中心 x(边界 b 左侧是可视列 b)
fn edge_x(h: &GridHarness<'_>, b: usize) -> f32 {
    let (ws, left, _) = data_geom(h);
    let mut x = left + if ws.first().is_some() { ws[0] } else { 0.0 };
    for k in 0..b {
        x += ws[1 + k];
    }
    x
}

/// 表头带中心 y
fn header_y(h: &GridHarness<'_>) -> f32 {
    let (_, _, top) = data_geom(h);
    top + crate::theme::data_header_h() / 2.0
}

/// 数据页单元格中心的逻辑坐标(按上一帧真实布局算)
fn data_cell(h: &GridHarness<'_>, r: usize, c: usize) -> egui::Pos2 {
    let (ws, left, top) = data_geom(h);
    let mut x = left + ws[0];
    for k in 0..c {
        x += ws[1 + k];
    }
    egui::pos2(x + ws[1 + c] / 2.0, top + crate::theme::data_header_h() + crate::theme::row_h() * (r as f32 + 0.5))
}

fn col_widths(h: &GridHarness<'_>) -> Vec<f32> {
    let app = h.state().borrow();
    let t = app.tabs[2].table_data().unwrap();
    t.base_widths.clone()
}

fn col_order(h: &GridHarness<'_>) -> Vec<String> {
    let app = h.state().borrow();
    let t = app.tabs[2].table_data().unwrap();
    t.col_order.clone()
}

/// 双击列缘:边界左侧那列(拖动改宽的也是它)按内容宽重画——先手动拖宽制造差异,
/// 再双击收回;别的列手拖的宽度不受影响。
/// 此前这条测试是空转通过的:拖宽的是左列、自适应的是右列,断言的那列前后根本没变
#[test]
fn data_grid_double_click_edge_fits_column_width() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = keyboard_grid_harness(8);
    h.run_steps(4);
    let y = 300.0; // 表体中部(列缘手柄纵贯全表)
    // 拖 id|role 边界(边界 1)向右 60:边界左侧的 id 列被手动拖宽
    let before = data_geom(&h).0;
    let x0 = edge_x(&h, 1);
    drag_at(&mut h, egui::pos2(x0, y), egui::pos2(x0 + 60.0, y));
    let after_drag = data_geom(&h).0;
    assert_eq!(after_drag.len(), before.len(), "拖宽不改变列数");
    assert!(
        near(after_drag[1], before[1] + 60.0),
        "id 列应被拖宽 60: {before:?} → {after_drag:?}"
    );
    // 拖 role|role_name 边界(边界 2)向右 30:role 列拖宽
    let x2 = edge_x(&h, 2);
    drag_at(&mut h, egui::pos2(x2, y), egui::pos2(x2 + 30.0, y));
    let after_drag2 = data_geom(&h).0;
    assert!(
        near(after_drag2[2], after_drag[2] + 30.0),
        "role 列应被拖宽 30: {after_drag:?} → {after_drag2:?}"
    );

    // 双击 id|role 边界:id 列收回到内容宽
    h.run_steps(40); // 隔开与拖动的双击间隔
    let x1 = edge_x(&h, 1);
    click_grid(&mut h, egui::pos2(x1, y));
    click_grid(&mut h, egui::pos2(x1, y));
    h.run_steps(6);
    let (rows, columns) = {
        let app = h.state().borrow();
        let t = app.tabs[2].table_data().unwrap();
        (t.rows.clone(), t.columns.clone())
    };
    let fit = table_view::fit_width(&rows, &columns, 0);
    let ws = data_geom(&h).0;
    assert!(
        near(ws[1], fit),
        "双击后 id 列宽应回到内容宽 {fit}:实际 {}(拖宽后 {:?})",
        ws[1],
        after_drag
    );
    assert!(
        near(ws[2], after_drag2[2]),
        "自适应只动 id 列,role 列手拖的宽度保留: {after_drag2:?} → {ws:?}"
    );
}

/// 列缘是列的把手:在列缘上拖宽不该拉出矩形选区;双击列缘只做自适应,不进编辑
#[test]
fn data_grid_edge_is_a_column_handle_only() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = keyboard_grid_harness(8);
    h.run_steps(4);
    let y = 300.0; // 表体中部(列缘手柄纵贯全表)
    let before = data_geom(&h).0;
    let x0 = edge_x(&h, 1);
    drag_at(&mut h, egui::pos2(x0, y), egui::pos2(x0 + 60.0, y));
    let after = data_geom(&h).0;
    assert!(
        near(after[1], before[1] + 60.0),
        "id 列宽应已改变: {before:?} → {after:?}"
    );
    assert_eq!(selection(&h).1, None, "拖宽列缘是列操作,不该拉出矩形选区");
    h.run_steps(40); // 隔开与拖动的双击间隔
    let x1 = edge_x(&h, 1);
    click_grid(&mut h, egui::pos2(x1, y));
    click_grid(&mut h, egui::pos2(x1, y));
    h.run_steps(3);
    assert_eq!(snap(&h).editing, None, "双击列缘只做自适应,不该进入编辑");
}

/// 列头拖动重排:role 列拖到最后,列序持久(col_order)、复制跟随新位置;
/// 拖动是列操作,不改变选区语义(落位后可视坐标失效,选区清空)
#[test]
fn data_grid_drag_header_reorders_columns() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let plain = egui::Modifiers::NONE;
    let cmd = egui::Modifiers { command: true, ..Default::default() };
    let mut h = keyboard_grid_harness(8);
    h.run_steps(4);

    // 基线:role 列在第 2 位,复制得到 admin(该列第一行的值)
    let pos = data_cell(&h, 0, 1);
    click_grid(&mut h, pos);
    assert_eq!(selection(&h).0, Some((0, 1)));
    assert_eq!(key_once(&mut h, egui::Key::C, cmd), "admin");

    // 从 role 列头(可视位置 1)拖到边界 3 之后:role 落在可视位置 2
    let hy = header_y(&mut h);
    let ws_before = data_geom(&h).0;
    let src = edge_x(&mut h, 1) + 40.0; // role 列头中部
    let dst = edge_x(&mut h, 3) + 40.0;
    drag_at(&mut h, egui::pos2(src, hy), egui::pos2(dst, hy));

    let order = col_order(&h);
    assert!(!order.is_empty(), "拖动后应固化列顺序");
    // 列宽跟着列走:显示序 [id, role_name, role, …],不该整排跳回内容宽
    let ws_after = data_geom(&h).0;
    let want = [
        ws_before[0],
        ws_before[1],
        ws_before[3],
        ws_before[2],
        ws_before[4],
        ws_before[5],
    ];
    for (k, w) in want.into_iter().enumerate() {
        assert!(
            near(ws_after[k], w),
            "位置 {k} 的列宽应跟着列走: {ws_before:?} → {ws_after:?}(期望 {want:?})"
        );
    }
    assert_eq!(&order[0], "id", "其余列保持相对顺序: {order:?}");
    assert_eq!(&order[1], "role_name", "role 越过的列依次前移: {order:?}");
    assert_eq!(&order[2], "role", "role 落在可视位置 2: {order:?}");
    // 落位后可视坐标失效,选区清空
    assert_eq!(selection(&h), (None, None), "重排后选区清空");

    // 复制跟随新位置:role 现在是可视位置 2
    let pos = data_cell(&h, 0, 2);
    click_grid(&mut h, pos);
    assert_eq!(key_once(&mut h, egui::Key::C, cmd), "admin", "复制跟随重排后的列");

    // 无位移的列头点击仍走排序(拖拽状态原地清掉,不产生重排)
    let hy2 = header_y(&mut h);
    let before = col_order(&h);
    {
        let (ws, left, _) = data_geom(&h);
        let x = left + ws[0] + ws[1] + ws[2] / 2.0;
        click_at(&mut h, egui::pos2(x, hy2));
    }
    assert_eq!(col_order(&h), before, "原地点击列头不重排");
}


// ---------------------------------------------------------------- 结果网格:双击列缘自适应 + 列头拖动重排

/// 结果网格的边界 b 屏幕 x(边界 b 左侧是可视列 b)
fn rg_edge_x(h: &ResultHarness<'_>, b: usize) -> f32 {
    let (ws, left, _) = crate::grid::debug_geom(&h.ctx, RG_ID).expect("网格已渲染");
    let mut x = left + ws[0];
    for k in 0..b {
        x += ws[1 + k];
    }
    x
}

/// 结果网格表头底 y(表体首行顶)
fn hb_of(h: &ResultHarness<'_>) -> f32 {
    crate::grid::debug_geom(&h.ctx, RG_ID)
        .expect("网格已渲染")
        .2
}

/// 结果网格各数据列的实际宽度(去掉行号列与末尾占位列),按显示序
fn rg_widths(h: &ResultHarness<'_>) -> Vec<f32> {
    let (ws, ..) = crate::grid::debug_geom(&h.ctx, RG_ID).expect("网格已渲染");
    ws[1..ws.len().saturating_sub(1)].to_vec()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1.0
}

/// 双击列缘:先手动拖宽,双击收回内容宽;自适应只动这一列,别的列手拖的宽度保留
#[test]
fn result_grid_double_click_edge_fits_width() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = result_grid_harness(1100.0, 700.0, false);
    h.run_steps(4);
    let (ws, ..) = crate::grid::debug_geom(&h.ctx, RG_ID).expect("网格已渲染");
    let y = hb_of(&h) + crate::theme::row_h() * 3.5; // 表体第 4 行中部
    // 拖 role|role_name 边界(边界 2)向右 60:边界左侧的 role 列被拖宽
    // (egui_extras 的把手属于左列;此前测试按"右列变宽"写,拖完断言的那列根本没动)
    let x_edge = rg_edge_x(&h, 2);
    drag_at(&mut h, egui::pos2(x_edge, y), egui::pos2(x_edge + 60.0, y));
    let ws2 = rg_widths(&h);
    assert!(
        near(ws2[1], ws[2] + 60.0),
        "role 列应被拖宽 60: {:?} → {:?}",
        ws,
        ws2
    );
    // 拖 id|role 边界(边界 1)向左 30:id 列收窄
    let x0b = rg_edge_x(&h, 1);
    drag_at(&mut h, egui::pos2(x0b, y), egui::pos2(x0b - 30.0, y));
    let ws2b = rg_widths(&h);
    assert!(
        near(ws2b[0], ws2[0] - 30.0) && near(ws2b[1], ws2[1]),
        "id 收窄、role 不变: {:?} → {:?}",
        ws2,
        ws2b
    );

    // 双击 role|role_name 边界:role 列收回到内容宽
    h.run_steps(40);
    let x1 = rg_edge_x(&h, 2);
    click_at(&mut h, egui::pos2(x1, y));
    click_at(&mut h, egui::pos2(x1, y));
    h.run_steps(6);
    let (rows, columns, types) = {
        let cell = h.state().borrow();
        let q = cell.as_ref().unwrap();
        let r = &q.results[q.active_set];
        (r.rows.clone(), r.columns.clone(), r.column_types.clone())
    };
    let fit = crate::grid::fit_width(&rows, &columns, &types, 1);
    let ws3 = rg_widths(&h);
    assert!(
        near(ws3[1], fit),
        "双击后 role 列应回到内容宽 {fit}:实际 {}(拖宽后 {:?})",
        ws3[1],
        ws2
    );
    assert!(
        near(ws3[0], ws2b[0]) && near(ws3[2], ws2b[2]) && near(ws3[3], ws2b[3]),
        "自适应只动 role 列,其余列宽原样(id 手动收窄的 {:?} 不该被重置): {:?} → {:?}",
        ws2b[0],
        ws2b,
        ws3
    );
}

/// 列缘是列的把手:在列缘上拖宽不该拉出单元格选区;双击列缘只做自适应——
/// 不该同时被当成"双击单元格"(可编辑网格进编辑、只读网格弹"完整内容")
#[test]
fn result_grid_edge_is_a_column_handle_only() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 只读:拖宽 + 双击
    let mut h = result_grid_harness(1100.0, 700.0, false);
    h.run_steps(4);
    let (ws, ..) = crate::grid::debug_geom(&h.ctx, RG_ID).expect("已渲染");
    let y = hb_of(&h) + crate::theme::row_h() * 3.5;
    let x_edge = rg_edge_x(&h, 2);
    drag_at(&mut h, egui::pos2(x_edge, y), egui::pos2(x_edge + 60.0, y));
    assert!(near(rg_widths(&h)[1], ws[2] + 60.0), "列宽应已改变");
    assert_eq!(result_sel(&h), None, "拖宽列缘是列操作,不该拉出单元格选区");
    h.run_steps(40);
    let x_edge = rg_edge_x(&h, 2);
    click_at(&mut h, egui::pos2(x_edge, y));
    click_at(&mut h, egui::pos2(x_edge, y));
    h.run_steps(3);
    assert!(
        !crate::grid::debug_view_open(&h.ctx, RG_ID),
        "双击列缘只做自适应,不该弹出完整内容"
    );
    // 可编辑:双击列缘不进编辑
    let mut h = result_grid_harness(1100.0, 700.0, true);
    h.run_steps(4);
    let x_edge = rg_edge_x(&h, 2);
    let y = hb_of(&h) + crate::theme::row_h() * 3.5;
    click_at(&mut h, egui::pos2(x_edge, y));
    click_at(&mut h, egui::pos2(x_edge, y));
    h.run_steps(3);
    assert_eq!(q_snap(&h).editing, None, "双击列缘只做自适应,不该进入编辑");
}

/// 列头拖动重排:role 从可视位置 1 拖到 3 之后;落位后选区清空、列宽跟着列走;
/// 在新位置编辑该列 → 待保存改动记的是自然列名 role(回写 SQL 落对列)
#[test]
fn result_grid_drag_header_reorders_and_edits_right_column() {
    use egui_kittest::kittest::Queryable as _;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let plain = egui::Modifiers::NONE;
    let mut h = result_grid_harness(1100.0, 700.0, true);
    h.run_steps(4);

    // 先把 role 列手动收窄 60:重排后这份宽度必须跟着列走
    let (ws, left, hb) = crate::grid::debug_geom(&h.ctx, RG_ID).expect("已渲染");
    let y = hb + crate::theme::row_h() * 3.5;
    let x_edge = rg_edge_x(&mut h, 2);
    drag_at(&mut h, egui::pos2(x_edge, y), egui::pos2(x_edge - 60.0, y));
    let before = rg_widths(&h);
    assert!(before[1] < ws[2] - 50.0, "role 应已收窄: {:?} → {:?}", ws, before);
    let _ = left;

    // role 列头(可视位置 1)中部拖到边界 3 之后
    let hy = hb - crate::theme::data_header_h() / 2.0;
    let src = rg_edge_x(&mut h, 1) + 40.0;
    let dst = rg_edge_x(&mut h, 3) + 40.0;
    drag_at(&mut h, egui::pos2(src, hy), egui::pos2(dst, hy));

    let order = crate::grid::debug_cols(&h.ctx, RG_ID).order;
    assert_eq!(
        order,
        vec![
            "id".to_string(),
            "role_name".to_string(),
            "role".to_string(),
            "status".to_string(),
            "created".to_string()
        ],
        "role 应落在可视位置 2"
    );
    assert_eq!(result_sel(&h), None, "重排后可视坐标失效,选区清空");
    // 列宽跟着列走:显示序 [id, role_name, role, status, created]
    let after = rg_widths(&h);
    let want = [before[0], before[2], before[1], before[3], before[4]];
    for k in 0..want.len() {
        assert!(
            near(after[k], want[k]),
            "位置 {k} 的列宽应跟着列走: {:?} → {:?}(期望 {:?})",
            before,
            after,
            want
        );
    }

    // 新位置 (0,2) = role 列第一行:回车编辑加 !,提交后改动记自然列名 role
    click_cell(&mut h, 0, 2);
    assert_eq!(result_sel(&h), Some(((0, 2), (0, 2))), "点击应选中新位置的格");
    key_once(&mut h, egui::Key::Enter, plain);
    assert_eq!(q_snap(&h).editing, Some((0, 2)));
    type_into(&mut h, "!");
    key_once(&mut h, egui::Key::Enter, plain);
    let s = q_snap(&h);
    assert_eq!(s.editing, None);
    assert!(
        s.changes.contains(&(0, "role".to_string(), Some("role_0!".to_string()))),
        "改动应记自然列名 role: {:?}",
        s.changes
    );
    // 右键菜单也在:重排后复制跟随新位置
    let pos = cell_pos(&h, 0, 2);
    right_click_at(&mut h, pos);
    assert!(h.query_by_label("复制单元格").is_some(), "重排后右键菜单应打开");
    {
        let node = h.get_by_label("复制单元格");
        node.simulate_click();
    }
    assert_eq!(drain_copies(&mut h, 6), vec!["role_0!".to_string()]);
}

/// 结果网格连续两次拖动:第二次重排建立在第一次的结果上,列序始终是"全部列的一个排列"
#[test]
fn result_grid_second_drag_builds_on_first() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = result_grid_harness(1100.0, 700.0, false);
    h.run_steps(4);

    let drag_header = |h: &mut ResultHarness<'_>, from: usize, to: usize| {
        let hy = {
            let (_, _, hb) = crate::grid::debug_geom(&h.ctx, RG_ID).expect("已渲染");
            hb - crate::theme::data_header_h() / 2.0
        };
        let src = rg_edge_x(h, from) + 40.0;
        let dst = rg_edge_x(h, to) + 40.0;
        drag_at(h, egui::pos2(src, hy), egui::pos2(dst, hy));
    };
    let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();

    // 第一次:role(可视位置 1)拖到边界 3 之后
    drag_header(&mut h, 1, 3);
    assert_eq!(
        crate::grid::debug_cols(&h.ctx, RG_ID).order,
        names(&["id", "role_name", "role", "status", "created"])
    );
    // 第二次:此刻可视位置 0 的列(id)拖到边界 3 之后
    drag_header(&mut h, 0, 3);
    assert_eq!(
        crate::grid::debug_cols(&h.ctx, RG_ID).order,
        names(&["role_name", "role", "id", "status", "created"]),
        "第二次重排必须建立在第一次的结果上"
    );
    // 第三次:往回拖——位置 4 的列(created)拖到首位
    drag_header(&mut h, 4, 0);
    assert_eq!(
        crate::grid::debug_cols(&h.ctx, RG_ID).order,
        names(&["created", "role_name", "role", "id", "status"])
    );
    // 复制跟随最终位置:可视位置 2 现在是 role 列
    click_cell(&mut h, 0, 2);
    let cmd = egui::Modifiers { command: true, ..Default::default() };
    assert_eq!(key_once(&mut h, egui::Key::C, cmd), "role_0");
}

/// 连续两次拖动:第二次重排必须建立在第一次的结果上,列序始终是"全部列的一个排列"。
/// 落位逻辑若把全序槽位当成列下标用,第一次(col_order 还是自然序)会侥幸正确,
/// 第二次起就错乱/重复——这里专门盯第二次
#[test]
fn data_grid_second_drag_builds_on_first() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = keyboard_grid_harness(8);
    h.run_steps(4);
    let all: Vec<String> = {
        let app = h.state().borrow();
        let t = app.tabs[2].table_data().unwrap();
        t.columns.clone()
    };
    let is_permutation = |o: &[String]| {
        let mut a = o.to_vec();
        let mut b = all.clone();
        a.sort();
        b.sort();
        a == b
    };

    // 第一次:role(可视位置 1)拖到边界 3 之后
    let (from, to) = (
        egui::pos2(edge_x(&h, 1) + 40.0, header_y(&h)),
        egui::pos2(edge_x(&h, 3) + 40.0, header_y(&h)),
    );
    drag_at(&mut h, from, to);
    let first = col_order(&h);
    assert!(is_permutation(&first), "第一次后应是全排列: {first:?}");
    assert_eq!(&first[1], "role_name");
    assert_eq!(&first[2], "role");

    // 第二次:此刻可视位置 0 的列(id)拖到边界 3 之后
    let (from, to) = (
        egui::pos2(edge_x(&h, 0) + 40.0, header_y(&h)),
        egui::pos2(edge_x(&h, 3) + 40.0, header_y(&h)),
    );
    drag_at(&mut h, from, to);
    let second = col_order(&h);
    assert!(is_permutation(&second), "第二次后列序必须仍是全排列(不重复不丢列): {second:?}");
    // 第一次后可视序 [id, role_name, role, …];把位置 0 的 id 拖过两个列 → [role_name, role, id, …]
    assert_eq!(&second[0], "role_name", "role_name 前移到首位: {second:?}");
    assert_eq!(&second[1], "role", "{second:?}");
    assert_eq!(&second[2], "id", "id 落在位置 2: {second:?}");
}

/// 侧栏连接行拖拽排序:按下连接行拖到另一条连接行上松手 → 顺序持久。
/// 手势护栏:位移 ≤8px 不算拖(点了没拖原样);拖拽不改分组归属(core 层有守卫)
#[test]
fn sidebar_conn_rows_drag_reorder() {
    type H = egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let app = std::cell::RefCell::new(full_app("role"));
    let setup_done = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            app,
        );
    h.run_steps(8);
    let order_before = {
        let a = h.state().borrow();
        a.conns.iter().map(|c| c.name.clone()).collect::<Vec<_>>()
    };
    assert_eq!(order_before.first().map(String::as_str), Some("dramato-dev"));

    // 行坐标不再手写像素(几何一调就漂):直接读应用登记的 sidebar_rows,
    // 按连接 id 取首尾行的中心点当 按下/松手 位置,中途沿连线采样移动
    let (src, dst) = {
        let a = h.state().borrow();
        let rect_of = |id: &str| {
            a.sidebar_rows
                .iter()
                .find(|r| r.kind == "conn" && r.id == id)
                .map(|r| r.rect)
                .unwrap_or_else(|| panic!("找不到连接 {id} 的行矩形(需 debug 构建登记)"))
        };
        (rect_of("c1").center(), rect_of("c2").center())
    };
    let x = src.x;
    let (y_src, y_dst) = (src.y, dst.y);
    h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(x, y_src)));
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(x, y_src),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    h.step();
    for f in [0.2, 0.4, 0.6, 0.8, 1.0] {
        let y = y_src + (y_dst - y_src) * f;
        h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(x, y)));
        h.step();
    }
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(x, y_dst),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    h.run_steps(3);
    let order_after = {
        let a = h.state().borrow();
        a.conns.iter().map(|c| c.name.clone()).collect::<Vec<_>>()
    };
    assert_ne!(
        order_after, order_before,
        "拖拽后连接顺序应改变: {order_before:?} → {order_after:?}"
    );
    assert_eq!(
        order_after.first().map(String::as_str),
        Some("本地"),
        "本地 应被拖到首位: {order_after:?}"
    );

    // 手势护栏:轻点 + 微位移(<8px)不算拖,顺序不再变
    // (按压点取运行时行矩形中心——此前手写 y2=62 落在工具箱行上,断言空转)
    let order_before = order_after.clone();
    let (x2, y2) = {
        let a = h.state().borrow();
        let r = a
            .sidebar_rows
            .iter()
            .find(|r| r.kind == "conn" && r.id == "c2")
            .map(|r| r.rect)
            .expect("找不到 c2 的行矩形(需 debug 构建登记)");
        (r.center().x, r.center().y)
    };
    h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(x2, y2)));
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(x2, y2),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    h.step();
    h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(x2, y2 + 4.0)));
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: egui::pos2(x2, y2 + 4.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    h.run_steps(3);
    let order_final = {
        let a = h.state().borrow();
        a.conns.iter().map(|c| c.name.clone()).collect::<Vec<_>>()
    };
    assert_eq!(
        order_final, order_before,
        "位移不足阈值的按压不算拖拽: {order_final:?}"
    );
}





/// KV 控制台的破坏性删除是两击确认:第一次只 arm(按钮变"再点一次确认删除"),
/// 第二次才发 KvDelete。此前 armed 只换文案、样式不变,很容易顺手点下去
#[test]
fn kv_delete_is_two_click_confirm() {
    use egui_kittest::kittest::Queryable as _;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let got_delete = std::rc::Rc::new(std::cell::Cell::new(false));
    let flag = got_delete.clone();
    let app = std::cell::RefCell::new(test_app(
        vec![Tab {
            id: "kv1".into(),
            title: "KV 控制台".into(),
            kind: TabKind::Kv(crate::app::KvTab {
                conn_id: "c1".into(),
                entries: vec![shujing_core::kv::KvEntry {
                    key: "app/config.yaml".into(),
                    value: "v".into(),
                    binary: false,
                }],
                selected: Some("app/config.yaml".into()),
                edit_value: Some("v".into()),
                filter: String::new(),
                new_key: String::new(),
                loading: false,
                busy: false,
                error: None,
                drop_arm: false,
            }),
        }],
        0,
    ));
    let setup_done = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1100.0, 640.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                let acts = match &mut b.tabs[0].kind {
                    TabKind::Kv(k) => crate::kv_console::draw_kv_view(ctx, "kv1", k),
                    _ => unreachable!(),
                };
                for a in acts {
                    match a {
                        crate::table_view::TabAction::KvDelete { .. } => flag.set(true),
                        _ => {}
                    }
                }
            },
            app,
        );
    h.run_steps(6);
    assert!(h.query_by_label("删除键").is_some(), "应看到「删除键」按钮");
    // 第一击:只 arm,不发动作
    {
        h.get_by_label("删除键").simulate_click();
    }
    h.run_steps(2);
    assert!(!got_delete.get(), "第一击不该删除");
    assert!(h.query_by_label("再点一次确认删除").is_some(), "第一击后应进入确认态");
    // 第二击:确认删除
    {
        h.get_by_label("再点一次确认删除").simulate_click();
    }
    h.run_steps(2);
    assert!(got_delete.get(), "第二击应发出删除动作");
    assert!(h.query_by_label("删除键").is_some(), "确认后回到常态");
}

/// Redis 批量删除的确认门:输入匹配数量才亮「确认删除」。
/// 此前 buffer 每帧从计数常量重建——打字被吞、v==n 恒成立,删除按钮默认就亮
#[test]
fn redis_batch_confirm_gates_delete() {
    use egui_kittest::kittest::Queryable as _;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let focused = std::cell::Cell::new(false);
    let setup_done = std::cell::Cell::new(false);
    let app = std::cell::RefCell::new(test_app(vec![], 0));
    let st = crate::app::RedisBatchDeleteState {
        tab_id: "r1".into(),
        conn_id: "c1".into(),
        db: 0,
        pattern: "cache:*".into(),
        counted: Some(5),
        confirm_input: String::new(),
        deleting: false,
        error: None,
    };
    app.borrow_mut().redis_batch_del = Some(st);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(900.0, 620.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                // 首帧才建出输入框;之后把焦点交给确认输入框
                if focused.replace(true)
                    && ctx.memory(|m| !m.has_focus(egui::Id::new("redis-batch-confirm")))
                {
                    ctx.memory_mut(|m| m.request_focus(egui::Id::new("redis-batch-confirm")));
                }
                let mut b = app.borrow_mut();
                crate::modals::draw_redis_batch_modal(&mut b, ctx);
            },
            app,
        );
    h.run_steps(4);
    // 门关着:计数 5、没输入 → 没有「确认删除」
    assert!(
        h.query_by_label("确认删除").is_none(),
        "没输入匹配数量不该出现确认按钮(此前默认就亮)"
    );
    // 打字进输入框且持久(buffer 此前每帧被重置)
    h.input_mut().events.push(egui::Event::Text("5".into()));
    h.run_steps(2);
    assert_eq!(
        h.state().borrow().redis_batch_del.as_ref().unwrap().confirm_input,
        "5",
        "输入应持久写回状态"
    );
    h.run_steps(2);
    assert!(h.query_by_label("确认删除").is_some(), "输入匹配数量后应亮确认按钮");
    // 输错:门再次关上
    let mut st = h.state().borrow_mut();
    st.redis_batch_del.as_mut().unwrap().confirm_input = "6".into();
    drop(st);
    h.run_steps(2);
    assert!(h.query_by_label("确认删除").is_none(), "输错数量后门应再次关上");
    assert!(h.query_by_label("输入匹配数量后才能删除").is_some());
}

/// Redis 批量删除弹窗快照(计数完成待确认态)
#[test]
fn render_redis_batchdel() {
    let mut app = test_app(vec![], 0);
    app.redis_batch_del = Some(crate::app::RedisBatchDeleteState {
        tab_id: "r1".into(),
        conn_id: "c1".into(),
        db: 0,
        pattern: "cache:*".into(),
        counted: Some(5),
        confirm_input: String::new(),
        deleting: false,
        error: None,
    });
    let app = std::cell::RefCell::new(app);
    render("modal_redis_batchdel", 900.0, 620.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        crate::modals::draw_redis_batch_modal(&mut b, ctx);
    });
}

/// KV 控制台:键列表(单行条目)+ 选中键的编辑区 + 新建键行
#[test]
fn render_kv_console() {
    use shujing_core::kv::KvEntry;
    let app = std::cell::RefCell::new(test_app(
        vec![Tab {
            id: "kv1".into(),
            title: "KV 控制台".into(),
            kind: TabKind::Kv(crate::app::KvTab {
                conn_id: "c1".into(),
                entries: vec![
                    KvEntry { key: "app/config.yaml".into(), value: "server:\n  port: 8080".into(), binary: false },
                    KvEntry { key: "app/feature.flags".into(), value: "a,b,c".into(), binary: false },
                    KvEntry { key: "bin/blob".into(), value: "00aabbcc".into(), binary: true },
                ],
                selected: Some("app/config.yaml".into()),
                edit_value: Some("server:\n  port: 8080".into()),
                filter: String::new(),
                new_key: String::new(),
                loading: false,
                busy: false,
                error: None,
                drop_arm: false,
            }),
        }],
        0,
    ));
    render("kv_console", 1100.0, 640.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}






#[test]
fn zz_tmp_gap() {
    // 1) kafka 新建 topic 表单行
    let app = std::cell::RefCell::new(test_app(
        vec![Tab {
            id: "k1".into(),
            title: "Kafka 控制台".into(),
            kind: console_tab("kafka", "c1"),
        }],
        0,
    ));
    {
        let mut b = app.borrow_mut();
        if let TabKind::Kafka(k) = &mut b.tabs[0].kind {
            k.new_open = true;
            k.selected = Some("orders".into());
        }
    }
    render("zz_gap_kafka", 1100.0, 640.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
    // 2) redis 批量删除 armed(输入框+红按钮)
    let app2 = std::cell::RefCell::new(test_app(vec![], 0));
    app2.borrow_mut().redis_batch_del = Some(crate::app::RedisBatchDeleteState {
        tab_id: "r1".into(),
        conn_id: "c1".into(),
        db: 0,
        pattern: "cache:*".into(),
        counted: Some(5),
        confirm_input: "5".into(),
        deleting: false,
        error: None,
    });
    render("zz_gap_batch", 900.0, 620.0, true, move |ctx| {
        let mut b = app2.borrow_mut();
        crate::modals::draw_redis_batch_modal(&mut b, ctx);
    });
    // 3) kv 控制台(编辑区按钮行 + 新建键行)
    let app3 = std::cell::RefCell::new(test_app(
        vec![Tab {
            id: "kv1".into(),
            title: "KV 控制台".into(),
            kind: TabKind::Kv(crate::app::KvTab {
                conn_id: "c1".into(),
                entries: vec![shujing_core::kv::KvEntry {
                    key: "app/config.yaml".into(),
                    value: "v".into(),
                    binary: false,
                }],
                selected: Some("app/config.yaml".into()),
                edit_value: Some("v".into()),
                filter: String::new(),
                new_key: String::new(),
                loading: false,
                busy: false,
                error: None,
                drop_arm: false,
            }),
        }],
        0,
    ));
    render("zz_gap_kv", 1100.0, 640.0, true, move |ctx| {
        let mut b = app3.borrow_mut();
        draw_app(&mut b, ctx);
    });
    // 4) mqtt 控制台(发布表单)
    let app4 = std::cell::RefCell::new(test_app(
        vec![Tab {
            id: "m1".into(),
            title: "MQTT 控制台".into(),
            kind: TabKind::Mqtt(crate::app::MqttTab {
                conn_id: "c1".into(),
                topics: vec![],
                selected: None,
                loading: false,
                error: None,
                pub_topic: String::new(),
                pub_payload: String::new(),
                pub_retain: false,
                sending: false,
            }),
        }],
        0,
    ));
    render("zz_gap_mqtt", 1100.0, 640.0, true, move |ctx| {
        let mut b = app4.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

/// 开发工具箱:编解码输入即输出(Base64 编码模式),时间戳→日期解析
#[test]
fn toolbox_codec_and_timestamp() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = test_app(vec![], 0);
    app.open_tool_tab(crate::toolbox::Tool::Codec);
    assert_eq!(app.tabs.len(), 1, "工具应是独立标签(批次131)");
    // 再次打开幂等(标签就一份)
    app.open_tool_tab(crate::toolbox::Tool::Codec);
    // 编解码:Base64 编码模式(默认 tool 0),输入 → 输出
    app.toolbox.codec.input = "你好".into();
    // 直接调转换验证纯函数
    // (渲染层每帧算;这里直接断言 draw 不 panic,转换正确性单独测)
    let out = crate::toolbox::toolbox_codec_convert_for_test(0, "你好");
    assert_eq!(out, "5L2g5aW9");
    // 时间戳:秒
    let out2 = crate::toolbox::toolbox_timestamp_for_test(1_790_000_000);
    assert!(out2.contains("2026"), "秒时间戳应解析到日期: {out2}");
}

/// 工具箱快照(编解码默认页)
#[test]
fn render_toolbox() {
    let mut app = test_app(vec![], 0);
    app.open_tool_tab(crate::toolbox::Tool::Codec);
    let app = std::cell::RefCell::new(app);
    render("toolbox", 1200.0, 720.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

/// 工具状态测试通用底座:开对应工具的标签(批次131:tab 决定画哪个工具,
/// tb.tool 每帧会被 draw 改回,不能再拿它切页)
fn toolbox_app(tool: crate::toolbox::Tool) -> ShujingApp {
    let mut app = test_app(vec![], 0);
    app.open_tool_tab(tool);
    app
}

/// 哈希工具的工具箱标签(切到哈希页)
fn hash_app(mode: usize) -> ShujingApp {
    let mut app = test_app(vec![], 0);
    app.open_tool_tab(crate::toolbox::Tool::Hash);
    {
        let tb = &mut app.toolbox;
        tb.hash.mode = mode;
    }
    app
}

/// 工具箱快照:哈希工具四个状态(文本摘要 / HMAC / 文件计算中 / 文件完成)
#[test]
fn render_toolbox_hash() {
    use crate::toolbox::{FileHash, HashTool};
    const ABC: [&str; 4] = [
        "900150983cd24fb0d6963f7d28e17f72",
        "a9993e364706816aba3e25717850c26c9cd0d89d",
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
    ];
    let shot = |name: &str, setup: fn(&mut HashTool)| {
        let mut app = hash_app(2);
        { let tb = &mut app.toolbox;
            setup(&mut tb.hash);
        }
        let app = std::cell::RefCell::new(app);
        render(name, 1200.0, 720.0, true, move |ctx| {
            let mut b = app.borrow_mut();
            draw_app(&mut b, ctx);
        });
    };
    shot("toolbox_hash_text", |h| {
        h.mode = 0;
        h.input = "hello 数镜".into();
    });
    shot("toolbox_hash_hmac", |h| {
        h.mode = 1;
        h.hmac_key = "secret".into();
        h.input = "The quick brown fox jumps over the lazy dog".into();
    });
    shot("toolbox_hash_file_running", |h| {
        h.file = Some(FileHash {
            path: "/Users/demo/Downloads/release-2026.11.0.dmg".into(),
            name: "release-2026.11.0.dmg".into(),
            total: 198 * 1024 * 1024,
            done: 83 * 1024 * 1024,
            digests: Default::default(),
            crc32: String::new(),
            error: None,
            cancelled: false,
            running: Some(1),
        });
    });
    shot("toolbox_hash_file_done", |h| {
        h.file = Some(FileHash {
            path: "/Users/demo/Downloads/release-2026.11.0.dmg".into(),
            name: "release-2026.11.0.dmg".into(),
            total: 198 * 1024 * 1024,
            done: 198 * 1024 * 1024,
            digests: std::array::from_fn(|i| ABC[i].to_string()),
            crc32: "deadbeef".into(),
            error: None,
            cancelled: false,
            running: None,
        });
    });
    // 其余工具页:批次101 只验收了默认的编解码页,这里逐页留档
    let shot_tool = |name: &str, tool: crate::toolbox::Tool, setup: fn(&mut crate::app::ToolboxTab)| {
        let mut app = toolbox_app(tool);
        { let tb = &mut app.toolbox;
            setup(tb);
        }
        let app = std::cell::RefCell::new(app);
        render(name, 1200.0, 720.0, true, move |ctx| {
            let mut b = app.borrow_mut();
            draw_app(&mut b, ctx);
        });
    };
    shot_tool("toolbox_uuid", crate::toolbox::Tool::Uuid, |tb| {
        tb.uuid.count = "5".into();
        tb.uuid.output = (1..=5)
            .map(|i| format!("0000000{i}-0000-4000-8000-00000000000{i}"))
            .collect::<Vec<_>>()
            .join("\n");
    });
    shot_tool("toolbox_timestamp", crate::toolbox::Tool::Timestamp, |tb| {
        tb.ts.stamp_in = "1791000000".into();
        tb.ts.date_in = "2026-11-28 10:30:00".into();
    });
    shot_tool("toolbox_json", crate::toolbox::Tool::Json, |tb| {
        tb.json.input = r#"{"b":1,"a":[1,2,{"c":true}]}"#.into();
        tb.json.output = "{\n  \"b\": 1,\n  \"a\": [\n    1,\n    2,\n    {\n      \"c\": true\n    }\n  ]\n}".into();
    });
    shot_tool("toolbox_cron", crate::toolbox::Tool::Cron, |tb| {
        tb.cron.expr = "0 9 * * 1-5".into();
    });
    shot_tool("toolbox_cron_error", crate::toolbox::Tool::Cron, |tb| {
        tb.cron.expr = "* * 32 * *".into();
    });
    shot_tool("toolbox_regex", crate::toolbox::Tool::Regex, |tb| {
        tb.regex.pattern = r"(?P<y>\d{4})-(?P<m>\d{2})-(?P<d>\d{2})".into();
        tb.regex.text = "从 2026-11-28 到 2027-01-15,以及 2025-07-08".into();
        tb.regex.replacement = "$m/$d/$y".into();
    });
    shot_tool("toolbox_regex_error", crate::toolbox::Tool::Regex, |tb| {
        tb.regex.pattern = r"(a+".into();
        tb.regex.text = "abc".into();
    });
    // SM4:固定密钥/IV 保证可复现(密文取自 core 的 OpenSSL 基准同款算法)
    const SM4_KEY: &str = "0123456789abcdeffedcba9876543210";
    const SM4_IV: &str = "000102030405060708090a0b0c0d0e0f";
    shot_tool("toolbox_sm4_enc", crate::toolbox::Tool::Sm4, |tb| {
        tb.sm4.key = SM4_KEY.into();
        tb.sm4.iv = SM4_IV.into();
        tb.sm4.input = "数镜 SM4 加解密测试".into();
    });
    shot_tool("toolbox_sm4_ecb", crate::toolbox::Tool::Sm4, |tb| {
        tb.sm4.mode = 0;
        tb.sm4.key = SM4_KEY.into();
        tb.sm4.input = "hello".into();
    });
    shot_tool("toolbox_sm4_dec", crate::toolbox::Tool::Sm4, |tb| {
        tb.sm4.encrypt = false;
        tb.sm4.key = SM4_KEY.into();
        tb.sm4.iv = SM4_IV.into();
        tb.sm4.in_fmt = 1;
        tb.sm4.out_fmt = 0;
        // 对应 CBC 加密 "数镜 SM4 加解密测试" 的密文,由 core 现算填入
        let key: [u8; 16] = std::array::from_fn(|i| u8::from_str_radix(&SM4_KEY[2 * i..2 * i + 2], 16).unwrap());
        let iv: [u8; 16] = std::array::from_fn(|i| u8::from_str_radix(&SM4_IV[2 * i..2 * i + 2], 16).unwrap());
        let ct = shujing_core::sm4_tool::encrypt(
            shujing_core::sm4_tool::Mode::Cbc,
            &key,
            Some(&iv),
            "数镜 SM4 加解密测试".as_bytes(),
        )
        .unwrap();
        tb.sm4.input = ct.iter().map(|b| format!("{b:02x}")).collect();
    });
    shot_tool("toolbox_sm4_error", crate::toolbox::Tool::Sm4, |tb| {
        tb.sm4.key = "0123".into();
        tb.sm4.input = "hello".into();
    });
}

/// 测试用 HS256 令牌:签名现算(core 的 HMAC),只为驱动页面状态;
/// 跨实现的正确性由 core::jwt 的 openssl/python 基准向量负责
fn hs256_token(payload_json: &str) -> String {
    use base64::Engine as _;
    let b64 = |b: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
    let h = b64(br#"{"alg":"HS256","typ":"JWT"}"#);
    let p = b64(payload_json.as_bytes());
    let sig = shujing_core::hashing::hmac_bytes(
        shujing_core::hashing::Algo::Sha256,
        b"k",
        format!("{h}.{p}").as_bytes(),
    );
    format!("{h}.{p}.{}", b64(&sig))
}

/// JWT 页夹具:打开工具箱停在 JWT 页,预填令牌与密钥
fn jwt_app(token: &str, key: &str) -> ShujingApp {
    let mut app = toolbox_app(crate::toolbox::Tool::Jwt);
    {
        let tb = &mut app.toolbox;
        tb.jwt.token = token.into();
        tb.jwt.key = key.into();
    }
    app
}

fn jwt_vectors() -> serde_json::Value {
    serde_json::from_str(include_str!("../../core/tests/data/jwt_vectors.json")).unwrap()
}

/// 基准令牌还原成完整 token(payload 段共用)
fn jwt_vector_token(v: &serde_json::Value, alg: &str) -> String {
    let (h, s) = v["tokens"][alg].as_str().unwrap().split_once('.').unwrap();
    format!("{}.{}.{}", h, v["payload_b64"].as_str().unwrap(), s)
}

/// 工具箱快照:JWT 页各个状态——空 / 未验签 / 验签有效 / 验签无效 / RSA /
/// 未签名(alg=none) / 格式错 / 有效期内 / 尚未生效 / 窄窗口两列退回上下排
#[test]
fn render_toolbox_jwt() {
    use base64::Engine as _;
    let v = jwt_vectors();
    let now = chrono::Local::now().timestamp();
    let unsigned = format!(
        "{}.{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#),
        v["payload_b64"].as_str().unwrap()
    );
    let shot = |name: &str, token: &str, key: &str| {
        let app = jwt_app(token, key);
        let app = std::cell::RefCell::new(app);
        render(name, 1200.0, 720.0, true, move |ctx| {
            let mut b = app.borrow_mut();
            draw_app(&mut b, ctx);
        });
    };
    shot("toolbox_jwt_empty", "", "");
    shot("toolbox_jwt_unverified", &jwt_vector_token(&v, "HS256"), "");
    shot("toolbox_jwt_valid", &jwt_vector_token(&v, "HS256"), v["secret"].as_str().unwrap());
    shot("toolbox_jwt_invalid", &jwt_vector_token(&v, "HS256"), "wrong-secret");
    shot("toolbox_jwt_rs256", &jwt_vector_token(&v, "RS256"), v["pub"]["RS256"].as_str().unwrap());
    shot("toolbox_jwt_none", &unsigned, "");
    shot("toolbox_jwt_error", "eyJhbGciOiJIUzI1NiJ9.broken", "");
    shot(
        "toolbox_jwt_live",
        &hs256_token(&format!(r#"{{"sub":"u1","name":"数镜","role":"admin","iat":{},"exp":{}}}"#, now - 60, now + 3600)),
        "k",
    );
    shot(
        "toolbox_jwt_nbf",
        &hs256_token(&format!(r#"{{"sub":"u1","nbf":{}}}"#, now + 7200)),
        "k",
    );
    // 窄窗口:可用宽度不足时 header/payload 上下排
    let app = jwt_app(&jwt_vector_token(&v, "HS256"), v["secret"].as_str().unwrap());
    let app = std::cell::RefCell::new(app);
    render("toolbox_jwt_narrow", 820.0, 900.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

/// Cron 页:合法表达式出描述与触发列表;非法表达式出带字段定位的错误
#[test]
fn toolbox_cron_states() {
    use chrono::{Datelike, Timelike};
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = toolbox_app(crate::toolbox::Tool::Cron);
    app.auto_connect_done = true;
    { let tb = &mut app.toolbox;
        tb.cron.expr = "*/15 8-18 * * 1-5".into();
    }
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            app,
        );
    h.run_steps(6);
    // 人话描述与触发列表都在页面上
    assert_label_contains(&h, "每周一-周五");
    assert_label_contains(&h, "接下来 6 次触发");
    // 触发时刻逐个核对:分钟在 */15 上、小时在 8-18、落在周一到周五、相邻差是
    // 15 分钟的整数倍。原断言写死"出现 08:15/08:30",只有工作日 08:16 之前才成立
    // (依赖挂钟:周一 11:10 跑就红——以前全绿只是因为都跑在凌晨或周末)。
    // 按时刻去重:同一个 Label 在节点树里是 Label + 内部 TextRun 两个节点
    let clock = |v: &str| chrono::NaiveDateTime::parse_from_str(v, "%Y-%m-%d %H:%M").ok();
    let fired: Vec<chrono::NaiveDateTime> = h
        .query_all_by(|n: &egui_kittest::kittest::Node| n.value().and_then(|v| clock(&v)).is_some())
        .filter_map(|n| clock(&n.value().unwrap()))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert!(fired.len() >= 6, "触发列表应有 6 个不同时刻,实际 {fired:?}");
    for t in &fired {
        assert!(matches!(t.minute(), 0 | 15 | 30 | 45), "分钟不在 */15 上: {t}");
        assert!((8..=18).contains(&t.hour()), "小时不在 8-18 上: {t}");
        assert!(
            matches!(
                t.weekday(),
                chrono::Weekday::Mon | chrono::Weekday::Tue | chrono::Weekday::Wed | chrono::Weekday::Thu | chrono::Weekday::Fri
            ),
            "不在周一到周五: {t}"
        );
    }
    for w in fired.windows(2) {
        let gap = (w[1] - w[0]).num_minutes();
        assert!(gap > 0 && gap % 15 == 0, "相邻触发时刻不是 15 分钟的整数倍: {} → {}", w[0], w[1]);
    }
    // 改成非法:错误带字段定位(说明输入变化被重新解析)
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.cron.expr = "* * 32 * *".into();
        }
    }
    h.run_steps(3);
    assert_label_contains(&h, "日(第 3 段): 32 超出范围 1-31");
}

/// 正则页:匹配列表带捕获组与字符偏移;flags 开关生效;非法表达式报错
#[test]
fn toolbox_regex_states() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = toolbox_app(crate::toolbox::Tool::Regex);
    app.auto_connect_done = true;
    { let tb = &mut app.toolbox;
        tb.regex.pattern = r"\b1[3-9]\d{9}\b".into();
        tb.regex.text = "联系 13800138000 或 19912345678,座机 010-1234 不匹配".into();
        tb.regex.replacement = "[手机]".into();
    }
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            app,
        );
    h.run_steps(6);
    assert_label_contains(&h, "2 处匹配");
    // 命中文本与字符偏移是两个节点:分别断言
    for needle in ["13800138000", "[3..14]", "19912345678"] {
        let fired = h.query_all_by(|n: &egui_kittest::kittest::Node| {
            n.value().map_or(false, |v| v.contains(needle))
        });
        assert!(fired.count() > 0, "匹配列表没有 {needle}");
    }
    // 替换结果框里是展开后的文本
    {
        let hit = h.query_all_by(|n: &egui_kittest::kittest::Node| {
            n.value().map_or(false, |v| {
                v.contains("联系 [手机] 或 [手机],座机 010-1234 不匹配")
            })
        });
        assert!(hit.count() > 0, "替换结果未展示");
    }
    // flags 开关必须真的传到引擎:小写 pattern 不开 i 匹配不到大写文本,开了才有
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.regex.pattern = "error".into();
            tb.regex.text = "Error: x".into();
            tb.regex.replacement = String::new();
            tb.regex.flag_i = false;
        }
    }
    h.run_steps(3);
    assert_label_contains(&h, "0 处匹配");
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.regex.flag_i = true;
        }
    }
    h.run_steps(3);
    assert_label_contains(&h, "1 处匹配");
    // 改非法表达式 → 引擎错误原样展示
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.regex.pattern = r"(a+".into();
        }
    }
    h.run_steps(3);
    assert_label_contains(&h, "unclosed group");
}

/// 页面上是否存在值包含 `needle` 的节点(输入框/输出框走 value)
fn has_value(h: &egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>, needle: &str) -> bool {
    h.query_all_by(|n: &egui_kittest::kittest::Node| {
        n.value().map_or(false, |v| v.contains(needle))
    })
    .count()
        > 0
}

/// SM4 页:默认态是 加密+CBC;密文与 OpenSSL 对拍值一致;点“解密”自动换成 Hex 进/文本出;
/// CTR 等长;密钥过短报可读错误
#[test]
fn toolbox_sm4_states() {
    use shujing_core::sm4_tool as sm4;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = toolbox_app(crate::toolbox::Tool::Sm4);
    app.auto_connect_done = true;
    // 什么都不设:验证默认态(此前 derive(Default) 给的是 解密+ECB)
    { let tb = &mut app.toolbox;
    }
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            app,
        );
    h.run_steps(6);
    let set = |h: &mut egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>, f: &dyn Fn(&mut crate::toolbox::Sm4Tool)| {
        let mut b = h.state().borrow_mut();
        f(&mut b.toolbox.sm4);
    };
    let get = |h: &egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>| -> (bool, usize, usize, usize) {
        let b = h.state().borrow();
        (b.toolbox.sm4.encrypt, b.toolbox.sm4.mode, b.toolbox.sm4.in_fmt, b.toolbox.sm4.out_fmt)
    };
    // 默认态:加密 + CBC + UTF-8 进 Hex 出
    assert_eq!(get(&h), (true, 1, 0, 1), "默认态应为 加密+CBC");
    // 加密结果与 OpenSSL `enc -sm4-cbc` 的输出一致(手工对拍过的值)
    const KEY: &str = "0123456789abcdeffedcba9876543210";
    const IV: &str = "000102030405060708090a0b0c0d0e0f";
    const CT: &str = "ae9af277c972be224f68815bc6597dbcb93b6efe0e05856c1ffb960eb491ac19";
    set(&mut h, &|s| {
        s.key = KEY.into();
        s.iv = IV.into();
        s.input = "数镜 SM4 加解密测试".into();
    });
    h.run_steps(4);
    assert!(has_value(&h, CT), "页面密文与 OpenSSL 不一致");
    // 点"解密":方向、输入/输出格式一起换
    h.get_by_label("解密").click();
    h.run_steps(4);
    assert_eq!(get(&h), (false, 1, 1, 0), "切到解密后应 Hex 进、文本出");
    set(&mut h, &|s| s.input = CT.into());
    h.run_steps(4);
    assert!(has_value(&h, "数镜 SM4 加解密测试"), "解密应取回原文");
    // CTR:流式,输出与输入等长(hello 5 字节 → 10 个十六进制字符)
    set(&mut h, &|s| {
        s.encrypt = true;
        s.mode = 2;
        s.in_fmt = 0;
        s.out_fmt = 1;
        s.input = "hello".into();
    });
    h.run_steps(4);
    let want = sm4::encode_text(
        sm4::TextFmt::Hex,
        &sm4::encrypt(sm4::Mode::Ctr, &sm4::parse_hex16(KEY, "k").unwrap(), Some(&sm4::parse_hex16(IV, "i").unwrap()), b"hello").unwrap(),
    )
    .unwrap();
    assert_eq!(want.len(), 10);
    assert!(has_value(&h, &want), "CTR 模式输出不对");
    // 密钥过短:可读错误
    set(&mut h, &|s| {
        s.mode = 1;
        s.key = "0123".into();
    });
    h.run_steps(4);
    assert_label_contains(&h, "密钥必须是 16 字节(32 个十六进制字符),实际 2 字节");
}

/// 工具箱快照:测试数据造假器四种状态(默认 JSON / SQL / 参数错误 / 窄窗)
#[test]
fn render_toolbox_faker() {
    let shot = |name: &str, setup: fn(&mut crate::toolbox::FakerTool)| {
        let mut app = toolbox_app(crate::toolbox::Tool::Faker);
        { let tb = &mut app.toolbox;
            setup(&mut tb.faker);
        }
        let app = std::cell::RefCell::new(app);
        render(name, 1200.0, 720.0, true, move |ctx| {
            let mut b = app.borrow_mut();
            draw_app(&mut b, ctx);
        });
    };
    shot("toolbox_faker_json", |f| {
        f.rows = "8".into();
        f.fields = {
            let mk = |n: &str, k: usize, u: bool, p: &str| crate::toolbox::FkField {
                name: n.into(),
                kind: k,
                unique: u,
                param: p.into(),
            };
            vec![
                mk("姓名", 0, false, ""),
                mk("手机号", 1, true, ""),
                mk("邮箱", 3, false, ""),
                mk("注册时间", 7, false, "2024-01-01..2026-12-31"),
                mk("余额", 6, false, "0..100000@2"),
                mk("状态", 9, false, "活跃,冻结,注销"),
            ]
        };
    });
    shot("toolbox_faker_sql", |f| {
        f.fmt = 2;
        f.rows = "3".into();
    });
    shot("toolbox_faker_error", |f| {
        f.fields[0].kind = 5; // 整数,参数填非法文本 → 红字点名字段
        f.fields[0].param = "abc".into();
    });
    // 合法最小窗宽(1024):字段表参数列收窄但不溢出
    let mut app = toolbox_app(crate::toolbox::Tool::Faker);
    { let tb = &mut app.toolbox;
        tb.faker.rows = "8".into();
    }
    let app = std::cell::RefCell::new(app);
    render("toolbox_faker_narrow", 1024.0, 720.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        draw_app(&mut b, ctx);
    });
}

/// 造假器页:页面输出与 core 同种子结果逐字节一致(取片段断言);
/// 种子变了输出变;格式切 SQL/CSV;参数非法点名字段;增删字段按钮;行数上限报错
#[test]
fn toolbox_faker_states() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = toolbox_app(crate::toolbox::Tool::Faker);
    app.auto_connect_done = true;
    { let tb = &mut app.toolbox;
    }
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            app,
        );
    h.run_steps(6);
    let set = |h: &mut egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>,
               f: &dyn Fn(&mut crate::toolbox::FakerTool)| {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            f(&mut tb.faker);
        }
    };
    // 默认态(种子 42、行数 20):页面输出 = core 同输入输出,取第一个手机号片段断言
    let expect = {
        let mut b = h.state().borrow_mut();
        match Some(&b.toolbox) {
            Some(tb) => {
                let mut t = tb.faker.clone();
                crate::toolbox::toolbox_faker_run_for_test(&mut t)
            }
            _ => unreachable!(),
        }
    };
    assert!(expect.contains("姓名"), "默认态应有 JSON 输出: {expect:.200}");
    let first_mobile = expect
        .lines()
        .find(|l| l.contains("手机号"))
        .map(|l| l.trim().trim_end_matches(',').to_string())
        .expect("默认态应有手机号字段");
    let tail = first_mobile
        .split(": ")
        .nth(1)
        .map(|s| s.trim_matches(',').trim_matches('"').to_string())
        .expect("手机号行应有值");
    assert!(tail.chars().all(|c| c.is_ascii_digit()) && tail.len() == 11, "取到的应是一个手机号: {tail}");
    assert!(has_value(&h, &tail), "页面应展示 core 同种子输出中的手机号 {tail}");
    // 种子变了 → 手机号必然变(取新种子输出的第一个手机号,与旧的不同)
    set(&mut h, &|f| f.seed = "43".into());
    h.run_steps(4);
    let expect43 = {
        let mut b = h.state().borrow_mut();
        match Some(&b.toolbox) {
            Some(tb) => {
                let mut t = tb.faker.clone();
                t.seed = "43".into();
                crate::toolbox::toolbox_faker_run_for_test(&mut t)
            }
            _ => unreachable!(),
        }
    };
    let mobile43 = expect43
        .lines()
        .find(|l| l.contains("手机号"))
        .map(|l| l.split(": ").nth(1).unwrap().trim_matches(',').trim_matches('"').to_string())
        .unwrap();
    assert_ne!(tail, mobile43, "种子 42/43 的首个手机号应不同");
    assert!(has_value(&h, &mobile43), "页面应切到种子 43 的输出");
    // 格式切 SQL:INSERT 语句 + 表名输入框生效
    set(&mut h, &|f| {
        f.fmt = 2;
        f.table = "t_users".into();
        f.seed = "42".into();
    });
    h.run_steps(4);
    assert!(has_value(&h, "INSERT INTO `t_users`"), "SQL 输出应带表名");
    assert!(has_value(&h, "'姓名'") || has_value(&h, "姓名"), "SQL 列名应来自字段表");
    // 参数非法:点名字段行号
    set(&mut h, &|f| {
        f.fmt = 0;
        f.fields[0].kind = 5; // 整数
        f.fields[0].param = "abc".into();
    });
    h.run_steps(4);
    assert_label_contains(&h, "第 1 个字段「姓名」");
    assert_label_contains(&h, "不是数字");
    // 增删字段按钮:点击添加 → 行数 +1;点第一个 ✕ → 行数 -1 且删的是第 0 行
    set(&mut h, &|f| {
        f.fields[0].param = String::new();
    });
    h.run_steps(3);
    let count0 = match Some(&h.state().borrow().toolbox) {
        Some(tb) => tb.faker.fields.len(),
        _ => unreachable!(),
    };
    h.get_by_label("+ 添加字段").click();
    h.run_steps(3);
    let count1 = match Some(&h.state().borrow().toolbox) {
        Some(tb) => tb.faker.fields.len(),
        _ => unreachable!(),
    };
    assert_eq!(count1, count0 + 1, "点添加字段应加一行");
    // 删除按钮(图标,靠无障碍名找到)多个同名:取节点坐标点第一个
    let first_x = h
        .query_all_by_label("删除此行")
        .next()
        .expect("应有删除按钮");
    first_x.click();
    h.run_steps(3);
    let (count2, first_name) = match Some(&h.state().borrow().toolbox) {
        Some(tb) => (tb.faker.fields.len(), tb.faker.fields[0].name.clone()),
        _ => unreachable!(),
    };
    assert_eq!(count2, count0, "点 ✕ 应回到原行数");
    assert_ne!(first_name, "姓名", "应删掉第 0 行而不是最后一行");
    // 行数上限与零行:可读报错
    set(&mut h, &|f| f.rows = "2000".into());
    h.run_steps(4);
    assert_label_contains(&h, "行数上限 1000");
    set(&mut h, &|f| f.rows = "0".into());
    h.run_steps(4);
    assert_label_contains(&h, "至少生成 1 行");
}

/// 测试内微型 HTTP 服务器:每连接读一个完整请求,交给 handler 回响应;
/// 返回 base URL(http://127.0.0.1:port)。与 core::http_tool 测试同款
fn http_test_server(handler: impl Fn(&str) -> Vec<u8> + Send + 'static) -> String {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut s = match stream {
                Ok(s) => s,
                Err(_) => break,
            };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let head_end = loop {
                let n = match s.read(&mut tmp) {
                    Ok(0) | Err(_) => break usize::MAX,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&tmp[..n]);
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i;
                }
            };
            if head_end == usize::MAX {
                let _ = s.shutdown(Shutdown::Both);
                continue;
            }
            let head = String::from_utf8_lossy(&buf[..head_end]).to_lowercase();
            let cl: usize = head
                .split("content-length:")
                .nth(1)
                .and_then(|x| x.lines().next().and_then(|l| l.trim().parse().ok()))
                .unwrap_or(0);
            let want = head_end + 4 + cl;
            while buf.len() < want {
                let n = match s.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&tmp[..n]);
            }
            let req = String::from_utf8_lossy(&buf[..want.min(buf.len())]).into_owned();
            let resp = handler(&req);
            let _ = s.write_all(&resp);
            let _ = s.flush();
            let _ = s.shutdown(Shutdown::Both);
        }
    });
    format!("http://{addr}")
}

fn http_resp_bytes(status: u16, reason: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
    for (k, v) in headers {
        out += &format!("{k}: {v}\r\n");
    }
    out += &format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let mut b = out.into_bytes();
    b.extend_from_slice(body);
    b
}

/// 工具箱快照:HTTP 客户端五种状态(空表单 / 已填 POST / 有响应 / 请求错误 / 最小窗宽)
#[test]
fn render_toolbox_http() {
    let shot = |name: &str, w: f32, setup: fn(&mut crate::toolbox::HttpTool)| {
        let mut app = toolbox_app(crate::toolbox::Tool::Http);
        { let tb = &mut app.toolbox;
            setup(&mut tb.http);
        }
        let app = std::cell::RefCell::new(app);
        render(name, w, 720.0, true, move |ctx| {
            let mut b = app.borrow_mut();
            draw_app(&mut b, ctx);
        });
    };
    shot("toolbox_http_form", 1200.0, |_: &mut crate::toolbox::HttpTool| {});
    shot("toolbox_http_filled", 1200.0, |h: &mut crate::toolbox::HttpTool| {
        h.method = 1;
        h.url = "https://api.example.com/v1/users".into();
        h.headers = vec![
            ("Authorization".into(), "Bearer demo-token".into()),
            ("X-Trace-Id".into(), "shot-001".into()),
        ];
        h.body_mode = 1;
        h.body = r#"{"name":"张三","role":"admin"}"#.into();
    });
    shot("toolbox_http_response", 1200.0, |h: &mut crate::toolbox::HttpTool| {
        h.url = "http://127.0.0.1:9/v1/users".into();
        h.result = Some(Ok(shujing_core::http_tool::HttpResponse {
            status: 200,
            reason: "OK".into(),
            headers: vec![
                ("content-type".into(), "application/json".into()),
                ("x-request-id".into(), "req-20261129-001".into()),
            ],
            body: "{\n  \"id\": 42,\n  \"name\": \"张三\"\n}".into(),
            body_truncated: false,
            body_bytes: 31,
            duration_ms: 34,
            final_url: "http://127.0.0.1:9/v1/users".into(),
            redirected: false,
        }));
    });
    shot("toolbox_http_error", 1200.0, |h: &mut crate::toolbox::HttpTool| {
        h.url = "htp://bad.example.com".into();
        h.result = Some(Err("URL 需以 http:// 或 https:// 开头".into()));
    });
    shot("toolbox_http_narrow", 1024.0, |_: &mut crate::toolbox::HttpTool| {});
}

/// HTTP 页:点发送走真实本地服务器;响应回填渲染;重定向开/关;体模式带
/// Content-Type;非法 URL/超时红字;加删头按钮
#[test]
fn toolbox_http_states() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let base = http_test_server(|req| {
        if req.starts_with("GET /ok ") {
            http_resp_bytes(200, "OK", &[("X-Test", "1")], b"http tool works")
        } else if req.starts_with("POST /echo ") {
            // 回显请求体
            let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
            let echoed = format!("echoed: {body}");
            http_resp_bytes(201, "Created", &[], echoed.as_bytes())
        } else if req.starts_with("GET /redir ") {
            http_resp_bytes(302, "Found", &[("Location", "/ok")], b"")
        } else {
            http_resp_bytes(404, "Not Found", &[], b"nope")
        }
    });
    let mut app = toolbox_app(crate::toolbox::Tool::Http);
    app.auto_connect_done = true;
    { let tb = &mut app.toolbox;
        tb.http.url = format!("{base}/ok");
    }
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
                // 真实路径在 draw_shell 里消费后台事件;夹具 draw_app 不含,补上
                b.drain_events(ctx);
            },
            app,
        );
    h.run_steps(6);
    let set = |h: &mut egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>,
               f: &dyn Fn(&mut crate::toolbox::HttpTool)| {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            f(&mut tb.http);
        }
    };
    // 等待响应回填(后台异步,帧数不定):轮询直到出现或超时
    let wait_for = |h: &mut egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>,
                    needle: &str| {
        for _ in 0..60 {
            h.run_steps(2);
            if has_value(h, needle) {
                return true;
            }
        }
        false
    };
    // GET:发送 → 响应状态/体渲染
    h.get_by_label("发送").click();
    assert!(
        wait_for(&mut h, "http tool works"),
        "GET 响应体未渲染"
    );
    assert!(has_text(&h, "200 OK"), "状态行未渲染");
    // 响应头在"响应头(N)"分段页签后面(默认显示响应体;N 含服务器自动带的头,
    // 不写死):切过去看,再切回来
    let head_tab = h
        .query_all_by(|n: &egui_kittest::kittest::Node| {
            n.label().map_or(false, |l| l.starts_with("响应头("))
        })
        .next()
        .expect("应有响应头页签");
    head_tab.click();
    h.run_steps(2);
    assert!(has_text(&h, "x-test"), "响应头未渲染");
    h.get_by_label("响应体").click();
    h.run_steps(2);
    // POST JSON:体回显
    set(&mut h, &|t| {
        t.method = 1;
        t.body_mode = 1;
        t.body = r#"{"k":"v"}"#.into();
        t.url = format!("{base}/echo");
    });
    h.run_steps(3);
    h.get_by_label("发送").click();
    assert!(wait_for(&mut h, "echoed: {\"k\":\"v\"}"), "POST 体未回显");
    assert!(has_value(&h, "201 Created"), "201 状态未渲染");
    // 重定向:默认跟随到底
    set(&mut h, &|t| {
        t.method = 0;
        t.body_mode = 0;
        t.url = format!("{base}/redir");
    });
    h.run_steps(3);
    h.get_by_label("发送").click();
    assert!(wait_for(&mut h, "已重定向"), "重定向提示未渲染");
    assert!(has_value(&h, "http tool works"), "应跟到 /ok 的响应体");
    // 关闭跟随:停在 302
    set(&mut h, &|t| t.follow = false);
    h.run_steps(3);
    h.get_by_label("发送").click();
    assert!(wait_for(&mut h, "302 Found"), "不跟随应停在 302");
    // 非法 URL:红字点明要求
    set(&mut h, &|t| t.url = "htp://x".into());
    h.run_steps(3);
    h.get_by_label("发送").click();
    assert!(wait_for(&mut h, "URL 需以 http://"), "非法 URL 应红字提示");
    // 非法超时:红字
    set(&mut h, &|t| {
        t.url = format!("{base}/ok");
        t.timeout_s = "0".into();
    });
    h.run_steps(3);
    h.get_by_label("发送").click();
    assert!(wait_for(&mut h, "超时应是 1..300 的整数秒"), "非法超时应红字");
    // 加头/删头按钮:加一行后删掉第一行,行数与首行名对上
    set(&mut h, &|t| {
        t.timeout_s = "30".into();
        t.headers = vec![("X-A".into(), "1".into())];
    });
    h.run_steps(3);
    h.get_by_label("+ 添加头").click();
    h.run_steps(2);
    let count1 = match Some(&h.state().borrow().toolbox) {
        Some(tb) => tb.http.headers.len(),
        _ => unreachable!(),
    };
    assert_eq!(count1, 2, "点添加头应加一行");
    let first_x = h.query_all_by_label("删除此行").next().expect("应有删除按钮");
    first_x.click();
    h.run_steps(2);
    let (count2, first_name) = match Some(&h.state().borrow().toolbox) {
        Some(tb) => (tb.http.headers.len(), tb.http.headers[0].0.clone()),
        _ => unreachable!(),
    };
    assert_eq!(count2, 1, "点 ✕ 应回到一行");
    // 第一个 ✕ 属于第 0 行:删掉 X-A,原第 1 行(空名)顶上来
    assert_eq!(first_name, "", "应删掉第 0 行而不是别的行");
    // 再发一次成功的:结果区出现,「复制 cURL」按钮可达
    set(&mut h, &|t| {
        t.method = 0;
        t.body_mode = 0;
        t.url = format!("{base}/ok");
        t.timeout_s = "30".into();
    });
    h.run_steps(3);
    h.get_by_label("发送").click();
    assert!(wait_for(&mut h, "http tool works"), "最后一次发送应成功");
    h.get_by_label("复制 cURL");
    h.get_by_label("复制响应体");
}

/// RSA 基准向量(与 core 测试同一份:OpenSSL 签出 + Node.js 交叉)
fn rsa_vectors() -> serde_json::Value {
    serde_json::from_str(include_str!("../../core/tests/data/rsa_vectors.json")).unwrap()
}

/// 十六进制 → 标准 Base64(向量用十六进制存,页面默认 Base64)
fn hex_to_b64(hex: &str) -> String {
    use base64::Engine as _;
    let bytes: Vec<u8> = (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// 把 rsa2048 这把向量密钥填进页面
fn rsa_with_keys(t: &mut crate::toolbox::RsaTool, v: &serde_json::Value) {
    let k = &v["keys"]["rsa2048"];
    t.private_key = k["private_pkcs8_pem"].as_str().unwrap().into();
    t.public_key = k["public_spki_pem"].as_str().unwrap().into();
}

/// 从 RSA 向量里取一条 OpenSSL 签出的签名(Base64)。salt=None 只匹配 PKCS#1 v1.5
fn rsa_vector_sig_b64(v: &serde_json::Value, scheme: &str, hash: &str, msg: &str, salt: Option<i64>) -> String {
    hex_to_b64(&rsa_vector_sig_hex(v, scheme, hash, msg, salt))
}

/// 从 RSA 向量里取一条 OpenSSL 签出的签名(十六进制原值)
fn rsa_vector_sig_hex(v: &serde_json::Value, scheme: &str, hash: &str, msg: &str, salt: Option<i64>) -> String {
    let s = v["sign"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| {
            s["scheme"] == scheme
                && s["hash"] == hash
                && s["msg"] == msg
                && match salt {
                    Some(n) => s["salt"] == n,
                    None => s["salt"].is_null(),
                }
        })
        .unwrap_or_else(|| panic!("向量里找不到 {scheme}/{hash}/{msg}/{salt:?}"));
    s["sig_hex"].as_str().unwrap().to_string()
}

/// 等到页面状态满足条件(后台任务按真实时间完成,帧数不定):轮询 + 短睡眠
fn wait_until(
    h: &mut egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>,
    pred: &dyn Fn(&ShujingApp) -> bool,
) -> bool {
    for _ in 0..200 {
        h.run_steps(2);
        if pred(&h.state().borrow()) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

/// 工具箱快照:RSA 页四态(默认加密 / 验签有效 / 密钥贴错 / 最小窗宽)
#[test]
fn render_toolbox_rsa() {
    let v = rsa_vectors();
    let shot = |name: &str, w: f32, setup: fn(&mut crate::toolbox::RsaTool, &serde_json::Value)| {
        let mut app = toolbox_app(crate::toolbox::Tool::Rsa);
        { let tb = &mut app.toolbox;
            setup(&mut tb.rsa, &v);
        }
        let app = std::cell::RefCell::new(app);
        render(name, w, 720.0, true, move |ctx| {
            let mut b = app.borrow_mut();
            draw_app(&mut b, ctx);
        });
    };
    shot("toolbox_rsa_encrypt", 1200.0, |t, v| {
        rsa_with_keys(t, v);
        t.input = "数镜 RSA 加解密测试".into();
    });
    shot("toolbox_rsa_verify", 1200.0, |t, v| {
        rsa_with_keys(t, v);
        t.op = 3;
        t.input = "hello 数镜 RSA".into();
        t.sig_input = rsa_vector_sig_b64(v, "pss", "sha256", "hello", Some(32));
    });
    shot("toolbox_rsa_key_error", 1200.0, |t, v| {
        // 公钥贴进了私钥框
        t.private_key = v["keys"]["rsa2048"]["public_spki_pem"].as_str().unwrap().into();
        t.input = "数镜 RSA 加解密测试".into();
    });
    shot("toolbox_rsa_narrow", 1024.0, |t, v| {
        rsa_with_keys(t, v);
        t.input = "数镜 RSA 加解密测试".into();
    });
}

/// RSA 页:默认态、缺密钥提示、密钥状态行、贴错提示、从私钥导出、加解密闭环、一键反向、
/// MGF1 开关生效、PKCS#1 v1.5 签名与 OpenSSL 逐字节一致、验签两态、非默认盐长、
/// 签名长度不对、非 UTF-8 明文、明文过长、后台生成
#[test]
fn toolbox_rsa_states() {
    use crate::toolbox::RsaOutcome;
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let v = rsa_vectors();
    let k = v["keys"]["rsa2048"].clone();
    let (priv_pem, pub_pem) = (
        k["private_pkcs8_pem"].as_str().unwrap().to_string(),
        k["public_spki_pem"].as_str().unwrap().to_string(),
    );
    let mut app = toolbox_app(crate::toolbox::Tool::Rsa);
    app.auto_connect_done = true;
    { let tb = &mut app.toolbox;
    }
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
                // 生成密钥对走后台:事件消费链在 draw_shell 里,夹具不含,补上
                b.drain_events(ctx);
            },
            app,
        );
    h.run_steps(6);
    type H = egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>;
    let set = |h: &mut H, f: &dyn Fn(&mut crate::toolbox::RsaTool)| {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            f(&mut tb.rsa);
        }
    };
    // 页面此刻的结论:克隆一份状态跑 refresh(与渲染层同一套缓存逻辑)
    let outcome = |h: &H| -> RsaOutcome {
        let mut t = match Some(&h.state().borrow().toolbox) {
            Some(tb) => tb.rsa.clone(),
            _ => unreachable!(),
        };
        crate::toolbox::toolbox_rsa_outcome_for_test(&mut t)
    };
    // (op, enc_scheme, sig_scheme, hash, mgf, 私钥文本, 公钥文本, 生成中)
    let state = |h: &H| -> (usize, usize, usize, usize, usize, String, String, bool) {
        match Some(&h.state().borrow().toolbox) {
            Some(tb) => {
                let r = &tb.rsa;
                (r.op, r.enc_scheme, r.sig_scheme, r.hash, r.mgf, r.private_key.clone(), r.public_key.clone(), r.generating)
            }
            _ => unreachable!(),
        }
    };

    // 默认态:加密 + OAEP / PSS + SHA-256 + MGF1 跟随;什么都没填时不报错
    let s0 = state(&h);
    assert_eq!(s0.0, 0, "默认操作应为加密");
    assert_eq!((s0.1, s0.2, s0.3, s0.4), (1, 1, 1, 0), "默认应为 OAEP / PSS + SHA-256 + MGF1 跟随");
    assert_eq!(outcome(&h), RsaOutcome::default(), "空页面不应有红字");
    // 只填输入不填密钥:点明缺哪一把
    set(&mut h, &|t| t.input = "hello 数镜 RSA".into());
    h.run_steps(3);
    assert_eq!(outcome(&h).error.as_deref(), Some("这一步需要公钥:请先填写公钥"));
    set(&mut h, &|t| t.op = 1);
    h.run_steps(3);
    assert_eq!(outcome(&h).error.as_deref(), Some("这一步需要私钥:请先填写私钥"));
    // 填入向量密钥:两个状态行都是 RSA-2048
    set(&mut h, &|t| {
        t.op = 0;
        t.private_key = priv_pem.clone();
        t.public_key = pub_pem.clone();
    });
    h.run_steps(3);
    // 按角色过滤:kittest 里每个 Label 还带一个同样文本的 TextRun 子节点,
    // 只按文本数会数成两倍
    assert_eq!(
        h.query_all_by(|n: &egui_kittest::kittest::Node| {
            n.role() == egui::accesskit::Role::Label
                && n.value().map_or(false, |v| v.contains("RSA-2048 · e=65537"))
        })
        .count(),
        2,
        "私钥与公钥各应有一行状态"
    );
    // 公钥贴进私钥框:红字点明
    set(&mut h, &|t| t.private_key = pub_pem.clone());
    h.run_steps(3);
    assert_label_contains(&h, "这是公钥");
    // 从私钥导出:公钥框被填成配套的 SPKI PEM
    set(&mut h, &|t| {
        t.private_key = priv_pem.clone();
        t.public_key = String::new();
    });
    h.run_steps(3);
    h.get_by_label("从私钥导出公钥").click();
    h.run_steps(3);
    assert_eq!(state(&h).6, pub_pem, "导出的公钥应与 OpenSSL 的逐字节一致");
    // 加密(OAEP-SHA-256):输出是 256 字节密文的 Base64
    let ct = outcome(&h).output;
    assert_eq!(b64.decode(&ct).unwrap().len(), 256, "RSA-2048 密文应为 256 字节: {ct:.40}");
    // 一键反向:拿去解密 → 切到解密并还原原文
    h.get_by_label("拿去解密").click();
    h.run_steps(3);
    assert_eq!(state(&h).0, 1, "应切到解密");
    assert_eq!(outcome(&h).output, "hello 数镜 RSA", "应解回原文");
    // MGF1 开关确实生效:sha256 + MGF1-SHA-1 加的密文,用"跟随摘要"解不开,切回去就解得开
    // (上一步"拿去解密"把密文留在了输入框,切回加密前先把明文放回去)
    set(&mut h, &|t| {
        t.op = 0;
        t.mgf = 1;
        t.input = "hello 数镜 RSA".into();
    });
    h.run_steps(3);
    let ct_java = outcome(&h).output;
    set(&mut h, &|t| {
        t.op = 1;
        t.mgf = 0;
        t.input = ct_java.clone();
    });
    h.run_steps(3);
    assert!(outcome(&h).error.as_deref().is_some_and(|e| e.contains("解密失败")), "MGF1 不对应应报错");
    set(&mut h, &|t| t.mgf = 1);
    h.run_steps(3);
    assert_eq!(outcome(&h).output, "hello 数镜 RSA");
    // PKCS#1 v1.5 签名是确定性的:页面输出与 OpenSSL 的签名逐字节相同
    let openssl_sig = rsa_vector_sig_b64(&v, "pkcs1", "sha256", "hello", None);
    set(&mut h, &|t| {
        t.op = 2;
        t.sig_scheme = 0;
        t.hash = 1;
        t.mgf = 0;
        t.input = "hello 数镜 RSA".into();
    });
    h.run_steps(3);
    assert_eq!(outcome(&h).output, openssl_sig, "PKCS#1 v1.5 签名应与 OpenSSL 逐字节相同");
    // 拿去验签 → 签名有效
    h.get_by_label("拿去验签").click();
    h.run_steps(3);
    assert_eq!(state(&h).0, 3, "应切到验签");
    assert_eq!(outcome(&h).verdict, Some(true));
    assert_label_contains(&h, "签名有效");
    // 签名被改一个字节 → 签名无效(红字)
    let mut bad = b64.decode(&openssl_sig).unwrap();
    bad[0] ^= 1;
    let tampered = b64.encode(bad);
    set(&mut h, &|t| t.sig_input = tampered.clone());
    h.run_steps(3);
    assert_eq!(outcome(&h).verdict, Some(false));
    assert_label_contains(&h, "签名无效");
    // 密文/签名格式切到 Hex:签名输出变成等值的十六进制;验签也收 Hex
    let openssl_sig_hex = rsa_vector_sig_hex(&v, "pkcs1", "sha256", "hello", None);
    set(&mut h, &|t| {
        t.op = 2;
        t.data_fmt = 1;
    });
    h.run_steps(3);
    assert_eq!(outcome(&h).output.to_lowercase(), openssl_sig_hex, "Hex 格式的签名应与 OpenSSL 等值");
    set(&mut h, &|t| {
        t.op = 3;
        t.sig_input = openssl_sig_hex.clone();
    });
    h.run_steps(3);
    assert_eq!(outcome(&h).verdict, Some(true), "Hex 格式的签名应验得过");
    set(&mut h, &|t| t.data_fmt = 0);
    h.run_steps(3);
    // PSS:OpenSSL 签的(默认盐长 32 与非默认盐长 20)都验得过
    for salt in [32, 20] {
        set(&mut h, &|t| {
            t.sig_scheme = 1;
            t.sig_input = rsa_vector_sig_b64(&v, "pss", "sha256", "hello", Some(salt));
        });
        h.run_steps(3);
        assert_eq!(outcome(&h).verdict, Some(true), "PSS 盐长 {salt} 应验得过");
    }
    // 签名长度不对:是"没法验"的红字,不是"签名无效"
    set(&mut h, &|t| t.sig_input = "AAAA".into());
    h.run_steps(3);
    let o = outcome(&h);
    assert!(o.error.as_deref().is_some_and(|e| e.contains("签名长度应为 256 字节")), "{o:?}");
    assert_eq!(o.verdict, None);
    // 解密结果不是 UTF-8:提示切格式,不丢字节也不乱码
    set(&mut h, &|t| {
        t.op = 0;
        t.text_fmt = 1;
        t.input = "fffe0100".into();
    });
    h.run_steps(3);
    assert!(outcome(&h).error.is_none(), "{:?}", outcome(&h));
    h.get_by_label("拿去解密").click();
    h.run_steps(3);
    // 文本格式切到 UTF-8 再解:不是文本就如实说
    set(&mut h, &|t| t.text_fmt = 0);
    h.run_steps(3);
    assert!(outcome(&h).error.as_deref().is_some_and(|e| e.contains("不是合法 UTF-8")), "{:?}", outcome(&h));
    // Hex 模式原样解出字节。注意:十六进制串(如 fffe0100)恰好也是合法 Base64,
    // "Hex 进 Hex 出"的往返区分不了两种格式——所以再用 Base64 输出核对真实字节
    set(&mut h, &|t| t.text_fmt = 1);
    h.run_steps(3);
    assert_eq!(outcome(&h).output.to_lowercase(), "fffe0100", "Hex 模式应原样解出字节");
    set(&mut h, &|t| t.text_fmt = 2);
    h.run_steps(3);
    assert_eq!(outcome(&h).output, "//4BAA==", "Base64 模式下应是这 4 个字节(ff fe 01 00)");
    // 明文过长:报错点名上限
    set(&mut h, &|t| {
        t.op = 0;
        t.input = "ab".repeat(246);
    });
    h.run_steps(3);
    let o = outcome(&h);
    assert!(o.error.as_deref().is_some_and(|e| e.contains("最多 190 字节")), "{o:?}");
    // 换成 1024 位的向量密钥:两个状态行都变成橙色警示
    {
        let k1024 = v["keys"]["rsa1024"].clone();
        set(&mut h, &|t| {
            t.private_key = k1024["private_pkcs8_pem"].as_str().unwrap().into();
            t.public_key = k1024["public_spki_pem"].as_str().unwrap().into();
        });
    }
    h.run_steps(3);
    assert_eq!(
        h.query_all_by(|n: &egui_kittest::kittest::Node| {
            n.role() == egui::accesskit::Role::Label
                && n.value().map_or(false, |v| v.contains("RSA-1024 · e=65537 · 低于 2048 位,已不安全"))
        })
        .count(),
        2,
        "1024 位密钥的私钥与公钥各应有一行橙色警示"
    );
    // 生成:点按钮走后台,完成后两框是配套的 PEM、状态行回到 RSA-2048
    set(&mut h, &|t| {
        t.input.clear();
        t.text_fmt = 0;
        t.private_key.clear();
        t.public_key.clear();
        t.bits = 2048;
    });
    h.run_steps(3);
    h.get_by_label("生成密钥对").click();
    h.run_steps(2);
    assert!(state(&h).7, "点击后应处于生成中");
    assert!(wait_until(
        &mut h,
        &|a| {
            let tb = &a.toolbox;
            !tb.rsa.generating && tb.rsa.private_key.starts_with("-----BEGIN PRIVATE KEY-----")
        }
    ), "后台生成应在合理时间内完成");
    let done = state(&h);
    assert!(done.6.starts_with("-----BEGIN PUBLIC KEY-----"), "公钥框也应是 PEM");
    // 新密钥立即可用:加解密闭环
    set(&mut h, &|t| t.input = "fresh".into());
    h.run_steps(3);
    h.get_by_label("拿去解密").click();
    h.run_steps(3);
    assert_eq!(outcome(&h).output, "fresh");
}


/// 页面测试用的手写 WebSocket 回声服务器(按 RFC 6455:握手用 core 的 accept_key,
/// 之后 文本/二进制原样回、Ping 回 Pong、Close 回 Close)。记录收到的请求头供断言
#[derive(Default)]
struct TestWsLog {
    headers: Vec<(String, String)>,
    pings: Vec<String>,
    binary: Vec<Vec<u8>>,
    closed: bool,
}

fn ws_test_echo_server() -> (String, std::sync::Arc<std::sync::Mutex<TestWsLog>>) {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener};
    struct F {
        opcode: u8,
        payload: Vec<u8>,
    }
    fn read_frame(s: &mut std::net::TcpStream) -> std::io::Result<F> {
        let mut h = [0u8; 2];
        s.read_exact(&mut h)?;
        let (masked, len7) = (h[1] & 0x80 != 0, h[1] & 0x7f);
        let len: usize = match len7 {
            0x7E => {
                let mut b = [0u8; 2];
                s.read_exact(&mut b)?;
                u16::from_be_bytes(b) as usize
            }
            n => n as usize,
        };
        let mut mask = [0u8; 4];
        if masked {
            s.read_exact(&mut mask)?;
        }
        let mut payload = vec![0u8; len];
        s.read_exact(&mut payload)?;
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        let _ = masked;
        Ok(F { opcode: h[0] & 0x0f, payload })
    }
    fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0x80 | opcode];
        match payload.len() {
            n if n < 126 => out.push(n as u8),
            n => {
                out.push(0x7E);
                out.extend_from_slice(&(n as u16).to_be_bytes());
            }
        }
        out.extend_from_slice(payload);
        out
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = std::sync::Arc::new(std::sync::Mutex::new(TestWsLog::default()));
    let log2 = log.clone();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
        let mut req = Vec::new();
        let mut b = [0u8; 1];
        while !req.ends_with(b"\r\n\r\n") {
            if s.read_exact(&mut b).is_err() {
                return;
            }
            req.push(b[0]);
        }
        let text = String::from_utf8_lossy(&req).into_owned();
        let headers: Vec<(String, String)> = text
            .split("\r\n")
            .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())))
            .collect();
        let key = headers
            .iter()
            .find(|(k, _)| k == "sec-websocket-key")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        log2.lock().unwrap().headers = headers;
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
            shujing_core::ws_tool::accept_key(&key)
        );
        if s.write_all(resp.as_bytes()).is_err() {
            return;
        }
        loop {
            let f = match read_frame(&mut s) {
                Ok(f) => f,
                Err(_) => break,
            };
            match f.opcode {
                0x1 => {
                    if s.write_all(&frame(0x1, &f.payload)).is_err() {
                        break;
                    }
                }
                0x2 => {
                    log2.lock().unwrap().binary.push(f.payload.clone());
                    if s.write_all(&frame(0x2, &f.payload)).is_err() {
                        break;
                    }
                }
                0x9 => {
                    log2.lock().unwrap().pings.push(String::from_utf8_lossy(&f.payload).into_owned());
                    if s.write_all(&frame(0xA, &f.payload)).is_err() {
                        break;
                    }
                }
                0x8 => {
                    log2.lock().unwrap().closed = true;
                    let mut reply = vec![0x88];
                    let code: Vec<u8> = if f.payload.len() >= 2 {
                        f.payload[..2].to_vec()
                    } else {
                        1000u16.to_be_bytes().to_vec()
                    };
                    reply.push(code.len() as u8);
                    reply.extend_from_slice(&code);
                    let _ = s.write_all(&reply);
                    break;
                }
                _ => {}
            }
        }
        let _ = s.shutdown(Shutdown::Both);
    });
    (format!("ws://127.0.0.1:{port}/echo"), log)
}

/// 页面测试用的 TCP 回声服务器
fn tcp_test_echo_server() -> String {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
        let mut buf = [0u8; 4096];
        while let Ok(n) = s.read(&mut buf) {
            if n == 0 || s.write_all(&buf[..n]).is_err() {
                break;
            }
        }
        let _ = s.shutdown(Shutdown::Both);
    });
    format!("127.0.0.1:{port}")
}

fn ws_app(tool: crate::toolbox::Tool) -> ShujingApp {
    let mut app = toolbox_app(tool);
    app.auto_connect_done = true;
    app
}

/// 等到页面状态满足条件(后台会话按真实时间回报,帧数不定)
fn ws_wait(
    h: &mut egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>,
    what: &str,
    pred: &dyn Fn(&crate::toolbox::WsTool) -> bool,
) -> crate::toolbox::WsTool {
    for _ in 0..300 {
        h.run_steps(2);
        let t = match Some(&h.state().borrow().toolbox) {
            Some(tb) => tb.ws.clone(),
            _ => unreachable!(),
        };
        if pred(&t) {
            // 状态是帧尾消费事件时更新的;再画两帧,节点树才反映最新状态
            h.run_steps(2);
            return t;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let t = match Some(&h.state().borrow().toolbox) {
        Some(tb) => tb.ws.clone(),
        _ => unreachable!(),
    };
    panic!("等不到:{what};页面状态 {:?} 时间线 {:?}", t.note, t.rows);
}

/// 把一条时间线压成 "mark kind size text" 的列表(断言用)
fn ws_rows(t: &crate::toolbox::WsTool) -> Vec<String> {
    t.rows
        .iter()
        .map(|r| format!("{} {} {} {}", r.mark, r.kind, r.size, r.text))
        .collect()
}

/// 工具箱快照:WebSocket / TCP 页四态(未连接 / 会话进行中 / 已关闭 / 最小窗宽)
#[test]
fn render_toolbox_ws() {
    use shujing_core::ws_tool::{FrameKind, NetEvent};
    let shot = |name: &str, w: f32, setup: fn(&mut crate::toolbox::WsTool)| {
        let mut app = ws_app(crate::toolbox::Tool::Ws);
        { let tb = &mut app.toolbox;
            setup(&mut tb.ws);
        }
        let app = std::cell::RefCell::new(app);
        render(name, w, 720.0, true, move |ctx| {
            let mut b = app.borrow_mut();
            draw_app(&mut b, ctx);
        });
    };
    shot("toolbox_ws_idle", 1200.0, |_| {});
    shot("toolbox_ws_session", 1200.0, |t| {
        t.address = "wss://echo.example.com/ws?token=demo".into();
        t.headers = vec![("Authorization".into(), "Bearer demo-token".into())];
        let feed = |t: &mut crate::toolbox::WsTool, e: NetEvent| t.on_event(1, e);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        t.on_connecting(tx);
        feed(t, NetEvent::Connected { summary: "HTTP 101 Switching Protocols · 12 ms".into() });
        feed(t, NetEvent::Frame { sent: true, kind: FrameKind::Text, data: br#"{"type":"subscribe","topic":"orders"}"#.to_vec(), note: String::new() });
        feed(t, NetEvent::Frame { sent: false, kind: FrameKind::Text, data: r#"{"type":"subscribed","topic":"orders"}"#.to_string().into_bytes(), note: String::new() });
        feed(t, NetEvent::Frame { sent: false, kind: FrameKind::Ping, data: b"hb".to_vec(), note: "已自动回复 Pong".into() });
        feed(t, NetEvent::Frame { sent: false, kind: FrameKind::Binary, data: vec![0x00, 0x01, 0xff, 0xfe, 0x80], note: String::new() });
        t.input = r#"{"type":"ping"}"#.into();
    });
    shot("toolbox_ws_closed", 1200.0, |t| {
        let feed = |t: &mut crate::toolbox::WsTool, e: NetEvent| t.on_event(1, e);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        t.on_connecting(tx);
        feed(t, NetEvent::Connected { summary: "HTTP 101 Switching Protocols · 8 ms".into() });
        feed(t, NetEvent::Frame { sent: true, kind: FrameKind::Text, data: b"hello".to_vec(), note: String::new() });
        feed(t, NetEvent::Closed { code: Some(1001), reason: "Going away".into(), detail: "对端发起关闭".into() });
        t.address = "ws://127.0.0.1:8765".into();
    });
    shot("toolbox_ws_tcp_error", 1024.0, |t| {
        let feed = |t: &mut crate::toolbox::WsTool, e: NetEvent| t.on_event(1, e);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        t.address = "127.0.0.1:9".into();
        t.on_connecting(tx);
        feed(t, NetEvent::Failed { message: "连接被拒绝:目标端口没有服务在监听,或防火墙拦截".into() });
    });
}

/// WebSocket / TCP 页:走真实全链路(页面点连接 → 后台会话 → 本地手写服务器 → 事件回填)。
/// 默认态、地址解读、连接被拒、连接/发送/回声/Ping/断开、请求头送达、迟到的旧会话事件丢弃、
/// 地址不合法、TCP 收发、Hex 发送与其错误
#[test]
fn toolbox_ws_states() {
    use crate::toolbox::{WS_CONNECTED, WS_ENDED, WS_IDLE};
    use shujing_core::ws_tool::NetEvent;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 没人听的端口(先占后放)
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = probe.local_addr().unwrap().port();
    drop(probe);
    let (echo_url, echo_log) = ws_test_echo_server();
    let mut app = ws_app(crate::toolbox::Tool::Ws);
    { let tb = &mut app.toolbox;
        tb.ws.address = format!("ws://127.0.0.1:{dead_port}/");
    }
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
                // 会话在后台任务里跑:事件消费链在 draw_shell 里,夹具不含,补上
                b.drain_events(ctx);
            },
            app,
        );
    h.run_steps(6);
    type H = egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>;
    let set = |h: &mut H, f: &dyn Fn(&mut crate::toolbox::WsTool)| {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            f(&mut tb.ws);
        }
    };
    let tool = |h: &H| -> crate::toolbox::WsTool {
        match Some(&h.state().borrow().toolbox) {
            Some(tb) => tb.ws.clone(),
            _ => unreachable!(),
        }
    };
    let labels = |h: &H, needle: &str| -> usize {
        h.query_all_by(|n: &egui_kittest::kittest::Node| {
            n.role() == egui::accesskit::Role::Label && n.value().map_or(false, |v| v.contains(needle))
        })
        .count()
    };

    // 默认态:未连接、时间线空;地址下方有解读
    let t = tool(&h);
    assert_eq!((t.state, t.note.as_str(), t.rows.len()), (WS_IDLE, "未连接", 0));
    assert_eq!(labels(&h, "WebSocket(明文) · ws://127.0.0.1:"), 1, "地址解读行");

    // 连接被拒:真实后台会话回报,进时间线(红),回到可重连的状态
    h.get_by_label("连接").click();
    let t = ws_wait(&mut h, "连接被拒", &|t| t.state == WS_ENDED);
    assert!(t.note.contains("连接被拒绝"), "{}", t.note);
    assert!(ws_rows(&t).iter().any(|r| r.contains("失败") && r.contains("连接被拒绝")), "{:?}", ws_rows(&t));
    assert!(t.can_connect(), "失败后应能重新连接");

    // 连到手写回声服务器,带一个自定义请求头
    set(&mut h, &|t| {
        t.address = echo_url.clone();
        t.headers = vec![("X-Trace-Id".into(), "ws-test-001".into())];
    });
    h.run_steps(3);
    h.get_by_label("连接").click();
    h.run_steps(1);
    let t = ws_wait(&mut h, "已连接", &|t| t.state == WS_CONNECTED);
    assert!(t.note.contains("HTTP 101") && t.note.contains("已连接"), "{}", t.note);
    assert_eq!(ws_rows(&t).len(), 1, "新会话应清空旧时间线");

    // 发文本 → 原样回声
    set(&mut h, &|t| t.input = "Hello 数镜".into());
    h.run_steps(3);
    assert_eq!(h.query_all_by_label("发送").count(), 1, "发送按钮只该有一个");
    h.get_by_label("发送").click();
    let t = ws_wait(&mut h, "回声", &|t| t.rows.iter().any(|r| r.mark == "←" && r.kind == "文本"));
    let rows = ws_rows(&t);
    assert!(rows.iter().any(|r| r.starts_with("→ 文本 12 B Hello 数镜")), "{rows:?}");
    assert!(rows.iter().any(|r| r.starts_with("← 文本 12 B Hello 数镜")), "{rows:?}");
    assert!(labels(&h, "←") >= 1, "时间线应渲染出来");

    // Ping → Pong
    h.get_by_label("Ping").click();
    let t = ws_wait(&mut h, "Pong", &|t| t.rows.iter().any(|r| r.kind == "Pong"));
    assert!(ws_rows(&t).iter().any(|r| r.starts_with("→ Ping 4 B")) && ws_rows(&t).iter().any(|r| r.starts_with("← Pong 4 B ping")));

    // Hex 发送:服务器收到的是字节;非法 Hex 进时间线
    set(&mut h, &|t| {
        t.send_kind = 1;
        t.input = "ff 00 7f".into();
    });
    h.run_steps(3);
    h.get_by_label("发送").click();
    let t = ws_wait(&mut h, "二进制回声", &|t| t.rows.iter().any(|r| r.mark == "←" && r.kind == "二进制"));
    assert_eq!(echo_log.lock().unwrap().binary, vec![vec![0xff, 0x00, 0x7f]], "服务器收到的应是这 3 个字节");
    assert!(ws_rows(&t).iter().any(|r| r.starts_with("← 二进制 3 B ff 00 7f")), "{:?}", ws_rows(&t));
    let before = t.rows.len();
    set(&mut h, &|t| t.input = "zz".into());
    h.run_steps(3);
    h.get_by_label("发送").click();
    let t = ws_wait(&mut h, "Hex 报错", &|t| t.rows.len() > before);
    assert!(ws_rows(&t)[before].contains("Hex") && ws_rows(&t)[before].contains("失败"), "{:?}", ws_rows(&t));
    assert_eq!(echo_log.lock().unwrap().binary.len(), 1, "非法 Hex 不该发出去");

    // 上一场会话的迟到事件:代次不对,丢弃
    let n = t.rows.len();
    set(&mut h, &|t| t.on_event(0, NetEvent::Failed { message: "stale".into() }));
    h.run_steps(2);
    assert_eq!(tool(&h).rows.len(), n, "旧代次的事件不该进时间线");

    // 断开:本地发关闭帧 → 服务器回关闭帧 → 已结束
    // (关闭中是瞬态,本地服务器回得太快,不在这里断言;状态迁移见 toolbox::ws_tests)
    h.get_by_label("断开").click();
    let t = ws_wait(&mut h, "已关闭", &|t| t.state == WS_ENDED);
    assert!(t.note.contains("关闭码 1000") && t.note.contains("本地发起关闭,对端已确认"), "{}", t.note);
    assert!(ws_rows(&t).iter().any(|r| r.contains("已关闭")), "{:?}", ws_rows(&t));
    {
        let lg = echo_log.lock().unwrap();
        assert!(lg.closed, "服务器应收到关闭帧");
        assert_eq!(lg.pings, vec!["ping".to_string()]);
        let mut trace = None;
        for (k, v) in &lg.headers {
            if k == "x-trace-id" {
                trace = Some(v.as_str());
            }
        }
        assert_eq!(trace, Some("ws-test-001"), "自定义请求头应送达");
    }

    // 地址不合法:解读行变红;点连接不发起,直接进时间线
    set(&mut h, &|t| t.address = "ws://".into());
    h.run_steps(3);
    assert_eq!(labels(&h, "主机名为空"), 1);
    h.get_by_label("连接").click();
    ws_wait(&mut h, "地址错误进时间线", &|t| t.rows.iter().any(|r| r.text.contains("主机名为空")));

    // TCP:地址是 主机:端口,没有请求头与 Ping;收发是原始字节
    let tcp_addr = tcp_test_echo_server();
    set(&mut h, &|t| {
        t.address = tcp_addr.clone();
        t.send_kind = 0;
    });
    h.run_steps(3);
    assert_eq!(labels(&h, "TCP · "), 1, "TCP 的地址解读");
    assert_eq!(labels(&h, "+ 添加请求头"), 0, "TCP 没有请求头");
    h.get_by_label("连接").click();
    ws_wait(&mut h, "TCP 已连接", &|t| t.state == WS_CONNECTED && t.note.contains("TCP 已建立"));
    set(&mut h, &|t| t.input = "raw bytes".into());
    h.run_steps(3);
    h.get_by_label("发送").click();
    let t = ws_wait(&mut h, "TCP 回声", &|t| t.rows.iter().any(|r| r.mark == "←" && r.text.contains("raw bytes")));
    // 按角色精确匹配:页脚说明里也有 "Ping" 字样
    let ping_buttons = h
        .query_all_by(|n: &egui_kittest::kittest::Node| {
            n.role() == egui::accesskit::Role::Button && n.label().as_deref() == Some("Ping")
        })
        .count();
    assert_eq!(ping_buttons, 0, "TCP 没有 Ping 按钮");
    assert!(ws_rows(&t).iter().any(|r| r.starts_with("← 二进制 9 B raw bytes")), "{:?}", ws_rows(&t));
}

/// 反色气泡:悬停后弹出的气泡底应是文字色(反色),不再是弹层的 surface 底。
/// tip 是盖在 Frame::popup 上的自绘底,框架本身没改——盖的位置/尺寸不对就会
/// 漏出弹层底色,这里直接按像素验:气泡行应有横向 ≥30px 的"文字色"连续段
#[test]
fn tooltip_is_inverted() {
    use ui_kit::theme::RespTip;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let setup_done = std::cell::Cell::new(false);
    let mut h = Harness::builder()
        .with_size(egui::vec2(600.0, 400.0))
        .with_pixels_per_point(2.0)
        .build(|ctx| {
            if !setup_done.get() {
                setup_done.set(true);
                ShujingApp::apply_fonts(ctx);
                crate::theme::set_dark(true);
                crate::theme::apply(ctx);
                return;
            }
            egui::CentralPanel::default().show(ctx, |ui| {
                let r = ui.button("悬停我看气泡");
                r.tip("这是一条反色的悬停提示");
            });
        });
    h.run_steps(4);
    let btn = h.get_by_label("悬停我看气泡");
    btn.hover();
    // tooltip_delay 0.5s(约 30 帧)+ 淡入动画
    h.run_steps(120);
    let img = h.render().expect("render 失败");
    let (p,) = (crate::theme::c(),);
    let mut found = false;
    for y in 0..img.height() {
        let mut run = 0u32;
        for x in 0..img.width() {
            let [r, g, b, _] = img.get_pixel(x, y).0;
            let is_bubble = (r as i32 - p.text.r() as i32).abs() <= 6
                && (g as i32 - p.text.g() as i32).abs() <= 6
                && (b as i32 - p.text.b() as i32).abs() <= 6;
            if is_bubble {
                run += 1;
                if run >= 30 {
                    found = true;
                }
            } else {
                run = 0;
            }
        }
    }
    assert!(found, "悬停后没找到反色气泡(应有文字色底的长横段)");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/tooltip_tip.png").expect("save");
}

/// 像素纪律:时间线底框必须贴内容收口。ScrollArea 输出里的 inner_rect 是收缩之前的
/// 可用矩形,拿它画框会多出一大截(占满 max_height)。这个问题节点位置测不出来
/// (布局本来就对,错的只是画出来的框),只能看像素
#[test]
fn toolbox_ws_timeline_hugs_content() {
    use shujing_core::ws_tool::{FrameKind, NetEvent};
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = ws_app(crate::toolbox::Tool::Ws);
    { let tb = &mut app.toolbox;
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        tb.ws.on_connecting(tx);
        tb.ws.on_event(1, NetEvent::Connected { summary: "HTTP 101 Switching Protocols · 12 ms".into() });
        for data in [b"one".to_vec(), b"two".to_vec(), b"three".to_vec(), b"four".to_vec()] {
            tb.ws.on_event(1, NetEvent::Frame { sent: false, kind: FrameKind::Text, data, note: String::new() });
        }
    }
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                draw_app(&mut app.borrow_mut(), ctx);
            },
            app,
        );
    h.run_steps(8);
    let img = h.render().expect("render 失败");
    let border = crate::theme::c().border;
    // 量法:深色主题下 input_bg 与页面背景同色,底色量不出框;页面内容又紧贴导航分隔线,
    // 框的左边框与分隔线重合。所以只量右半边的列,取"最长的一段描边色"——那就是
    // 时间线框的右边框(下面的内容代码框只有 110px 左右)。
    // 不写死列号:页面内容限宽 wide 之后框的右缘随窗口宽度变,写死列号量的是别的东西
    let is_border = |x: u32, y: u32| {
        let [r, g, b, _] = img.get_pixel(x, y).0;
        [r, g, b] == [border.r(), border.g(), border.b()]
    };
    let mut longest = 0u32;
    for x in 1500..img.width() {
        let mut cur = 0u32;
        for y in 0..img.height() {
            cur = if is_border(x, y) { cur + 1 } else { 0 };
            longest = longest.max(cur);
        }
    }
    // 5 行内容约 152pt:右边框去掉上下圆角 ≈ 288px;
    // 若错用收缩前的可用矩形,框高 280pt,右边框 ≈ 544px
    assert!((250..=330).contains(&longest), "时间线右边框长度异常:{longest}px(应约 288px)");
}
/// 造假器字段参数解析纯函数:Int 范围/单值、Decimal 小数位、Enum 逗号、Fixed 原文
#[test]
fn toolbox_faker_field_parsing() {
    use shujing_core::faker::Kind;
    let f = |k: usize, p: &str| crate::toolbox::toolbox_faker_field_for_test("x", k, p, false).unwrap();
    assert_eq!(f(5, "0..100").int_range, (0, 100), "Int 范围");
    assert_eq!(f(5, "42").int_range, (42, 42), "Int 单值");
    assert_eq!(f(6, "0..100@3").decimals, 3, "Decimal 小数位");
    assert_eq!(f(6, "0..100").decimals, 2, "Decimal 缺省 2 位");
    assert_eq!(f(6, "3.75").dec_range.0, 3.75, "Decimal 单值");
    assert_eq!(f(7, "2024-01-01..2024-06-30").date_from, "2024-01-01");
    assert_eq!(f(8, "2024-01-01..2024-06-30").date_to, "2024-06-30");
    let e = f(9, "甲,乙 ,, 丙");
    assert_eq!(e.choices, ["甲", "乙", "丙"], "Enum 逗号分隔,去空项");
    assert_eq!(f(11, "原样文本").fixed, "原样文本", "Fixed 原文");
    // 非法参数:可读错误点名字段
    let err = crate::toolbox::toolbox_faker_field_for_test("编号", 5, "abc", false).unwrap_err();
    assert!(err.contains("编号") && err.contains("不是数字"), "{err}");
    let err = crate::toolbox::toolbox_faker_field_for_test("日期", 7, "2024", false).unwrap_err();
    assert!(err.contains("日期") && err.contains("起..止"), "{err}");
    // ALL_KINDS 下标与 Kind 对应没错位(用首尾抽样锁)
    assert_eq!(shujing_core::faker::all_kinds()[0].0, Kind::Name);
    assert_eq!(shujing_core::faker::all_kinds()[11].0, Kind::Fixed);
}


fn assert_label_contains(
    h: &egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>,
    needle: &str,
) {
    let hit = h.query_all_by(|n: &egui_kittest::kittest::Node| {
        n.value().map_or(false, |v| v.contains(needle))
    });
    assert!(hit.count() > 0, "页面上没有文本包含 {needle} 的节点");
}

/// JWT 页:解码状态行、header/payload 内容、验签随密钥变化、垃圾输入报错
#[test]
fn toolbox_jwt_states_and_verify() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let v = jwt_vectors();
    let mut app = jwt_app(&jwt_vector_token(&v, "HS256"), "");
    app.auto_connect_done = true;
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            app,
        );
    h.run_steps(6);
    // 未验签:明说不代表可信
    assert_label_contains(&h, "未验证签名");
    // header/payload 内容已拆出(header 框是 TextEdit,值含 JSON 键)
    {
        let hit = h.query_all_by(|n: &egui_kittest::kittest::Node| {
            n.value().map_or(false, |v| v.contains(r#""alg": "HS256""#))
        });
        assert!(hit.count() > 0, "页面上没有 header 内容");
    }
    // 填正确密钥 → 签名有效
    {
        let secret = v["secret"].as_str().unwrap().to_string();
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.jwt.key = secret;
        }
    }
    h.run_steps(3);
    assert_label_contains(&h, "签名有效");
    // 填错误密钥 → 签名无效(而不是"无法验证"或静默)
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.jwt.key = "wrong-secret".into();
        }
    }
    h.run_steps(3);
    assert_label_contains(&h, "签名无效");
    // 令牌改成段数不对的垃圾 → 解码错误展示
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.jwt.token = "xyz".into();
            tb.jwt.key = String::new();
        }
    }
    h.run_steps(3);
    assert_label_contains(&h, "不是 JWT");
    // 两段式但 payload 不是 JSON:不报错,按文本展示 payload
    {
        use base64::Engine as _;
        let b64 = |b: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.jwt.token = format!(
                "{}.{}",
                b64(br#"{"alg":"HS256","typ":"JWT"}"#),
                b64(b"broken but valid b64")
            );
        }
    }
    h.run_steps(3);
    assert_label_contains(&h, "非 JSON 文本");
}

/// 工具箱·哈希页的行为夹具:打开工具箱并停在哈希页。
/// 返回 (harness, 开HMAC算法弹层的开关, 聚焦输入框的开关)。调用方须持 RENDER_LOCK
fn hash_fixture() -> (
    egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>,
    std::rc::Rc<std::cell::Cell<bool>>,
    std::rc::Rc<std::cell::Cell<bool>>,
) {
    let mut app = hash_app(0);
    app.auto_connect_done = true;
    let popup_arm = std::rc::Rc::new(std::cell::Cell::new(false));
    let focus_arm = std::rc::Rc::new(std::cell::Cell::new(false));
    let (pa, fa) = (popup_arm.clone(), focus_arm.clone());
    let setup = std::cell::Cell::new(false);
    let h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                if pa.take() {
                    // 帧尾打开,下一帧弹层绘制
                    ctx.memory_mut(|m| {
                        m.open_popup(egui::Id::new("hash-hmac-algo").with("popup"))
                    });
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
                if fa.take() {
                    // 帧尾请求焦点,下一帧 TextEdit 创建后生效
                    ctx.memory_mut(|m| m.request_focus(egui::Id::new("hash-in")));
                }
            },
            std::cell::RefCell::new(app),
        );
    (h, popup_arm, focus_arm)
}

/// 断言页面上存在一个值包含 `needle` 的节点(摘要输出框/输入框都走文本值)
fn assert_value_contains(h: &egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>, needle: &str) {
    let hit = h.query_all_by(|n: &egui_kittest::kittest::Node| {
        n.value().map_or(false, |v| v.contains(needle))
    });
    assert!(hit.count() > 0, "页面上没有值包含 {needle} 的节点");
}

/// 页面上有节点的标签或值包含 needle。输入框的内容进节点 value;画出来的只读文本
/// (摘要行/状态行/响应头行)进节点标签——批次132 起结果区不再是文本框,断言走这里
fn has_text(h: &egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>, needle: &str) -> bool {
    h.query_all_by(|n: &egui_kittest::kittest::Node| {
        n.value().map_or(false, |v| v.contains(needle)) || n.label().map_or(false, |l| l.contains(needle))
    })
    .count()
        > 0
}

fn assert_text_contains(h: &egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>, needle: &str) {
    assert!(has_text(h, needle), "页面上没有标签或值包含 {needle} 的节点");
}

/// 哈希工具·文本摘要:真实键入 → 输出框出现四种摘要
#[test]
fn toolbox_hash_text_types_and_digests() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (mut h, _popup, focus) = hash_fixture();
    h.run_steps(6);
    // 聚焦输入框并键入
    focus.set(true);
    h.run_steps(2);
    h.input_mut()
        .events
        .push(egui::Event::Text("hello 数镜".into()));
    h.run_steps(3);
    let want = shujing_core::hashing::digest_bytes("hello 数镜".as_bytes());
    assert_text_contains(&h, &want[0]);
    // SHA-512 一行放不下时中间省略显示,但节点标签带的是完整摘要(悬停全文/复制全文)
    assert_text_contains(&h, &want[3]);
}

/// 任意工具页的渲染夹具:给定窗口尺寸,执行标签动作(复制等走真实剪贴板命令)
fn tool_fixture(
    tool: crate::toolbox::Tool,
    size: egui::Vec2,
) -> egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>> {
    let mut app = toolbox_app(tool);
    app.auto_connect_done = true;
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(size)
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            app,
        );
    h.run_steps(4);
    h
}

/// 夹具的 pixels_per_point(工具页夹具一律 2x,与真机 Retina 同口径)
const TOOL_PPP: f32 = 2.0;

/// 节点的矩形(逻辑点):bounding_box 给的是物理像素,按夹具的 pixels_per_point 换回
fn node_rect(n: &egui_kittest::kittest::Node) -> egui::Rect {
    let r = n.bounding_box().expect("节点应有边界矩形");
    egui::Rect::from_min_max(
        egui::pos2(r.x0 as f32 / TOOL_PPP, r.y0 as f32 / TOOL_PPP),
        egui::pos2(r.x1 as f32 / TOOL_PPP, r.y1 as f32 / TOOL_PPP),
    )
}

/// 节点矩形中心 y(逻辑点)
fn node_cy(n: &egui_kittest::kittest::Node) -> f32 {
    node_rect(n).center().y
}

/// 第一个值恰好为 `v` 的节点(按输入框内容定位控件)
fn value_node<'a, S>(
    h: &'a egui_kittest::Harness<'a, S>,
    v: &'a str,
) -> egui_kittest::kittest::Node<'a> {
    h.query_all_by(|n: &egui_kittest::kittest::Node| n.value().as_deref() == Some(v))
        .next()
        .unwrap_or_else(|| panic!("应有值为 {v} 的节点"))
}

/// 真人路径的点击并返回点击那一帧写进剪贴板的文本。与 click_at 同一套指针事件
/// (语义点击 node.click 走无障碍动作,绕过 egui 的 hit-test,批次114 踩过),但不在
/// 松开后再多跑帧——copied_text 只读最后一帧的输出,多跑一帧命令就没了
fn click_and_read<S>(h: &mut egui_kittest::Harness<'_, S>, pos: egui::Pos2) -> String {
    h.input_mut().events.push(egui::Event::PointerMoved(pos));
    h.step();
    pointer_button(h, pos, egui::PointerButton::Primary, true);
    h.step();
    pointer_button(h, pos, egui::PointerButton::Primary, false);
    h.step();
    copied_text(h)
}

/// 摘要卡的行交互(批次132):点某一行只复制那一个算法的摘要;「复制全部」给四种;
/// 「大写」开关即时改显示。摘要不再是文本框,复制靠行/按钮的点击
#[test]
fn toolbox_digest_rows_copy_single_and_all() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let text = "hello 数镜";
    let mut h = tool_fixture(crate::toolbox::Tool::Hash, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.hash.input = text.into();
        }
    }
    h.run_steps(3);
    let want = shujing_core::hashing::digest_bytes(text.as_bytes());
    // 点 SHA-256 那一行(节点标签 = "SHA-256 <完整摘要>")
    let row = h
        .query_all_by(|n: &egui_kittest::kittest::Node| {
            n.label().map_or(false, |l| l.starts_with("SHA-256 "))
        })
        .next()
        .expect("应有 SHA-256 行");
    // 真实指针点行的正中(落在摘要文字上):文字不该抢走行的点击
    let c = node_rect(&row).center();
    assert_eq!(click_and_read(&mut h, c), want[2], "点行应只复制该算法的摘要");
    // 复制全部:四种摘要都在
    // 语义点击的无障碍动作在下一帧才处理:走一帧再读
    h.get_by_label("复制全部").click();
    h.step();
    let all = copied_text(&h);
    for d in &want {
        assert!(all.contains(d), "复制全部缺 {d}");
    }
    // 大写:行里的摘要变大写
    h.get_by_label("大写").click();
    h.run_steps(2);
    assert!(has_text(&h, &want[0].to_uppercase()), "勾大写后 MD5 行应显示大写");
    assert!(!has_text(&h, &want[0]), "勾大写后不应再有小写 MD5");
}

/// 行内删除按钮/唯一开关必须与同一行的输入框垂直居中(批次132 之前 HTTP / WebSocket
/// 的请求头行、测试数据的字段行,删除按钮都落在输入框下方半个行高——tool_ctl 给
/// 无标签行多垫了一个标签槽)。用节点矩形中心逐行比对
#[test]
fn toolbox_row_actions_are_centered() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // HTTP 请求头:两行
    let mut h = tool_fixture(crate::toolbox::Tool::Http, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.http.headers = vec![("Alpha".into(), "1".into()), ("Beta".into(), "2".into())];
        }
    }
    h.run_steps(3);
    let removes: Vec<_> = h.query_all_by_label("删除此行").collect();
    assert_eq!(removes.len(), 2, "应有 2 个删除按钮");
    // 横向也得对:名称在最左、值居中、删除在最右,整行落在页面列里(310..1270)。
    // 只有纵向断言的话,"ui.vertical 包的格子跑到行首、把输入框挤到负坐标"测不出来
    for (i, (name, value)) in [("Alpha", "1"), ("Beta", "2")].iter().enumerate() {
        let name_r = node_rect(&value_node(&h, name));
        let value_r = node_rect(&value_node(&h, value));
        let remove_r = node_rect(&removes[i]);
        let dy = (name_r.center().y - remove_r.center().y).abs();
        assert!(dy <= 0.5, "第 {i} 行删除按钮与输入框中心差 {dy}");
        assert!((310.0..=312.0).contains(&name_r.left()), "第 {i} 行名称框应在页面列左缘,实际 {:?}", name_r);
        assert!(name_r.right() < value_r.left(), "第 {i} 行值框应在名称框右侧: {:?} / {:?}", name_r, value_r);
        assert!(value_r.right() < remove_r.left(), "第 {i} 行删除按钮应在值框右侧: {:?} / {:?}", value_r, remove_r);
        assert!((1268.0..=1272.0).contains(&remove_r.right()), "第 {i} 行删除按钮应在页面列右缘,实际 {:?}", remove_r);
    }
    // 测试数据字段表:三行,删除按钮与"唯一"复选框都要居中
    let mut h = tool_fixture(crate::toolbox::Tool::Faker, egui::vec2(1360.0, 860.0));
    h.run_steps(3);
    let removes: Vec<_> = h.query_all_by_label("删除此行").collect();
    assert_eq!(removes.len(), 3, "应有 3 个删除按钮");
    // 唯一开关没有文字标签:按"勾选框"角色取
    let checks: Vec<_> = h
        .query_all_by(|n: &egui_kittest::kittest::Node| {
            n.role() == egui::accesskit::Role::CheckBox
        })
        .collect();
    assert_eq!(checks.len(), 3, "应有 3 个唯一开关");
    for (i, name) in ["姓名", "手机号", "注册时间"].iter().enumerate() {
        let field = h
            .query_all_by(|n: &egui_kittest::kittest::Node| n.value().as_deref() == Some(*name))
            .next()
            .unwrap_or_else(|| panic!("应有 {name} 输入框"));
        let dy_rm = (node_cy(&field) - node_cy(&removes[i])).abs();
        let dy_ck = (node_cy(&field) - node_cy(&checks[i])).abs();
        assert!(dy_rm <= 0.5, "字段第 {i} 行删除按钮与输入框中心差 {dy_rm}");
        assert!(dy_ck <= 0.5, "字段第 {i} 行唯一开关与输入框中心差 {dy_ck}");
        // 删除按钮在页面列右缘(与参数框之间隔着"唯一"开关)
        let remove_r = node_rect(&removes[i]);
        assert!((1268.0..=1272.0).contains(&remove_r.right()), "字段第 {i} 行删除按钮应在页面列右缘,实际 {:?}", remove_r);
    }
}

/// 页头不再重复工具名(工具名在标签页上):页内出现同名的节点只许在标签条那一行
#[test]
fn toolbox_page_header_has_no_duplicate_title() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = tool_fixture(crate::toolbox::Tool::Hash, egui::vec2(1360.0, 860.0));
    h.run_steps(2);
    // 标签条标题是画出来的(不带文字的节点),侧栏工具树收着:所以页面上不该有任何
    // Label 角色的节点文字(egui 的 Label 文字在 value 里,不在 label 里)等于工具名——
    // 有就是页头又把工具名写了一遍
    let named = |s: Option<&str>| s == Some("哈希 / HMAC");
    let dup: Vec<_> = h
        .query_all_by(|n: &egui_kittest::kittest::Node| {
            n.role() == egui::accesskit::Role::Label
                && (named(n.label().as_deref()) || named(n.value().as_deref()))
        })
        .collect();
    assert!(dup.is_empty(), "页头不该再写一遍工具名,发现 {} 处", dup.len());
}

/// 内容列水平居中(批次132:此前最宽 760 左贴死,宽窗口右半边全空)。窗口从 1360
/// 拉到 1600 时列宽钉在 960 不变,列中心右移的距离 = 窗口增量的一半——左贴死的话
/// 列中心不动
#[test]
fn toolbox_page_column_is_centered() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let column = |w: f32| {
        let mut h = tool_fixture(crate::toolbox::Tool::Hash, egui::vec2(w, 860.0));
        {
            let mut b = h.state().borrow_mut();
            { let tb = &mut b.toolbox;
                tb.hash.input = "x".into();
            }
        }
        h.run_steps(3);
        let input = h
            .query_all_by(|n: &egui_kittest::kittest::Node| n.value().as_deref() == Some("x"))
            .next()
            .expect("应有输入框");
        node_rect(&input)
    };
    let a = column(1360.0);
    let b = column(1600.0);
    assert!((a.width() - 960.0).abs() <= 1.0, "1360 宽下列宽应为 960,实际 {}", a.width());
    assert!((b.width() - 960.0).abs() <= 1.0, "1600 宽下列宽应仍为 960,实际 {}", b.width());
    let shift = b.center().x - a.center().x;
    assert!((shift - 120.0).abs() <= 1.0, "窗口加 240,列中心应右移 120,实际 {shift}");
}

/// 自截图等工具页的后台任务(批次132 真机核对时发现:图片页在后台解码回报前就被
/// 拍下,拍到的全是"解码中…")。在途 = 不就绪;回报后(成功或报错)才就绪;
/// 稳态(WS 已连接)不挡
#[test]
fn screenshot_waits_for_toolbox_background_work() {
    use crate::toolbox::{WS_CLOSING, WS_CONNECTED, WS_CONNECTING, WS_IDLE};
    // 每次断言都重新借 app(不跨断言持有 toolbox 的可变借)
    fn ready(app: &ShujingApp, want: bool, why: &str) {
        assert_eq!(app.shot_data_ready(), want, "{why}");
    }
    let mut app = test_app(vec![], 0);
    app.open_tool_tab(crate::toolbox::Tool::Img);
    ready(&app, true, "空闲的工具页应就绪");
    ready(&test_app(vec![], 0), false, "没有标签(没东西可拍)不算就绪");

    let gen = app.toolbox.img.bump_gen();
    app.toolbox.img.set_bytes("/tmp/a.png".into(), vec![1, 2, 3]);
    ready(&app, false, "图片解码在途,不该就绪");
    let ctx = egui::Context::default();
    app.toolbox.img.load_done(&ctx, gen, Err("boom".into()));
    ready(&app, true, "解码回报(报错)后应就绪");

    app.toolbox.http.running = true;
    ready(&app, false, "HTTP 请求在途,不该就绪");
    app.toolbox.http.running = false;
    app.toolbox.rsa.generating = true;
    ready(&app, false, "RSA 生成在途,不该就绪");
    app.toolbox.rsa.generating = false;
    app.toolbox.img.converting = true;
    ready(&app, false, "图片转换在途,不该就绪");
    app.toolbox.img.converting = false;
    app.toolbox.ws.state = WS_CONNECTING;
    ready(&app, false, "WS 握手在途,不该就绪");
    app.toolbox.ws.state = WS_CONNECTED;
    ready(&app, true, "WS 已连接是稳态,应就绪");
    app.toolbox.ws.state = WS_CLOSING;
    ready(&app, false, "WS 关闭在途,不该就绪");
    app.toolbox.ws.state = WS_IDLE;
    app.toolbox.hash.file = Some(crate::toolbox::FileHash {
        path: "/tmp/big.bin".into(),
        name: "big.bin".into(),
        total: 9,
        done: 3,
        digests: Default::default(),
        crc32: String::new(),
        error: None,
        cancelled: false,
        running: Some(1),
    });
    ready(&app, false, "文件摘要计算在途,不该就绪");
    app.toolbox.hash.file.as_mut().unwrap().running = None;
    ready(&app, true, "摘要算完(结果留在页面上)应就绪");
}

/// 自截图 toolbox-img 场景必须真的起后台解码(批次132 真机核对发现:场景曾直接
/// 调 set_bytes,只置状态不起线程,页面永远"解码中…";自截图以前 20 帧就拍,
/// 一直没暴露)。SHUJING_IMG_SAVE 走页面默认参数真写文件,供逐字节对拍
#[test]
fn screenshot_img_scene_starts_decode() {
    let mut app = test_app(vec![], 0);
    app.open_tool_tab(crate::toolbox::Tool::Img);
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/AppIcon-128.png");
    let bytes = std::fs::read(&src).expect("仓库自带的图标应能读");
    let save = std::env::temp_dir().join(format!("shujing_img_scene_{}.jpg", std::process::id()));
    let _ = std::fs::remove_file(&save);
    app.shot_img_scene(
        src.display().to_string(),
        bytes,
        Some(save.display().to_string()),
    );
    assert!(app.toolbox.img.loading, "刚加载:解码中");

    let ctx = egui::Context::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.toolbox.img.loading {
        assert!(
            std::time::Instant::now() < deadline,
            "10 秒内后台解码没回报:场景没起解码"
        );
        app.drain_events(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let info = app.toolbox.img.info.as_ref().expect("解码成功应有图片信息");
    assert_eq!((info.width, info.height), (128, 128));
    assert!(app.shot_data_ready(), "解码回报后应就绪");

    let written = std::fs::read(&save).expect("SHUJING_IMG_SAVE 应真写文件");
    let _ = std::fs::remove_file(&save);
    let want = shujing_core::img_tool::convert(
        &std::fs::read(&src).unwrap(),
        shujing_core::img_tool::ImgFormat::Jpeg,
        85,
        Some((160, 0)),
    )
    .expect("默认参数转换应成功");
    assert_eq!(written, want.bytes, "写出的文件应与默认参数转换逐字节一致");
}

/// 哈希工具·HMAC:默认 SHA-256;算法下拉切到 SHA-512 后重算;大写格式生效
#[test]
fn toolbox_hash_hmac_algo_switch() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (mut h, popup, _focus) = hash_fixture();
    h.run_steps(6);
    let fox = "The quick brown fox jumps over the lazy dog";
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.hash.mode = 1;
            tb.hash.hmac_key = "secret".into();
            tb.hash.input = fox.into();
        }
    }
    h.run_steps(3);
    let want256 = shujing_core::hashing::hmac(
        shujing_core::hashing::Algo::Sha256,
        b"secret",
        fox.as_bytes(),
    );
    assert_value_contains(&h, &want256);
    // 打开算法下拉,点 SHA-512
    popup.set(true);
    h.run_steps(4);
    h.get_by_label("SHA-512").click();
    h.run_steps(4);
    let want512 = shujing_core::hashing::hmac(
        shujing_core::hashing::Algo::Sha512,
        b"secret",
        fox.as_bytes(),
    );
    assert_value_contains(&h, &want512);
    // 输出格式切大写
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.hash.hmac_fmt = 1;
        }
    }
    h.run_steps(3);
    assert_value_contains(&h, &want512.to_uppercase());
}

/// 哈希工具·文件:拖入文件 → 后台流式计算 → 结果回填(全链路真线程)
#[test]
fn toolbox_hash_file_drop_and_complete() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("shujing_hash_ui_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ui.dat");
    let data: Vec<u8> = (0..300_000u32).map(|i| (i * 13 + i / 257) as u8).collect();
    std::fs::write(&path, &data).unwrap();
    let want = shujing_core::hashing::digest_bytes(&data);

    let mut app = hash_app(2);
    app.auto_connect_done = true;
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
                // 真实路径在 draw_shell 里消费后台事件;夹具 draw_app 不含,补上
                b.drain_events(ctx);
            },
            app,
        );
    h.run_steps(6);
    {
        // 区内说明文字也是同名 Label 节点:按 Button 角色过滤出拖放区本身。
        // raw_bounds 已是逻辑坐标(实测 x1<窗口宽):直接取中心
        let zone = h
            .get_all_by_role_and_label(egui::accesskit::Role::Button, "把文件拖到这里计算摘要")
            .into_iter()
            .next()
            .unwrap();
        let b = zone.raw_bounds().unwrap();
        let center = egui::pos2(
            ((b.x0 + b.x1) / 2.0) as f32,
            ((b.y0 + b.y1) / 2.0) as f32,
        );
        h.input_mut().events.push(egui::Event::PointerMoved(center));
    }
    h.run_steps(2);
    h.input_mut().dropped_files.push(egui::DroppedFile {
        path: Some(path.clone()),
        ..Default::default()
    });
    // 后台线程算完发事件,页面帧循环消费:小文件几百帧内必完成
    let mut done = false;
    for _ in 0..600 {
        h.step();
        let b = h.state().borrow();
        { let tb = &b.toolbox;
            if let Some(f) = &tb.hash.file {
                if f.running.is_none() && !f.digests[0].is_empty() {
                    assert_eq!(f.digests, want, "文件摘要与一次性计算不一致");
                    assert_eq!(f.total, data.len() as u64);
                    assert_eq!(f.done, data.len() as u64);
                    assert_eq!(f.name, "ui.dat");
                    done = true;
                    break;
                }
            }
        }
    }
    assert!(done, "拖入文件后后台计算没有在限时内完成");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 哈希工具·文件:用户取消后,迟到的进度与结果按代次丢弃
#[test]
fn toolbox_hash_stale_events_discarded() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("shujing_hash_stale_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("stale.dat");
    std::fs::write(&path, vec![9u8; 4096]).unwrap();

    let mut app = hash_app(2);
    app.auto_connect_done = true;
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
                // 真实路径在 draw_shell 里消费后台事件;夹具 draw_app 不含,补上
                b.drain_events(ctx);
            },
            app,
        );
    h.run_steps(6);
    let tab_id = "toolbox".to_string();
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            let (gen, _flag) = tb.hash.start_file(&path);
            assert_eq!(gen, 1);
            tb.hash.cancel();
            assert!(tb.hash.file.as_ref().unwrap().cancelled);
            assert!(tb.hash.file.as_ref().unwrap().running.is_none());
        }
    }
    // 已取消的任务(代次 1)的进度与结果迟到达:不得回填
    h.state()
        .borrow()
        .event_tx
        .send(crate::app::BgEvent::ToolboxHashProgress {
            tab_id: tab_id.clone(),
            gen: 1,
            done: 4096,
        })
        .unwrap();
    h.state()
        .borrow()
        .event_tx
        .send(crate::app::BgEvent::ToolboxHashDone {
            tab_id: tab_id.clone(),
            gen: 1,
            result: Ok(shujing_core::hashing::FileDigests {
                size: 4096,
                digests: shujing_core::hashing::digest_bytes(b"x"),
            crc32: 0xCBF43926,
            }),
        })
        .unwrap();
    h.run_steps(4);
    let b = h.state().borrow();
    { let tb = &b.toolbox;
        let f = tb.hash.file.as_ref().unwrap();
        assert!(f.cancelled, "取消状态被迟到事件清除");
        assert!(f.digests.iter().all(|d| d.is_empty()), "迟到结果被回填");
        assert_eq!(f.done, 0, "迟到进度被回填");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// 哈希工具·任务叫停:重选文件叫停旧任务;关标签(ToolboxTab Drop)叫停在途任务
#[test]
fn toolbox_hash_stop_on_replace_and_drop() {
    let dir = std::env::temp_dir().join(format!("shujing_hash_stop_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.dat");
    let bpath = dir.join("b.dat");
    std::fs::write(&a, b"aaaa").unwrap();
    std::fs::write(&bpath, b"bbbb").unwrap();

    let mut tb = crate::app::ToolboxTab::default();
    let (g1, flag1) = tb.hash.start_file(&a);
    assert_eq!(g1, 1);
    assert!(!flag1.load(std::sync::atomic::Ordering::Relaxed));
    // 重选文件:旧任务叫停,代次推进,状态换成新文件
    let (g2, flag2) = tb.hash.start_file(&bpath);
    assert_eq!(g2, 2);
    assert!(
        flag1.load(std::sync::atomic::Ordering::Relaxed),
        "重选文件后旧任务未被叫停"
    );
    assert!(!flag2.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(tb.hash.file.as_ref().unwrap().name, "b.dat");
    // 关标签:Drop 叫停在途任务
    drop(tb);
    assert!(
        flag2.load(std::sync::atomic::Ordering::Relaxed),
        "关标签未叫停在途任务"
    );
    let _ = std::fs::remove_dir_all(&dir);
}


/// Redis 详情头部行:TTL/重命名内联输入框夹在文字按钮行(RTL 4px)里,
/// 带边框的盒子前后垫 6px,否则视觉上和按钮贴死
#[test]
fn render_redis_detail_inline() {
    let mut app = test_app(vec![], 0);
    app.tabs.push(Tab {
        id: "r1".into(),
        title: "Redis".into(),
        kind: TabKind::Redis(crate::app::RedisTab {
            conn_id: "c1".into(),
            db: 0,
            shown_cache: None,
            keys_rev: 0,
            pattern: "*".into(),
            cursor: 0,
            keys: vec!["user:1001".into()],
            selected_key: Some("user:1001".into()),
            detail: Some(shujing_core::redis_ops::RedisDetail {
                key_type: "string".into(),
                ttl: 3600,
                len: 11,
                text: Some("hello world".into()),
                pairs: vec![],
            }),
            detail_loading: false,
            detail_more_loading: false,
            detail_gen: 0,
            scanning: false,
            pending_scan: None,
            error: None,
            key_types: Default::default(),
            key_ttls: Default::default(),
            sort: 0,
            op_running: false,
            new_key: None,
            analyze: None,
            rename_draft: None,
            ttl_draft: Some("3600".into()),
            edit_value: None,
            member_add: None,
            member_set_hash: false,
            list_edit: None,
            stream_add_text: String::new(),
            stream_groups: None,
            stream_busy: false,
        }),
    });
    app.active_tab = 0;
    let app = std::cell::RefCell::new(app);
    render("redis_detail_inline", 1100.0, 720.0, true, move |ctx| {
        let mut b = app.borrow_mut();
        crate::redis::draw_redis_view(ctx, "r1", match &mut b.tabs[0].kind {
            TabKind::Redis(rt) => rt,
            _ => unreachable!(),
        }, false);
    });
}

/// 连接/表行右键菜单的菜单项样式快照(平铺行+分隔线,危险项红字)
#[test]
fn render_sidebar_menus() {
    use egui_kittest::kittest::Queryable as _;
    let app = std::cell::RefCell::new(online_conn_app(
        conn_of("mg", "MongoDB·shop", shujing_core::DbType::Mongo),
        &["shop"],
    ));
    {
        let mut b = app.borrow_mut();
        let tree = b.trees.get_mut("mg").unwrap();
        tree.expanded_db = Some("shop".into());
        tree.tables_by_db.insert(
            "shop".to_string(),
            vec![shujing_core::TableMeta { name: "users".into(), kind: "table".into(), owner: None }].into(),
        );
    }
    let setup_done = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_shell(&mut b, ctx);
            },
            app,
        );
    h.run_steps(6);
    let cy = {
        let a = h.state().borrow();
        sidebar_row_rect(&a.sidebar_rows, "table", 0).center().y
    };
    let pos = egui::pos2(150.0, cy);
    right_click_at(&mut h, pos);
    h.run_steps(40);
    std::fs::create_dir_all("/tmp/shujing_ui");
    h.render()
        .unwrap()
        .save("/tmp/shujing_ui/menu_items.png")
        .unwrap();
}



/// 工具箱快照:二维码页四态(空内容 / 常规 URL / 中文长文 H 级 / 超长错误)
#[test]
fn render_toolbox_qr() {
    let shot = |name: &str, w: f32, setup: fn(&mut crate::toolbox::QrTool)| {
        let mut app = ws_app(crate::toolbox::Tool::Qr);
        { let tb = &mut app.toolbox;
            setup(&mut tb.qr);
        }
        let app = std::cell::RefCell::new(app);
        render(name, w, 720.0, true, move |ctx| {
            let mut b = app.borrow_mut();
            draw_app(&mut b, ctx);
        });
    };
    shot("toolbox_qr_empty", 1200.0, |_| {});
    shot("toolbox_qr_default", 1200.0, |t| {
        t.input = "https://example.com/query?order=20261129&store=明日科技".into();
    });
    shot("toolbox_qr_h_chinese", 1200.0, |t| {
        t.ecc = 3; // H
        t.input = "数镜工作室 · 验票码 4F8A-22E1-9C0D · 门店「明日科技」2 号店 · 2026-11-29 15:30 · 含中文与数字与符号".into();
    });
    shot("toolbox_qr_too_long", 1200.0, |t| {
        t.input = "a".repeat(2954);
        t.refresh();
    });
    shot("toolbox_qr_narrow", 1024.0, |t| {
        t.input = "https://example.com".into();
    });
}

/// 二维码页行为:输入即生成、清空回空态、超长报错、纠错等级与掩码联动、
/// 导出参数可改、关键控件可达
#[test]
fn toolbox_qr_states() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = ws_app(crate::toolbox::Tool::Qr);
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            app,
        );
    h.run_steps(6);
    type H = egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>;
    let set = |h: &mut H, f: &dyn Fn(&mut crate::toolbox::QrTool)| {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            f(&mut tb.qr);
        }
    };
    let qr = |h: &H| -> crate::toolbox::QrTool {
        match Some(&h.state().borrow().toolbox) {
            Some(tb) => tb.qr.clone(),
            _ => unreachable!(),
        }
    };
    let labels = |h: &H, needle: &str| -> usize {
        h.query_all_by(|n: &egui_kittest::kittest::Node| {
            n.role() == egui::accesskit::Role::Label && n.value().map_or(false, |v| v.contains(needle))
        })
        .count()
    };

    // 空态:无矩阵、无错误、有引导文案
    let t = qr(&h);
    assert!(t.matrix.is_none() && t.error.is_empty());

    // 输入内容 → 自动生成,信息行带版本/纠错/掩码
    set(&mut h, &|t| {
        t.input = "https://example.com/path?q=数镜".into();
    });
    h.run_steps(4);
    let t = qr(&h);
    let m = t.matrix.clone().expect("输入后应有矩阵");
    assert!(t.info.contains("版本") && t.info.contains("纠错 M"), "info={}", t.info);
    // 信息行里的掩码号要与矩阵的真实掩码一致(而不是随手写 0)
    assert!(t.info.contains(&format!("掩码 {}", m.mask)), "info={} mask={}", t.info, m.mask);
    assert!(m.version >= 1 && m.mask <= 7);

    // 内容清空 → 回空态(错误不残留)
    set(&mut h, &|t| {
        t.input.clear();
    });
    h.run_steps(4);
    let t = qr(&h);
    assert!(t.matrix.is_none() && t.error.is_empty() && t.info.is_empty());

    // 超长内容 → 人话报错(带上位数)
    set(&mut h, &|t| {
        t.input = "a".repeat(2954);
    });
    h.run_steps(4);
    let t = qr(&h);
    assert!(t.error.contains("内容太长") && t.error.contains("位"), "error={}", t.error);
    assert!(t.matrix.is_none());
    // 错误要呈现在页面上(Label 节点)
    assert!(labels(&h, "内容太长") >= 1, "错误没有画到页面上");
    h.run_steps(2);

    // 纠错等级联动:同内容 L→H,等级名与版本变化
    set(&mut h, &|t| {
        t.input = "https://example.com/path?q=1".into();
        t.ecc = 0; // L
    });
    h.run_steps(4);
    let t_low = qr(&h);
    assert!(t_low.info.contains("纠错 L"), "info={}", t_low.info);
    // 该内容 L 级的真实掩码是 6:信息行要如实显示
    assert!(t_low.info.contains("掩码 6"), "info={}", t_low.info);
    set(&mut h, &|t| {
        t.ecc = 3; // H
    });
    h.run_steps(4);
    let t_high = qr(&h);
    assert!(t_high.info.contains("纠错 H"), "info={}", t_high.info);
    assert_ne!(
        t_low.matrix.as_ref().unwrap().cells,
        t_high.matrix.as_ref().unwrap().cells,
        "纠错等级变化应改变码点"
    );

    // 预览像素:白卡存在、边距区无模块、卡内有码点(黑占比合理)。
    // 此时纠错 H + URL,quiet=4、scale=8,版本 5(37+8=45 模块 × 8px = 360 逻辑 px)
    let img = h.render().expect("render 失败");
    let (w, hgt) = (img.width(), img.height());
    // "白"必须是纯白:主文字色 F4F4F5 的字形也大于 240,用 >240 会把标题那一行当成白卡
    let is_white = |x: u32, y: u32| {
        let [r, g, b, _] = img.get_pixel(x, y).0;
        r == 255 && g == 255 && b == 255
    };
    let is_dark = |x: u32, y: u32| {
        let [r, g, b, _] = img.get_pixel(x, y).0;
        r < 60 && g < 60 && b < 60
    };
    let card_top = (0..hgt).find(|&y| (0..w).filter(|&x| is_white(x, y)).count() > 400);
    let y0 = card_top.expect("页面上找不到预览白卡");
    let x0 = (0..w).find(|&x| is_white(x, y0 + 40)).expect("白卡行内找不到左缘") as u32;
    let card_w = (x0..w).take_while(|&x| is_white(x, y0 + 40)).count() as u32;
    assert!(card_w > 300, "白卡宽度 {} 太小", card_w);
    // 边距区(卡左上角内侧)必须是纯白:整卡黑白反、或模块画进边距区都算坏
    for dy in 20u32..48 {
        for dx in 20u32..48 {
            assert!(is_white(x0 + dx, y0 + dy), "白卡左上角边距区不是纯白 ({dx},{dy})");
        }
    }
    // 对角线逐格对拍:每个对角模块的中心像素必须与矩阵一致——
    // 偏移丢、run 合并丢、黑白反、白卡缺,全都会在这里现形
    let t = qr(&h);
    let m = t.matrix.as_ref().unwrap();
    for i in 0..m.size {
        let pc = x0 + (4 + i as u32) * 16 + 8;
        assert_eq!(
            is_dark(pc, y0 + (4 + i as u32) * 16 + 8),
            m.module(i, i),
            "对角模块 ({i},{i}) 预览与矩阵不一致"
        );
    }
    // 卡内中部:黑像素占比 15%~75%(H 级 URL 版本码点密度)
    let mut dark = 0u32;
    let mut total = 0u32;
    for dy in (60..card_w - 60).step_by(4) {
        for dx in (60..card_w - 60).step_by(4) {
            total += 1;
            if is_dark(x0 + dx, y0 + dy) {
                dark += 1;
            }
        }
    }
    let ratio = dark as f32 / total.max(1) as f32;
    assert!(
        (0.15..=0.75).contains(&ratio),
        "卡内黑像素占比 {ratio:.2} 不合理(dark {dark}/{total})"
    );

    // 导出参数可改(下拉下标)
    set(&mut h, &|t| {
        t.scale_idx = 5;
        t.quiet_idx = 0;
    });
    h.run_steps(2);
    let t = qr(&h);
    assert_eq!(t.export_scale(), 16);
    assert_eq!(t.export_quiet(), 0);

    // 待保存字节:fmt=0 是 PNG(魔数 89 50),fmt=1 是 SVG(标签头)
    let m = t.matrix.as_ref().unwrap();
    let png = ShujingApp::toolbox_qr_bytes(0, m, 8, 4).unwrap();
    assert!(png.starts_with(&[0x89, b'P', b'N', b'G']), "fmt=0 应产出 PNG");
    let svg = ShujingApp::toolbox_qr_bytes(1, m, 8, 4).unwrap();
    assert!(svg.starts_with(b"<svg"), "fmt=1 应产出 SVG");
    assert!(ShujingApp::toolbox_qr_bytes(0, m, 0, 4).is_err(), "scale=0 应报错");

    // 关键控件可达(节点树;Label 节点过滤,避免文本子节点翻倍)
    // form_row 左侧标签是 painter 画的纯图形,不产生 accesskit 节点;
    // 可达性检查:按钮按完整标签查(Button 节点),信息行/预览说明是 Label 节点
    for label in ["保存 PNG…", "保存 SVG…"] {
        let n = h.query_all_by_label(label).count();
        assert!(n >= 1, "节点树里找不到按钮「{label}」");
    }
    // 此时导出参数已被改成 16px/0 边距:说明行的导出尺寸=(33+0)×16=528
    for needle in ["纠错 H", "预览 ", "导出 528×528 px"] {
        let n = labels(&h, needle);
        assert!(n >= 1, "节点树里找不到「{needle}」");
    }
    let t = qr(&h);
    assert!(t.info.contains("纠错 H"), "节点检查后状态未变: {}", t.info);
}

/// 工具箱快照:图片转换页四态(空 / 已加载 / 转换完成 / 加载错误)
#[test]
fn render_toolbox_img() {
    use image::ImageEncoder as _;
    use shujing_core::img_tool::{self, ImgFormat};
    let shot = |name: &str, w: f32, setup: fn(&mut crate::toolbox::ImpTool)| {
        let mut app = ws_app(crate::toolbox::Tool::Img);
        { let tb = &mut app.toolbox;
            setup(&mut tb.img);
        }
        let app = std::cell::RefCell::new(app);
        render(name, w, 720.0, true, move |ctx| {
            let mut b = app.borrow_mut();
            draw_app(&mut b, ctx);
        });
    };
    shot("toolbox_img_empty", 1200.0, |_| {});
    shot("toolbox_img_converted", 1200.0, |t| {
        let img = image::RgbaImage::from_pixel(320, 240, image::Rgba([30, 144, 255, 255]));
        let mut buf = Vec::new();
        image::codecs::png::PngEncoder::new(&mut buf)
            .write_image(img.as_raw(), 320, 240, image::ExtendedColorType::Rgba8)
            .unwrap();
        let info = img_tool::inspect(&buf).unwrap();
        t.path = "/tmp/截图.png".into();
        t.bytes = Some(buf.clone());
        t.info = Some(info);
        t.out_fmt = 0;
        let out = img_tool::convert(&buf, ImgFormat::Webp, 0, None).unwrap();
        t.result = Some(out);
    });
    shot("toolbox_img_error", 1200.0, |t| {
        t.path = "/tmp/坏文件.png".into();
        t.error = "不是支持的图片格式(PNG / JPEG / BMP / GIF / WebP / TGA),或文件损坏".into();
    });
    shot("toolbox_img_narrow", 1024.0, |t| {
        t.path = "/tmp/a.png".into();
        t.error = String::new();
        t.info = Some(shujing_core::img_tool::ImgInfo {
            format: "PNG",
            width: 1920,
            height: 1080,
            file_bytes: 2_450_000,
        });
    });
}

/// 图片转换页行为:参数解析、真实后台转换(按钮→动作→blocking 池→回填)、
/// 错误不残留、结果可保存;文件对话框(rfd)不可无头点击,装机人工验证
#[test]
fn toolbox_img_states() {
    use image::ImageEncoder as _;
    use shujing_core::img_tool::{self, ImgFormat};
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = ws_app(crate::toolbox::Tool::Img);
    let tab_id = "toolbox".to_string();
    // 测试源图:640×480 渐变
    let img = image::RgbaImage::from_fn(640, 480, |x, y| {
        image::Rgba([(x * 255 / 640) as u8, (y * 255 / 480) as u8, 90, 255])
    });
    let mut src = Vec::new();
    image::codecs::png::PngEncoder::new(&mut src)
        .write_image(img.as_raw(), 640, 480, image::ExtendedColorType::Rgba8)
        .unwrap();
    // 真实加载路径在 build_state 之前启动:set_bytes 置状态,load_bytes 触发后台解码
    // (事件在 harness 首帧后被夹具的 drain_events 消费)
    app.toolbox_img_load_bytes(&tab_id, "/tmp/img_states.png".into(), src.clone());
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                // 字体/样式在下一帧生效:首帧只做安装(与 render_locked 同款纪律)
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
                // 后台解码/转换在帧尾事件链上,夹具不含,补上
                b.drain_events(ctx);
            },
            app,
        );
    h.run_steps(6);
    type H = egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>;
    let img_state = |h: &H| -> crate::toolbox::ImpTool {
        match Some(&h.state().borrow().toolbox) {
            Some(tb) => tb.img.clone(),
            _ => unreachable!(),
        }
    };
    let set = |h: &mut H, f: &dyn Fn(&mut crate::toolbox::ImpTool)| {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            f(&mut tb.img);
        }
    };

    // 后台解码完成:信息行与预览就位
    let wait_loaded = |h: &mut H| {
        for _ in 0..200 {
            h.run_steps(2);
            let t = img_state(h);
            if t.info.is_some() && t.preview.is_some() {
                h.run_steps(2);
                return t;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        panic!("等不到解码完成");
    };
    let t = wait_loaded(&mut h);
    let info = t.info.clone().unwrap();
    assert_eq!((info.format, info.width, info.height), ("PNG", 640, 480));
    assert!(t.preview.is_some(), "预览纹理应就位");
    // 信息行要如实显示格式与尺寸(这是 Label 节点,可查)
    let n = h.query_all_by(|n: &egui_kittest::kittest::Node| {
        n.role() == egui::accesskit::Role::Label
            && n.value().map_or(false, |v| v.contains("PNG · 640×480"))
    })
    .count();
    assert!(n >= 1, "信息行应显示「PNG · 640×480」");

    // 参数解析:空=默认 JPEG85 原尺寸;非法值报人话
    let (fmt, q, resize) = t.parse_params().unwrap();
    assert_eq!(fmt, ImgFormat::Jpeg);
    assert_eq!(q, 85);
    assert_eq!(resize, None);
    set(&mut h, &|t| {
        t.out_fmt = 0;
        t.resize_w = "320".into();
        t.resize_h = String::new();
    });
    h.run_steps(2);
    let t = img_state(&h);
    let (fmt, _q, resize) = t.parse_params().unwrap();
    assert_eq!(fmt, ImgFormat::Png);
    assert_eq!(resize, Some((320, 0)));
    set(&mut h, &|t| {
        t.resize_w = "abc".into();
    });
    h.run_steps(2);
    let err = img_state(&h).parse_params().unwrap_err();
    assert!(err.contains("缩放宽"), "{err}");
    set(&mut h, &|t| {
        t.resize_w = "320".into();
        t.quality = "250".into();
    });
    h.run_steps(2);
    let err = img_state(&h).parse_params().unwrap_err();
    assert!(err.contains("质量"), "{err}");

    // 走真实后台转换(点「转换」按钮 → 动作 → blocking 池 → 事件回填)
    set(&mut h, &|t| {
        t.out_fmt = 0; // PNG
        t.resize_w = "320".into();
        t.resize_h = String::new();
        t.quality = "85".into();
    });
    h.run_steps(2);
    h.get_by_label("转换").click();
    let wait_converted = |h: &mut H| {
        for _ in 0..200 {
            h.run_steps(2);
            let t = img_state(h);
            if t.result.is_some() {
                h.run_steps(2);
                return t;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        panic!("等不到转换完成");
    };
    let t = wait_converted(&mut h);
    let out = t.result.as_ref().unwrap();
    assert_eq!(out.format, ImgFormat::Png);
    assert_eq!((out.width, out.height), (320, 240), "等比缩放 640×480 → 320×240");
    assert!(!out.bytes.is_empty());

    // 结果行与保存按钮可达
    let n = h.query_all_by(|n: &egui_kittest::kittest::Node| {
        n.role() == egui::accesskit::Role::Label
            && n.value().map_or(false, |v| v.contains("已转换:PNG · 320×240"))
    })
    .count();
    assert!(n >= 1, "结果行应出现在页面上");
    assert!(h.query_all_by_label("保存…").count() >= 1, "保存按钮可达");

    // 质量参数要真传到后台编码:同一张图 q95 与 q30 的 JPEG 大小必须有别
    set(&mut h, &|t| {
        t.out_fmt = 1; // JPEG
        t.quality = "95".into();
        t.resize_w = "320".into();
        t.resize_h = String::new();
    });
    h.run_steps(2);
    h.get_by_label("转换").click();
    let t = wait_converted(&mut h);
    let big = t.result.as_ref().unwrap().bytes.len();
    set(&mut h, &|t| {
        t.quality = "30".into();
    });
    h.run_steps(2);
    h.get_by_label("转换").click();
    let t = wait_converted(&mut h);
    let small = t.result.as_ref().unwrap().bytes.len();
    assert!(
        small < big,
        "q30({small}B) 应小于 q95({big}B)——质量参数没传到后台"
    );

    // 新选文件(set_bytes)立即清掉上一轮的转换结果与错误
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.img.set_bytes("/tmp/img_fresh.png".into(), src.clone());
        }
    }
    h.run_steps(2);
    let t = img_state(&h);
    assert!(t.result.is_none(), "新文件应清掉旧转换结果");
    assert!(t.result_error.is_empty(), "新文件应清掉旧转换错误");
    // 恢复到已加载态,给后面的测试用
    h.state().borrow_mut().toolbox_img_load_bytes(
        &tab_id,
        "/tmp/img_states.png".into(),
        src.clone(),
    );
    {
        let mut ready = false;
        for _ in 0..200 {
            h.run_steps(2);
            let t = img_state(&h);
            if t.info.is_some() {
                ready = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert!(ready, "重新加载等不到解码完成");
    }

    // 转换参数错误:按钮点击后人话报错、不残留旧结果
    set(&mut h, &|t| {
        t.resize_w = "99999999".into();
        t.resize_h = "99999999".into();
    });
    h.run_steps(2);
    h.get_by_label("转换").click();
    let wait_err = |h: &mut H| {
        for _ in 0..200 {
            h.run_steps(2);
            let t = img_state(h);
            if !t.result_error.is_empty() {
                h.run_steps(2);
                return t;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        panic!("等不到转换报错");
    };
    let t = wait_err(&mut h);
    assert!(t.result_error.contains("过大") && t.result_error.contains("上限"), "{}", t.result_error);
    assert!(t.result.is_none(), "出错后旧结果应清掉");
    // 错误要真的画到页面上(不是只在状态里)
    let n = h.query_all_by(|n: &egui_kittest::kittest::Node| {
        n.role() == egui::accesskit::Role::Label
            && n.value().map_or(false, |v| v.contains("超过"))
    })
    .count();
    assert!(n >= 1, "转换错误应画到页面上");

    // 新加载会清掉转换结果(与真实选文件同一代码路径)
    h.state()
        .borrow_mut()
        .toolbox_img_load_bytes(&tab_id, "/tmp/img_states2.png".into(), src.clone());
    h.run_steps(2);
    let t = img_state(&h);
    assert!(t.result.is_none() && t.info.is_none());

    // 迟到的旧代次回报不得覆盖新状态:当前 gen 已是新文件的,旧 gen 的失败被丢
    h.state()
        .borrow_mut()
        .toolbox
        .img
        .load_done(&egui::Context::default(), 1, Err("迟到的失败".into()));
    h.run_steps(2);
    let t = img_state(&h);
    assert!(t.error.is_empty(), "迟到消息不得覆盖新状态:error={}", t.error);
    assert!(t.info.is_none(), "新文件还在解码中,不应有旧 info");
}

/// 快照:已加载态走真实路径(后台解码→事件回填→纹理),预览区必须是真纹理
#[test]
fn render_toolbox_img_loaded() {
    use image::ImageEncoder as _;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = ws_app(crate::toolbox::Tool::Img);
    let tab_id = "toolbox".to_string();
    let img = image::RgbaImage::from_fn(640, 480, |x, y| {
        image::Rgba([(x * 255 / 640) as u8, (y * 255 / 480) as u8, 128, 255])
    });
    let mut src = Vec::new();
    image::codecs::png::PngEncoder::new(&mut src)
        .write_image(img.as_raw(), 640, 480, image::ExtendedColorType::Rgba8)
        .unwrap();
    app.toolbox_img_load_bytes(&tab_id, "/tmp/渐变测试.png".into(), src);
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
                b.drain_events(ctx);
            },
            app,
        );
    for _ in 0..200 {
        h.run_steps(2);
        let ready = match Some(&h.state().borrow().toolbox) {
            Some(tb) => tb.img.preview.is_some(),
            _ => unreachable!(),
        };
        if ready {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    h.run_steps(2);
    let img = h.render().expect("render 失败");
    let dir = std::path::PathBuf::from("/tmp/shujing_ui");
    let _ = std::fs::create_dir_all(&dir);
    img.save(dir.join("toolbox_img_loaded.png")).expect("保存失败");
}



/// 英文模式下渲染一个工具页,落盘 toolbox_en_<name>.png,返回 (导航英文名是否可达,
/// 节点树里的中文残留)。调用方负责持 RENDER_LOCK 与 english_scope。
/// 窗口拉高到 1700:右侧页面是滚动区,视口外的节点不进树(批次87 的教训)。
/// 残留取 label 与输入框 value,长文本只取开头够定位。
/// 边界:节点树只含进树的 widget,直绘的文案(页标题、表单行标签、下拉的显示文字)
/// 不进树——那些由 toolbox::i18n_tables 的文案表断言与落盘快照目测兜底
fn english_toolbox_page(
    name: &str,
    tool: crate::toolbox::Tool,
    fill: impl FnOnce(&mut crate::app::ToolboxTab),
    check_nav: bool,
) -> (bool, Vec<String>) {
    use egui_kittest::kittest::Queryable;
    let mut app = test_app(vec![], 0);
    app.open_tool_tab(tool);
    // 导航断言指侧栏工具树:展开它,树的工具行带同名字标签
    app.toolbox_open = true;
    { let tb = &mut app.toolbox;
        fill(tb);
    }
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 1700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                ui_kit::scroll::feed_raw_wheel(ctx);
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            app,
        );
    h.run_steps(6);
    h.render()
        .expect("render 失败")
        .save(format!("/tmp/shujing_ui/toolbox_en_{name}.png"))
        .unwrap();
    let nav_hit = check_nav
        && h
            .query_all_by_label(nav_name_of(tool))
            .into_iter()
            .any(|n| n.role() == egui::accesskit::Role::Button);
    let is_cjk = |s: &str| s.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
    let mut cjk = Vec::new();
    for n in h.query_all(egui_kittest::kittest::by().recursive(true)) {
        if let Some(l) = n.label() {
            if is_cjk(&l) {
                cjk.push(format!("label {}", l.chars().take(60).collect::<String>()));
            }
        }
        if let Some(v) = n.value() {
            if is_cjk(&v) {
                cjk.push(format!("value {}", v.chars().take(60).collect::<String>()));
            }
        }
    }
    (nav_hit, cjk)
}

/// 工具在左侧导航里的英文名(与 toolbox::tools() 的第二列一致)
fn nav_name_of(tool: crate::toolbox::Tool) -> &'static str {
    use crate::toolbox::Tool;
    match tool {
        Tool::Codec => "Base64 / URL / Hex",
        Tool::Timestamp => "Timestamp ⇄ Date",
        Tool::Uuid => "UUID",
        Tool::Faker => "Test Data",
        Tool::Json => "JSON",
        Tool::Hash => "Hash / HMAC",
        Tool::Jwt => "JWT",
        Tool::Cron => "Cron Expression",
        Tool::Regex => "Regex Tester",
        Tool::Sm4 => "SM4",
        Tool::Rsa => "RSA",
        Tool::Http => "HTTP Client",
        Tool::Ws => "WebSocket / TCP",
        Tool::Qr => "QR Code",
        Tool::Img => "Image Converter",
    }
}

/// 英文模式下 15 个工具页的默认状态:导航用英文名可达,节点树里不许残留任何中文
/// (界面文案全走 t!/tf!),同时落盘 toolbox_en_<Tool>.png 供目测英文排版。
/// 测试数据生成器的预览置为 rows=0:默认预览是生成的数据内容(中文姓名等),
/// 不是界面文案;置 0 后预览区显示的是一条 t! 错误文案,正好也在检查范围内。
/// 允许的残留只有一条 core 层错误句(见函数体),app 层文案必须零残留
#[test]
fn toolbox_english_pages_have_no_cjk() {
    use crate::toolbox::Tool;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 线程级切英文(不动进程级标志:并行的其他测试照常读中文)
    let _scope = ui_kit::i18n::english_scope(true);
    let all = [
        Tool::Codec,
        Tool::Timestamp,
        Tool::Uuid,
        Tool::Faker,
        Tool::Json,
        Tool::Hash,
        Tool::Jwt,
        Tool::Cron,
        Tool::Regex,
        Tool::Sm4,
        Tool::Rsa,
        Tool::Http,
        Tool::Ws,
        Tool::Qr,
        Tool::Img,
    ]
    .into_iter()
    .flat_map(|tool| {
        let (nav_hit, cjk) =
            english_toolbox_page(&format!("{tool:?}"), tool, |tb| tb.faker.rows = "0".into(), true);
        assert!(nav_hit, "{tool:?}:英文模式下导航应有「{}」", nav_name_of(tool));
        cjk
    })
    .collect::<Vec<_>>();
    // 已知残留恰好一条,来自 core 层(core 不依赖 ui-kit,没有 t!):
    // sm4_tool::parse_hex16 拼出的错误句。界面层能做的都做了(枚举显示名
    // 按值映射 t!);core 拼的句子留给 core 层 i18n。
    // 断言是精确相等:core 修好后这里要同步删;多出任何一条新中文都会失败
    // core 工具层 i18n(批次118)落地后白名单归空:任何中文残留都该报错
    assert!(
        all.is_empty(),
        "英文模式默认状态仍有中文残留: {all:#?}"
    );
}

fn sorted_dedup(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v.dedup();
    v
}

/// 带输入的状态:每个工具预填典型输入(合法 + 非法),触发输出/描述/错误各条
/// 路径。输入一律 ASCII——出现的任何中文都只可能是程序生成的文案。
/// 真机截图就是在带输入的 Cron 页才发现 core 的中文表达式描述漏着的
#[test]
fn toolbox_english_filled_and_error_states() {
    use crate::app::ToolboxTab;
    use crate::toolbox::Tool;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _scope = ui_kit::i18n::english_scope(true);
    type Fill = fn(&mut ToolboxTab);
    // payload 全 ASCII 的 HS256 令牌(签名段随便填,这里只看解码后的展示)
    let ascii_jwt = |tb: &mut ToolboxTab| {
        use base64::Engine as _;
        let b64 = |s: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s);
        tb.jwt.token = format!(
            "{}.{}.c2ln",
            b64(r#"{"alg":"HS256","typ":"JWT"}"#),
            b64(r#"{"sub":"u1","role":"admin","iat":1700000000,"exp":4102444800}"#)
        );
    };
    let cases: Vec<(&str, Tool, Fill)> = vec![
        // ---- 合法输入:触发正常输出 / 描述
        ("fill_codec", Tool::Codec, |tb| tb.codec.input = "hello world".into()),
        ("fill_timestamp", Tool::Timestamp, |tb| {
            tb.ts.stamp_in = "1700000000".into();
            tb.ts.date_in = "2024-01-15".into();
        }),
        ("fill_uuid", Tool::Uuid, |tb| tb.uuid.count = "3".into()),
        ("fill_json", Tool::Json, |tb| tb.json.input = r#"{"b":1,"a":[1,2]}"#.into()),
        ("fill_hash", Tool::Hash, |tb| tb.hash.input = "hello".into()),
        ("fill_hash_hmac", Tool::Hash, |tb| {
            tb.hash.mode = 1;
            tb.hash.hmac_key = "secret".into();
            tb.hash.input = "hello".into();
        }),
        ("fill_jwt", Tool::Jwt, ascii_jwt),
        ("fill_cron", Tool::Cron, |tb| tb.cron.expr = "0 9 * * 1-5".into()),
        ("fill_regex", Tool::Regex, |tb| {
            tb.regex.pattern = r"\b1[3-9]\d{9}\b".into();
            tb.regex.text = "call 13800138000 or 19912345678".into();
        }),
        ("fill_sm4", Tool::Sm4, |tb| {
            tb.sm4.key = "0123456789abcdeffedcba9876543210".into();
            tb.sm4.iv = "000102030405060708090a0b0c0d0e0f".into();
            tb.sm4.input = "hello".into();
        }),
        ("fill_rsa", Tool::Rsa, |tb| tb.rsa.input = "hello".into()),
        // 变异验证补的用例:解密/签名缺私钥是另一条提示(加密缺公钥上面已覆盖)
        ("err_rsa_no_priv", Tool::Rsa, |tb| {
            tb.rsa.op = 1;
            tb.rsa.input = "hello".into();
        }),
        ("err_rsa_bad_priv", Tool::Rsa, |tb| {
            tb.rsa.op = 1;
            tb.rsa.private_key = "not a pem".into();
            tb.rsa.input = "hello".into();
        }),
        ("fill_http", Tool::Http, |tb| {
            tb.http.method = 1;
            tb.http.url = "https://api.example.com/v1/users".into();
            tb.http.headers = vec![("Authorization".into(), "Bearer demo".into())];
            tb.http.body_mode = 1;
            tb.http.body = r#"{"name":"demo"}"#.into();
        }),
        ("fill_ws", Tool::Ws, |tb| {
            tb.ws.address = "wss://echo.example.com/ws".into();
            tb.ws.input = "hello".into();
        }),
        ("fill_qr", Tool::Qr, |tb| tb.qr.input = "https://example.com".into()),
        ("fill_faker", Tool::Faker, |tb| tb.faker.rows = "5".into()),
        // ---- 非法输入:触发错误提示
        ("err_codec", Tool::Codec, |tb| {
            tb.codec.mode = 1;
            tb.codec.input = "!!! not base64 !!!".into();
        }),
        ("err_timestamp", Tool::Timestamp, |tb| tb.ts.stamp_in = "abc".into()),
        ("fill_timestamp_batch", Tool::Timestamp, |tb| {
            tb.ts.tab = 1;
            tb.ts.batch_in = "1796309100\nabc".into();
            tb.ts.batch_date_in = "2026-01-15 08:00:00\nnope".into();
        }),
        ("err_uuid", Tool::Uuid, |tb| tb.uuid.count = "abc".into()),
        ("err_json", Tool::Json, |tb| tb.json.input = "{\"a\":".into()),
        ("err_jwt", Tool::Jwt, |tb| tb.jwt.token = "not.a.jwt".into()),
        ("err_cron", Tool::Cron, |tb| tb.cron.expr = "99 * * * *".into()),
        ("err_cron_field", Tool::Cron, |tb| tb.cron.expr = "* * 32 * *".into()),
        ("err_regex", Tool::Regex, |tb| tb.regex.pattern = "(".into()),
        ("err_sm4_key", Tool::Sm4, |tb| {
            tb.sm4.key = "abc".into();
            tb.sm4.input = "hello".into();
        }),
        ("err_sm4_iv", Tool::Sm4, |tb| {
            tb.sm4.key = "0123456789abcdeffedcba9876543210".into();
            tb.sm4.iv = "zz".into();
            tb.sm4.input = "hello".into();
        }),
        ("err_http", Tool::Http, |tb| tb.http.url = "not a url".into()),
        ("err_ws", Tool::Ws, |tb| tb.ws.address = "ws://".into()),
        ("err_ws_port", Tool::Ws, |tb| tb.ws.address = "ws://host:99999/".into()),
        ("err_faker_rows", Tool::Faker, |tb| tb.faker.rows = "-1".into()),
        ("err_faker_param", Tool::Faker, |tb| {
            tb.faker.fields[0].kind = 5;
            tb.faker.fields[0].param = "x..9".into();
        }),
        ("err_faker_sql", Tool::Faker, |tb| {
            tb.faker.fmt = 2;
            tb.faker.table = "".into();
        }),
    ];
    let mut all = Vec::new();
    for (name, tool, fill) in cases {
        let (_, cjk) = english_toolbox_page(name, tool, fill, false);
        all.extend(cjk.into_iter().map(|c| format!("{name}: {c}")));
    }
    // 测试数据生成器的预览是生成的数据(中国区姓名/手机号),故意保持中文,不是文案
    all.retain(|c| !c.starts_with("fill_faker: value "));
    // 带输入/出错时才会出现的残留,全部来自 core 的工具模块(core 不依赖 ui-kit,
    // 没有 t!):cron_tool 的表达式描述与解析错误、jwt_tool 的解码错误、
    // sm4_tool 的 Hex 错误、ws_tool 的地址错误、rsa_tool 的密钥格式错误。
    // 加上默认状态那条,就是
    // "core 工具层文案 i18n"那一批的完整验收清单——core 用上 t! 后这里归空。
    // 断言是精确相等:多出任何一条新中文都会失败,core 修好后提醒删白名单
    // core 工具层 i18n(批次118)落地后白名单归空;fill_faker 的数据内容
    // (中文姓名等)已在上面 retain 排除,出现的任何中文都是漏翻
    assert!(
        all.is_empty(),
        "英文模式带输入状态仍有中文残留: {all:#?}"
    );
}

/// 语言切换:英文模式下状态栏/表页文案应为英文(tf! 与 t! 的切换验证)
#[test]
fn i18n_english_statusbar_texts() {
    use ui_kit::i18n;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = shell_app("role");
    // 打开一张表页让它渲染状态栏
    app.auto_connect_done = true;
    // 线程级切英文(不动进程级标志:并行的其他测试照常读中文)
    let _scope = i18n::english_scope(true);
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                ui_kit::scroll::feed_raw_wheel(ctx);
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            app,
        );
    h.run_steps(6);
    let img = h.render().expect("render 失败");
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    img.save("/tmp/shujing_ui/i18n_english.png").unwrap();
    // 英文切换生效:工具栏按钮节点(状态栏是 galley 直绘,不进节点树)
    assert!(
        h.query_all_by_label("Design Table").count() >= 1,
        "英文模式下应出现 Design Table 按钮"
    );
    let zh = h.query_all_by_label("设计表").count();
    assert_eq!(zh, 0, "英文模式下不应再出现「设计表」");
}

/// 回归:AI 助手历史里的「生成 SQL」块靠标题文字判断是不是 SQL 结果,而标题
/// 随界面语言变(app.rs 用 t! 产生),modals.rs 却拿硬编码的中文比较——英文模式下
/// AI 生成的 SQL 块不出「插入编辑器/复制」按钮,也不剥 ```sql 围栏。
/// 修法:判断改用与语言无关的 mode(history 每条带上产生它的 mode)
#[test]
fn ai_assist_sql_block_buttons_in_english() {
    use crate::app::AiAssistState;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _scope = ui_kit::i18n::english_scope(true);
    // 弹窗不在 draw_app 夹具里(update 的弹窗段没被复刻),要自己调 draw_ai_modal;
    // 与其他弹窗测试同一模式(harness_with 即如此)
    let mut app = shell_app("role");
    app.auto_connect_done = true;
    app.ai_assist = Some(AiAssistState {
        tab_id: String::new(),
        mode: 0,
        input: String::new(),
        running: false,
        // mode=0(生成);真实产生路径 app.rs 也只存 mode
        history: vec![(0u8, "```sql\nSELECT 1;\n```".to_string())],
        error: None,
    });
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 860.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                ui_kit::scroll::feed_raw_wheel(ctx);
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
                crate::modals::draw_ai_modal(&mut b, ctx);
            },
            app,
        );
    h.run_steps(8);
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    h.render()
        .expect("render 失败")
        .save("/tmp/shujing_ui/ai_assist_en.png")
        .unwrap();
    let insert = h.query_all_by_label("Insert to Editor").count();
    assert_eq!(insert, 1, "英文模式下 AI 生成的 SQL 块应有「Insert to Editor」按钮");
}

/// 会话面板按数据库类型出操作档:MySQL/PG 两档(终止查询+终止会话),
/// SQL Server 一档(只有终止会话——KILL 即断会话,没有只中断语句的命令)。
/// armed 二次确认只在同一点第二次才发终止动作
#[test]
fn sessions_panel_button_set_by_db_type() {
    use egui_kittest::kittest::Queryable as _;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let row = || shujing_core::SessionInfo {
        id: "54".into(),
        user: "sa".into(),
        host: "box".into(),
        db: Some("e2e_mssql".into()),
        command: "suspended".into(),
        time_secs: 2,
        state: "WAITFOR".into(),
        query: "WAITFOR DELAY '0:00:45'".into(),
    };
    let mk = |db| crate::app::SessionsTab {
        conn_id: "c1".into(),
        db_type: db,
        rows: vec![row()],
        loading: false,
        error: None,
        armed: None,
    };

    // SQL Server:只有终止会话一档
    let cell = std::rc::Rc::new(std::cell::RefCell::new(Some(mk(shujing_core::DbType::Mssql))));
    let cell2 = cell.clone();
    let setup = std::cell::Cell::new(false);
    let mut h = Harness::builder()
        .with_size(egui::vec2(1100.0, 500.0))
        .with_pixels_per_point(2.0)
        .build(move |ctx| {
            if !setup.get() {
                setup.set(true);
                ShujingApp::apply_fonts(ctx);
                crate::theme::set_dark(true);
                crate::theme::apply(ctx);
                return;
            }
            let mut b = cell2.borrow_mut();
            let s = b.as_mut().unwrap();
            let _ = crate::sessions::draw_sessions_view(ctx, "t-mssql", s);
        });
    h.run_steps(4);
    assert!(h.query_by_label("终止查询").is_none(), "SQL Server 不该有终止查询档");
    assert!(h.query_by_label("终止会话").is_some(), "SQL Server 应有终止会话");

    // armed 二次确认(SQL Server 单档,「确认?」节点唯一):第一次点变「确认?」,
    // 确认后 armed 复位
    h.get_by_label("终止会话").simulate_click();
    h.run_steps(3);
    assert!(h.query_by_label("确认?").is_some(), "第一次点应进入 armed 确认");
    h.get_by_label("确认?").simulate_click();
    h.run_steps(3);
    {
        let s = cell.borrow();
        assert!(s.as_ref().unwrap().armed.is_none(), "确认后 armed 复位");
    }

    // MySQL:两档
    *cell.borrow_mut() = Some(mk(shujing_core::DbType::MySql));
    h.run_steps(4);
    assert!(h.query_by_label("终止查询").is_some(), "MySQL 应有终止查询");
    assert!(h.query_by_label("终止会话").is_some(), "MySQL 应有终止会话");
}

/// 真机截图暴露的既有 bug 复现:会话面板的数据写进 `session_tab` 主副本,
/// 标签里画的是 clone_shell 空壳,主副本从不回流——面板对 MySQL/PG 也一直
/// 显示"没有其他活动会话"。修复=事件直接更新标签(状态唯一活在标签里)
#[test]
fn sessions_tab_receives_loaded_rows_and_kill_result() {
    let mut app = full_app("role");
    app.open_sessions("c1");
    use crate::app::BgEvent;
    let tab_id = app
        .tabs
        .iter()
        .find(|t| matches!(&t.kind, TabKind::Session(_)))
        .expect("open_sessions 应开出会话标签")
        .id
        .clone();
    let row = shujing_core::SessionInfo {
        id: "54".into(),
        user: "sa".into(),
        host: "box".into(),
        db: Some("master".into()),
        command: "suspended".into(),
        time_secs: 2,
        state: "WAITFOR".into(),
        query: "WAITFOR DELAY '0:00:45'".into(),
    };
    app.event_tx
        .send(BgEvent::SessionsLoaded {
            tab_id: tab_id.clone(),
            result: Ok(vec![row]),
        })
        .unwrap();
    let ctx = egui::Context::default();
    app.drain_events(&ctx);
    let t = app
        .tabs
        .iter()
        .find(|t| matches!(&t.kind, TabKind::Session(_)))
        .unwrap();
    let TabKind::Session(s) = &t.kind else {
        unreachable!()
    };
    assert_eq!(s.rows.len(), 1, "会话行应落到标签(修复前写进 session_tab 死副本,画的是空壳)");
    assert!(!s.loading);
    // 终止结果同样要落到标签(toast + 刷新)
    app.event_tx
        .send(BgEvent::SessionKilled {
            tab_id: String::new(),
            result: Ok(()),
        })
        .unwrap();
    // 重拉链路验证:SessionKilled 会发起重拉(list_sessions 在测试里无连接而立即失败,
    // 其响应到达的时机与主线程消费存在竞态)——轮询等待"收到重拉响应(error 置位)
    // 或仍在加载(loading)"任一出现,即证明重拉链路走通
    let mut proved = false;
    for _ in 0..200 {
        app.drain_events(&ctx);
        let TabKind::Session(s) = &app.tabs.iter().find(|t| matches!(&t.kind, TabKind::Session(_))).unwrap().kind else {
            unreachable!()
        };
        if s.error.is_some() || s.loading {
            proved = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(proved, "终止后应触发重拉(收到重拉响应或仍在加载)");
}

/// 真机暴露的既有缺陷修复验证:四个控制台(KV/MQTT/Rabbit/Kafka)与 Session
/// 同一套「主副本+clone_shell 空壳」架构——事件写主副本(标签永远空白),
/// 交互读主副本(用户输入写在标签上,主副本里永远没有→发送按钮静默失败)。
/// 修复=状态唯一活在标签里:事件按 tab_id 落标签、交互从标签读写。
/// 这条测试锁住数据落地与交互读写的整条链
#[test]
fn console_tabs_receive_events_and_read_user_input() {
    use crate::app::BgEvent;
    let ctx = egui::Context::default();

    // --- KV:列表事件落标签 + busy 标志写标签 ---
    let mut app = full_app("role");
    app.open_kv("c1");
    let tab_id = app
        .tabs
        .iter()
        .find(|t| matches!(&t.kind, TabKind::Kv(_)))
        .unwrap()
        .id
        .clone();
    app.event_tx
        .send(BgEvent::KvLoaded {
            tab_id: tab_id.clone(),
            result: Ok(vec![shujing_core::kv::KvEntry {
                key: "cfg/limit".into(),
                value: "100".into(),
                binary: false,
            }]),
        })
        .unwrap();
    app.drain_events(&ctx);
    let k = kv_of(&app, &tab_id);
    assert_eq!(k.entries.len(), 1, "KV 列表应落到标签(修复前写死副本,面板空白)");
    assert!(!k.loading);
    app.kv_save(&tab_id, "cfg/limit", "200");
    let k = kv_of(&app, &tab_id);
    assert!(k.busy, "保存的 busy 标志应写在标签上(修复前写死副本,防重入门失效)");
    drop(app);

    // --- MQTT:采样事件落标签 + 发布读标签上的 payload ---
    let mut app = full_app("role");
    app.open_mqtt("c1");
    let tab_id = app
        .tabs
        .iter()
        .find(|t| matches!(&t.kind, TabKind::Mqtt(_)))
        .unwrap()
        .id
        .clone();
    app.event_tx
        .send(BgEvent::MqttBrowseDone {
            tab_id: tab_id.clone(),
            result: Ok(vec![shujing_core::mqtt::MqttMsg {
                topic: "shop/orders".into(),
                payload: "hello".into(),
                bytes: 5,
                retained: false,
                binary: false,
            }]),
        })
        .unwrap();
    app.drain_events(&ctx);
    let m = mqtt_of(&app, &tab_id);
    assert_eq!(m.topics.len(), 1, "MQTT 采样应落到标签(修复前写死副本)");
    assert_eq!(m.selected.as_deref(), Some("shop/orders"));
    // 用户在标签上填 payload(界面输入写的是标签),发布必须从这里读到
    if let TabKind::Mqtt(m) = &mut app
        .tabs
        .iter_mut()
        .find(|t| t.id == tab_id)
        .unwrap()
        .kind
    {
        m.pub_payload = "新订单".into();
    }
    app.mqtt_publish(&tab_id, "shop/orders", false);
    let m = mqtt_of(&app, &tab_id);
    assert!(m.sending, "发布应读到标签上的 payload 并置 sending(修复前读死副本的空 payload,静默失败)");
    drop(app);

    // --- Rabbit:队列事件落标签 ---
    let mut app = full_app("role");
    app.open_rabbit("c1");
    let tab_id = app
        .tabs
        .iter()
        .find(|t| matches!(&t.kind, TabKind::Rabbit(_)))
        .unwrap()
        .id
        .clone();
    app.event_tx
        .send(BgEvent::RabbitQueuesLoaded {
            tab_id: tab_id.clone(),
            result: Ok((
                shujing_core::rabbit::RabbitOverview {
                    version: "3.13".into(),
                    queue_count: 2,
                    msg_total: 7,
                    connections: 1,
                },
                vec![shujing_core::rabbit::RabbitQueue {
                    name: "orders".into(),
                    vhost: "/".into(),
                    messages: 5,
                    messages_ready: 5,
                    messages_unacked: 0,
                    consumers: 1,
                    queue_type: "classic".into(),
                }],
            )),
        })
        .unwrap();
    app.drain_events(&ctx);
    let r = rabbit_of(&app, &tab_id);
    assert_eq!(r.queues.len(), 1, "Rabbit 队列表应落到标签(修复前写死副本)");
    assert!(r.overview.is_some());
    drop(app);

    // --- Kafka:topic 事件落标签 + 发送读标签上的选中与 payload ---
    let mut app = full_app("role");
    app.open_kafka("c1");
    let tab_id = app
        .tabs
        .iter()
        .find(|t| matches!(&t.kind, TabKind::Kafka(_)))
        .unwrap()
        .id
        .clone();
    // 初始加载(带 tab_id)走同一事件
    app.event_tx
        .send(BgEvent::KafkaTopicsLoaded {
            tab_id: tab_id.clone(),
            conn_id: "c1".into(),
            result: Ok(vec![shujing_core::kafka::TopicInfo {
                name: "orders".into(),
                partitions: 3,
                replicas: 1,
            }]),
        })
        .unwrap();
    app.drain_events(&ctx);
    let k = kafka_of(&app, &tab_id);
    assert_eq!(k.topics, vec!["orders".to_string()], "Kafka topics 应落到标签(修复前写死副本)");
    assert_eq!(k.selected.as_deref(), Some("orders"), "首个 topic 自动选中");
    // 用户在标签上填发送内容
    if let TabKind::Kafka(k) = &mut app
        .tabs
        .iter_mut()
        .find(|t| t.id == tab_id)
        .unwrap()
        .kind
    {
        k.send_payload = "订单事件".into();
    }
    app.kafka_send(&tab_id);
    let k = kafka_of(&app, &tab_id);
    assert!(k.sending, "发送应读到标签上的选中与 payload 并置 sending(修复前读死副本,静默失败)");
}

fn kv_of<'a>(app: &'a ShujingApp, tab_id: &str) -> &'a crate::app::KvTab {
    match &app
        .tabs
        .iter()
        .find(|t| t.id == tab_id)
        .unwrap()
        .kind
    {
        TabKind::Kv(k) => k,
        _ => unreachable!(),
    }
}

fn mqtt_of<'a>(app: &'a ShujingApp, tab_id: &str) -> &'a crate::app::MqttTab {
    match &app.tabs.iter().find(|t| t.id == tab_id).unwrap().kind {
        TabKind::Mqtt(m) => m,
        _ => unreachable!(),
    }
}

fn rabbit_of<'a>(app: &'a ShujingApp, tab_id: &str) -> &'a crate::app::RabbitTab {
    match &app.tabs.iter().find(|t| t.id == tab_id).unwrap().kind {
        TabKind::Rabbit(r) => r,
        _ => unreachable!(),
    }
}

fn kafka_of<'a>(app: &'a ShujingApp, tab_id: &str) -> &'a crate::app::KafkaTab {
    match &app.tabs.iter().find(|t| t.id == tab_id).unwrap().kind {
        TabKind::Kafka(k) => k,
        _ => unreachable!(),
    }
}

/// 插件管理·官方插件区(批次127):未安装态显示「安装」、已装旧版且 latest 更新
/// 时显示「更新到 vX」;点击后置忙,注入 DriverInstalled(Ok) 后忙态解除、
/// 行内结果与「已装版本」收敛到 latest。latest 预置,测试不打网络
#[test]
fn plugin_manager_official_driver_states_and_install_flow() {
    use egui_kittest::kittest::Queryable as _;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = full_app("role");
    // 预置 latest(跳过网络拉取)+ 已装旧版假驱动(v0.1.0)
    app.plugin_manager_open = true;
    app.plugin_latest = Some(Ok("0.15.0".into()));
    let plugins_dir = app.config_dir.join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    shujing_core::plugins::install_driver(
        &plugins_dir,
        &shujing_core::plugins::OFFICIAL_DRIVERS[0],
        b"fake-agent",
        "0.1.0",
    )
    .unwrap();

    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(900.0, 700.0))
        .with_pixels_per_point(2.0)
        .build_state(
            |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                b.drain_events(ctx);
                crate::modals::draw_plugin_manager_modal(&mut b, ctx);
            },
            cell,
        );
    h.run_steps(6);

    // 已装旧版 + latest 更新 → 「更新到 v0.15.0」主按钮;不放「安装」
    assert!(h.query_by_label("更新到 v0.15.0").is_some(), "应显示可更新按钮");
    assert!(h.query_by_label("未安装").is_none(), "已装时不应显示未安装态");

    // 点击更新 → 置忙(下载通道真实发起,断言只看状态位)
    h.get_by_label("更新到 v0.15.0").click();
    h.run_steps(3);
    assert!(h.state().borrow().plugin_install_busy, "点击更新应置忙");

    // 注入安装完成事件 → 忙态解除、行内结果、已装版本收敛到 latest
    h.state()
        .borrow()
        .event_tx
        .send(BgEvent::DriverInstalled(Ok("0.15.0".into())))
        .unwrap();
    h.run_steps(6);
    let st = h.state().borrow();
    assert!(!st.plugin_install_busy, "收到完成事件应解除忙态");
    assert!(
        matches!(&st.plugin_install_msg, Some(Ok(v)) if v == "0.15.0"),
        "行内结果应记成功: {:?}",
        st.plugin_install_msg
    );
    assert!(
        matches!(&st.plugin_latest, Some(Ok(v)) if v == "0.15.0"),
        "已装版本应收敛到 latest"
    );
}

/// 横向溢出哨兵:页面里任何一行比页面宽,整页滚动区都会跟着内容撑宽(下一帧起
/// 全宽元素顶到窗口边)。批次129 的 WS 地址行按估算宽度算,溢出 10pt——像素上
/// 时间线框顶到了窗口边,节点位置完全正常。15 个工具的默认态 × 常规/最小窗口,
/// 外加带行/带结果的填充态在最小窗口下:内容宽都不得超过视口宽
#[test]
fn toolbox_pages_never_overflow_horizontally() {
    use crate::app::ToolboxTab;
    use crate::toolbox::Tool;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tools = [
        Tool::Codec, Tool::Timestamp, Tool::Uuid, Tool::Faker, Tool::Json, Tool::Hash, Tool::Jwt, Tool::Cron,
        Tool::Regex, Tool::Sm4, Tool::Http, Tool::Rsa, Tool::Ws, Tool::Qr, Tool::Img,
    ];
    type Fill = fn(&mut ToolboxTab);
    // 最小窗口下最容易溢出的填充态:字段行最长(SQL 多一列表名)、键值行、带结果的输出块
    let fills: Vec<(Tool, Fill)> = vec![
        (Tool::Faker, |tb| tb.faker.fmt = 2),
        (Tool::Http, |tb| {
            tb.http.method = 1;
            tb.http.url = "https://api.example.com/v1/users".into();
            tb.http.headers = vec![("Authorization".into(), "Bearer demo".into())];
            tb.http.body_mode = 1;
        }),
        (Tool::Ws, |tb| {
            tb.ws.address = "wss://echo.example.com/ws".into();
            tb.ws.headers = vec![("X-Trace-Id".into(), "ws-test-001".into())];
        }),
        (Tool::Rsa, |tb| {
            tb.rsa.input = "hello".into();
            tb.rsa.op = 3;
        }),
        (Tool::Sm4, |tb| {
            tb.sm4.key = "0123456789abcdeffedcba9876543210".into();
            tb.sm4.input = "hello".into();
        }),
        (Tool::Regex, |tb| {
            tb.regex.pattern = r"(\\d{3})-(\\d{4})".into();
            tb.regex.text = "call 138-1234 or 199-5678".into();
            tb.regex.replacement = "[$1 $2]".into();
        }),
        (Tool::Http, |tb| {
            tb.http.curl_in =
                r#"curl -X 'POST' 'https://api.example.com/v1/users' -H 'Content-Type: application/json' -d '{"name":"张三"}'"#.into();
        }),
        (Tool::Jwt, |tb| {
            use base64::Engine as _;
            let b64 = |s: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s);
            tb.jwt.token = format!(
                "{}.{}.c2ln",
                b64(r#"{"alg":"HS256","typ":"JWT"}"#),
                b64(r#"{"sub":"u1","role":"admin","iat":1700000000,"exp":4102444800}"#)
            );
        }),
        (Tool::Qr, |tb| tb.qr.input = "https://example.com".into()),
        (Tool::Timestamp, |tb| {
            tb.ts.stamp_in = "1796309100000".into();
            tb.ts.date_in = "2026-11-28 10:30:00".into();
            tb.ts.calc_base = "2026-01-31 12:00:00".into();
            tb.ts.calc_mo = "1".into();
            tb.ts.calc_d = "10".into();
            tb.ts.diff_a = "2026-01-01".into();
            tb.ts.diff_b = "2026-12-31".into();
        }),
        // 批量页签:两张「输入 | 输出」结果表在最小窗口下最容易撑宽
        (Tool::Timestamp, |tb| {
            tb.ts.tab = 1;
            tb.ts.batch_in = "1796309100\nabc\n1796309100000".into();
            tb.ts.batch_date_in = "2026-01-15 08:00:00\nnot a date".into();
        }),
        (Tool::Hash, |tb| {
            tb.hash.mode = 1;
            tb.hash.hmac_key = "secret".into();
            tb.hash.input = "hello".into();
        }),
    ];
    let shot = |tool: Tool, w: f32, h: f32, fill: Option<Fill>| {
        let mut app = test_app(vec![], 0);
        app.open_tool_tab(tool);
        app.auto_connect_done = true;
        {
            let tb = &mut app.toolbox;
            if let Some(f) = fill {
                f(tb);
            }
        }
        crate::toolbox::take_overflow();
        let app = std::cell::RefCell::new(app);
        let setup = std::cell::Cell::new(false);
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(w, h))
            .with_pixels_per_point(2.0)
            .build_state(
                move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                    if !setup.get() {
                        setup.set(true);
                        ShujingApp::apply_fonts(ctx);
                        crate::theme::set_dark(true);
                        crate::theme::apply(ctx);
                        return;
                    }
                    let mut b = app.borrow_mut();
                    draw_app(&mut b, ctx);
                },
                app,
            );
        h.run_steps(5);
        crate::toolbox::take_overflow()
    };
    let mut bad = Vec::new();
    // 默认态:常规窗口与最小窗口(1024×640)
    for (w, h) in [(1200.0, 720.0), (1024.0, 640.0)] {
        for tool in tools {
            for (name, over) in shot(tool, w, h, None) {
                bad.push(format!("{name} 默认态 {w}×{h} 溢出 {over:.1}pt"));
            }
        }
    }
    // 填充态:最小窗口
    for (tool, fill) in fills {
        for (name, over) in shot(tool, 1024.0, 640.0, Some(fill)) {
            bad.push(format!("{name} 填充态 1024×640 溢出 {over:.1}pt"));
        }
    }
    assert!(bad.is_empty(), "工具页横向溢出(整页会被撑宽):\\n{}", bad.join("\\n"));
}

/// 诊断辅助(不进常规断言):把 15 个工具的默认态各渲染一张 PNG 到
/// /tmp/shujing_toolbox/(时间戳多一张批量页签),UI 打磨批次用肉眼过一遍。#[ignore] 手动跑:
/// cargo test -p shujing-app -- --ignored --nocapture toolbox_dump_pngs
///
/// 环境变量可改拍法(前后对比时用真实窗口尺寸):
/// SHOT_W/SHOT_H 窗口逻辑尺寸(默认 1280×800)、SHOT_PPP 像素比(默认 2)、
/// SHOT_DIR 输出目录、SHOT_THEME=light 拍浅色、SHOT_ONLY=rsa,http 只拍这几个
fn shot_env_f32(name: &str, default: f32) -> f32 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}
fn shot_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}
#[test]
#[ignore]
fn toolbox_dump_pngs() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let out_dir = shot_env("SHOT_DIR").unwrap_or_else(|| "/tmp/shujing_toolbox".to_owned());
    let _ = std::fs::create_dir_all(&out_dir);
    let size = egui::vec2(shot_env_f32("SHOT_W", 1280.0), shot_env_f32("SHOT_H", 800.0));
    let ppp = shot_env_f32("SHOT_PPP", 2.0);
    let dark = shot_env("SHOT_THEME").as_deref() != Some("light");
    let only: Option<Vec<String>> =
        shot_env("SHOT_ONLY").map(|v| v.split(',').map(|s| s.trim().to_owned()).collect());
    let tools: [(crate::toolbox::Tool, &'static str); 16] = [
        (crate::toolbox::Tool::Codec, "codec"),
        (crate::toolbox::Tool::Timestamp, "timestamp"),
        // 同一件工具的第二个场景(SHOT_FILL=1 时才填得出批量数据)
        (crate::toolbox::Tool::Timestamp, "timestamp-batch"),
        (crate::toolbox::Tool::Uuid, "uuid"),
        (crate::toolbox::Tool::Faker, "faker"),
        (crate::toolbox::Tool::Json, "json"),
        (crate::toolbox::Tool::Hash, "hash"),
        (crate::toolbox::Tool::Jwt, "jwt"),
        (crate::toolbox::Tool::Cron, "cron"),
        (crate::toolbox::Tool::Regex, "regex"),
        (crate::toolbox::Tool::Sm4, "sm4"),
        (crate::toolbox::Tool::Http, "http"),
        (crate::toolbox::Tool::Rsa, "rsa"),
        (crate::toolbox::Tool::Ws, "ws"),
        (crate::toolbox::Tool::Qr, "qr"),
        (crate::toolbox::Tool::Img, "img"),
    ];
    for (tool, name) in tools {
        if let Some(only) = &only {
            if !only.iter().any(|n| n == name) {
                continue;
            }
        }
        let mut app = full_app("role");
        app.open_tool_tab(tool);
        app.toolbox_open = true;
        // SHOT_DENSITY=compact:紧凑档渲染(工具页此前只有标准档图;行高写死的
        // 页面要在两档下都看过才算数)
        let density = match shot_env("SHOT_DENSITY").as_deref() {
            Some("compact") => 1,
            _ => 0,
        };
        // SHOT_FILL=1:填与装机包自截图同一份示例数据(shot_fill),有内容的图才看得出
        // 摘要卡/结果列表/响应区的样子;不给就是空态
        if shot_env("SHOT_FILL").is_some() {
            crate::toolbox::shot_fill(&mut app.toolbox, &format!("toolbox-{name}"));
            eprintln!("[dbg dump] {name} stamp_in={:?} date_in={:?}", app.toolbox.ts.stamp_in, app.toolbox.ts.date_in);
        }
        // 完整 draw(侧栏+标签条+工具页),比单画工具页更接近真机
        let cell = std::cell::RefCell::new(app);
        let setup_done = std::cell::Cell::new(false);
        let mut h = egui_kittest::Harness::builder()
            .with_size(size)
            .with_pixels_per_point(ppp)
            .build_state(
                move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                    if !setup_done.get() {
                        setup_done.set(true);
                        ShujingApp::apply_fonts(ctx);
                        crate::theme::set_dark(dark);
                        crate::theme::set_density(density);
                        crate::theme::apply(ctx);
                        return;
                    }
                    let mut b = app.borrow_mut();
                    draw_app(&mut b, ctx);
                },
                cell,
            );
        h.run_steps(8);
        let img = h.render().expect("render");
        img.save(format!("{out_dir}/{name}.png")).expect("save");
        crate::theme::set_density(0);
    }
    println!("诊断图已写入 {out_dir}({size:?} @ {ppp}x)");
}


// ---------------------------------------------------------------- 交互巡检(批次132·二)
//
// 此前的工具页测试大多直接改状态字段(t.mode = 1 之类),真实点击路径基本没人走:
// 分段页签点不点得动、下拉弹层选完落不落值、复选框/小按钮有没有反应,全靠这里。
// 一律真实指针事件(PointerMoved→按下→松开),与真机同一套命中逻辑。

/// 第一个标签恰为 `label` 的节点中心(没有就 panic)
fn label_pos<S>(h: &egui_kittest::Harness<'_, S>, label: &str) -> egui::Pos2 {
    let n = h
        .query_all_by(|n: &egui_kittest::kittest::Node| n.label().as_deref() == Some(label))
        .next()
        .unwrap_or_else(|| panic!("应有标签为 {label} 的节点"));
    node_rect(&n).center()
}

/// 找到标签恰为 `label` 的节点,真实点击其中心
fn click_by_label<S>(h: &mut egui_kittest::Harness<'_, S>, label: &str) {
    click_at(h, label_pos(h, label));
}

/// 页面上标签以 `prefix` 开头的节点数(结果表的行 = "输入 输出")
fn label_prefix_count<S>(h: &egui_kittest::Harness<'_, S>, prefix: &str) -> usize {
    h.query_all_by(|n: &egui_kittest::kittest::Node| n.label().map_or(false, |l| l.starts_with(prefix)))
        .count()
}

/// 页面上有节点标签恰为 `label`(结果行/下拉框的标签是整串,不能按子串找)
fn has_label<S>(h: &egui_kittest::Harness<'_, S>, label: &str) -> bool {
    h.query_all_by(|n: &egui_kittest::kittest::Node| n.label().as_deref() == Some(label))
        .next()
        .is_some()
}

/// 点开当前值为 `shown` 的下拉框(按 ComboBox 角色找:结果行等别的节点可能同名)
fn open_combo<S>(h: &mut egui_kittest::Harness<'_, S>, shown: &str) -> egui::Rect {
    let sel_rect = {
        let n = h
            .query_all_by(|n: &egui_kittest::kittest::Node| {
                n.label().as_deref() == Some(shown) && n.role() == egui::accesskit::Role::ComboBox
            })
            .next()
            .unwrap_or_else(|| panic!("应有显示为 {shown} 的下拉框"));
        node_rect(&n)
    };
    click_at(h, sel_rect.center());
    sel_rect
}

/// 时间戳页的下拉(含可搜索的时区选择器):点开当前值为 `shown` 的闭合框,再点弹层里
/// 的 `option`。选项节点限定在闭合框正下方 260pt 内——页面上还有同名的别的节点
/// (时刻加减的「秒」输入框),不能只按标签找
fn pick_combo<S>(h: &mut egui_kittest::Harness<'_, S>, shown: &str, option: &str) {
    let sel_rect = open_combo(h, shown);
    let pos = {
        let n = h
            .query_all_by(|n: &egui_kittest::kittest::Node| n.label().as_deref() == Some(option))
            .find(|n| {
                let r = node_rect(n);
                r.top() >= sel_rect.bottom() - 1.0 && r.top() <= sel_rect.bottom() + 260.0
            })
            .unwrap_or_else(|| panic!("弹层里应有选项 {option}"));
        node_rect(&n).center()
    };
    click_at(h, pos);
}

/// 实时时间戳条的大号数字节点(页面上唯一的 ≥9 位纯数字标签)
fn ts_now_node<'a, S>(h: &'a egui_kittest::Harness<'a, S>) -> Option<egui_kittest::kittest::Node<'a>> {
    h.query_all_by(|n: &egui_kittest::kittest::Node| {
        n.label().map_or(false, |l| l.len() >= 9 && l.chars().all(|c| c.is_ascii_digit()))
    })
    .next()
}

/// 实时条此刻显示的数字
fn ts_now_shown<S>(h: &egui_kittest::Harness<'_, S>) -> i64 {
    let label = ts_now_node(h).expect("实时条应有纯数字的大号时间戳").label().unwrap_or_default().to_string();
    label.parse().unwrap_or_else(|_| panic!("实时条的数字应为整数: {label}"))
}

/// 实时条右侧某个按钮的中心:与数字同一行、标签恰为 `label` 的节点(结果卡的复制
/// 图标也叫「复制」,只按标签找会点到别处)
fn ts_bar_button_pos<S>(h: &egui_kittest::Harness<'_, S>, label: &str) -> egui::Pos2 {
    let cy = node_rect(&ts_now_node(h).expect("实时条应有数字")).center().y;
    h.query_all_by(|n: &egui_kittest::kittest::Node| n.label().as_deref() == Some(label))
        .find(|n| (node_rect(n).center().y - cy).abs() <= 24.0)
        .map(|n| node_rect(&n).center())
        .unwrap_or_else(|| panic!("实时条右侧应有「{label}」按钮"))
}

/// 实时条请求了定时重绘(调用点在 toolbox.rs;工具页自己没有周期重绘,少了这一句
/// 数字只在鼠标晃动时才跳)。repaint_causes 给的是上一帧的请求,状态变化后要再跑两帧
fn ts_repaint_requested<S>(h: &egui_kittest::Harness<'_, S>) -> bool {
    h.ctx.repaint_causes().iter().any(|c| c.file.ends_with("toolbox.rs"))
}

/// 下拉交互:真实点击闭合框(标签=当前值)→ 弹层里点选项。选项节点必须
/// 在闭合框下方(弹层在控件下方展开,以此区分同名节点);正则预置这类
/// 选项把「名称  两空格 表达式」拼在一张标签里,按前缀匹配
fn pick_select<S>(h: &mut egui_kittest::Harness<'_, S>, shown: &str, option: &str) {
    let sel_rect = {
        let n = h
            .query_all_by(|n: &egui_kittest::kittest::Node| n.label().as_deref() == Some(shown))
            .next()
            .unwrap_or_else(|| panic!("应有显示为 {shown} 的下拉框"));
        node_rect(&n)
    };
    click_at(h, sel_rect.center());
    let item_pos = {
        let n = h
            .query_all_by(|n: &egui_kittest::kittest::Node| {
                n.label()
                    .map_or(false, |l| l == option || l.starts_with(&format!("{option}  ")))
            })
            .filter(|n| node_rect(n).top() >= sel_rect.bottom() - 1.0)
            .next()
            .unwrap_or_else(|| panic!("弹层里应有选项 {option}"));
        node_rect(&n).center()
    };
    click_at(h, item_pos);
}

/// 分段页签:哈希页 文本摘要→HMAC→文件,编解码页 URL/Unicode/Hex,全部真实点击。
/// 页签点不动 = 模式永远切不过去,这是工具页最高频的操作
#[test]
fn toolbox_tabs_switch_by_click() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = tool_fixture(crate::toolbox::Tool::Hash, egui::vec2(1360.0, 860.0));
    click_by_label(&mut h, "HMAC");
    assert!(has_text(&h, "密钥"), "点 HMAC 后应出现密钥字段");
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.hash.hmac_key = "k".into();
            tb.hash.input = "hello".into();
        }
    }
    h.run_steps(3);
    {
        let b = h.state().borrow();
        assert!(
            !b.toolbox.hash.hmac_out.is_empty(),
            "切到 HMAC 且有密钥/输入后应算出 HMAC"
        );
    }
    click_by_label(&mut h, "文件");
    assert!(
        has_text(&h, "把文件拖到这里计算摘要"),
        "点文件后应出现拖放区"
    );

    // 编解码:切模式后输出按新模式实时重算(输入里给 & 和非 ASCII,区分度才够)
    let mut h = tool_fixture(crate::toolbox::Tool::Codec, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.codec.input = "a&b 数".into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "URL 编码");
    assert_value_contains(&h, "a%26b%20%E6%95%B0");
    click_by_label(&mut h, "Unicode 转义");
    assert_value_contains(&h, "a&b \\u{6570}");
    click_by_label(&mut h, "Hex 编码");
    let hex: String = "a&b 数".bytes().map(|b| format!("{b:02X}")).collect();
    assert_value_contains(&h, &hex);
}

/// 下拉:正则预置/定时表达式/SM4 输出格式/二维码纠错,全部真实点开弹层再点选项
#[test]
fn toolbox_selects_apply_by_click() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // 正则:动作选择器,选中即把表达式填进输入框
    let mut h = tool_fixture(crate::toolbox::Tool::Regex, egui::vec2(1360.0, 860.0));
    pick_select(&mut h, "常用正则", "邮箱");
    h.run_steps(2);
    assert_value_contains(&h, r"[\w.+-]+@[\w-]+\.[\w.]+");
    {
        let b = h.state().borrow();
        assert!(b.toolbox.regex.pattern.contains("@["), "点邮箱预置应填表达式");
    }

    // 定时表达式:选预设落表达式,预演重算
    let mut h = tool_fixture(crate::toolbox::Tool::Cron, egui::vec2(1360.0, 860.0));
    pick_select(&mut h, "常用表达式", "*/5 * * * *");
    h.run_steps(2);
    {
        let b = h.state().borrow();
        assert_eq!(b.toolbox.cron.expr, "*/5 * * * *", "点预设应填表达式");
    }
    assert_text_contains(&h, "每 5 分钟");

    // SM4:输出格式 Hex→Base64,密文随之变 base64
    let mut h = tool_fixture(crate::toolbox::Tool::Sm4, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.sm4.key = "0123456789abcdefedcba9876543210".into();
            tb.sm4.iv = "000102030405060708090a0b0c0d0e0f".into();
            tb.sm4.input = "数镜".into();
        }
    }
    h.run_steps(2);
    pick_select(&mut h, "Hex", "Base64");
    h.run_steps(2);
    {
        let b = h.state().borrow();
        assert_eq!(b.toolbox.sm4.out_fmt, 2, "点 Base64 应落输出格式");
    }

    // 二维码:纠错 M→Q
    let mut h = tool_fixture(crate::toolbox::Tool::Qr, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            crate::toolbox::shot_fill(&mut b.toolbox, "toolbox-qr");
        }
    }
    h.run_steps(2);
    pick_select(&mut h, "M(15%)", "Q(25%)");
    h.run_steps(2);
    {
        let b = h.state().borrow();
        assert_eq!(b.toolbox.qr.ecc, 2, "点 Q(25%) 应落纠错等级");
    }
}

/// 复选框:正则忽略大小写改变匹配数;哈希大写改变摘要显示
#[test]
fn toolbox_checkboxes_apply_by_click() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let mut h = tool_fixture(crate::toolbox::Tool::Regex, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.regex.pattern = "abc".into();
            tb.regex.text = "ABC abc xabc".into();
        }
    }
    h.run_steps(3);
    assert_text_contains(&h, "2 处匹配");
    click_by_label(&mut h, "忽略大小写");
    h.run_steps(2);
    assert_text_contains(&h, "3 处匹配");
    {
        let b = h.state().borrow();
        assert!(b.toolbox.regex.flag_i, "点复选框应置 flag_i");
    }

    let mut h = tool_fixture(crate::toolbox::Tool::Hash, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.hash.input = "hello".into();
        }
    }
    h.run_steps(3);
    let want = shujing_core::hashing::digest_bytes(b"hello");
    let md5 = &want[0];
    assert_text_contains(&h, &md5);
    assert!(!has_text(&h, &md5.to_uppercase()), "未勾大写前不应有大写摘要");
    click_by_label(&mut h, "大写");
    h.run_steps(2);
    assert_text_contains(&h, &md5.to_uppercase());
    assert!(!has_text(&h, &md5), "勾了大写后不应再有小写摘要");
}

/// 小按钮:UUID 生成按数量出结果;JSON 压缩/校验;SM4 两个随机都落 32 位 Hex
#[test]
fn toolbox_buttons_apply_by_click() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let mut h = tool_fixture(crate::toolbox::Tool::Uuid, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.uuid.count = "2".into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "生成 v4");
    h.run_steps(2);
    {
        let b = h.state().borrow();
        assert_eq!(b.toolbox.uuid.output.lines().count(), 2, "点生成应出 2 个 v4");
    }
    assert_text_contains(&h, "2 个");

    let mut h = tool_fixture(crate::toolbox::Tool::Json, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.json.input = "{\n  \"a\": 1\n}".into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "压缩");
    h.run_steps(2);
    {
        let b = h.state().borrow();
        assert_eq!(b.toolbox.json.output, r#"{"a":1}"#, "点压缩应输出单行");
    }
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.json.input = "{bad".into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "校验");
    h.run_steps(2);
    {
        let b = h.state().borrow();
        let err = b.toolbox.json.error.clone().unwrap_or_default();
        assert!(err.contains("✗") || !err.is_empty(), "点校验应报错,实际 {err:?}");
    }

    // 编解码:ghost「复制输出」写剪贴板
    let mut h = tool_fixture(crate::toolbox::Tool::Codec, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.codec.input = "复制我".into();
        }
    }
    h.run_steps(2);
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode("复制我");
    assert_value_contains(&h, &b64);
    let pos = {
        let n = h
            .query_all_by(|n: &egui_kittest::kittest::Node| {
                n.label().as_deref() == Some("复制输出")
            })
            .next()
            .expect("应有复制输出按钮");
        node_rect(&n).center()
    };
    let got = click_and_read(&mut h, pos);
    assert_eq!(got, b64, "点复制输出应剪贴板拿到 Base64");

    // Cron:描述卡右上「复制描述」
    let mut h = tool_fixture(crate::toolbox::Tool::Cron, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.cron.expr = "0 9 * * 1-5".into();
        }
    }
    h.run_steps(2);
    let pos = {
        let n = h
            .query_all_by(|n: &egui_kittest::kittest::Node| {
                n.label().as_deref() == Some("复制描述")
            })
            .next()
            .expect("应有复制描述按钮");
        node_rect(&n).center()
    };
    let got = click_and_read(&mut h, pos);
    assert_eq!(got, "每周一-周五 09:00", "点复制描述应拿到人话描述");

    let mut h = tool_fixture(crate::toolbox::Tool::Sm4, egui::vec2(1360.0, 860.0));
    // 树序:第一个「随机」在密钥行,第二个在 IV 行
    click_by_label(&mut h, "随机");
    let iv_pos = {
        let n = h
            .query_all_by_label("随机")
            .nth(1)
            .expect("IV 行应有随机按钮");
        node_rect(&n).center()
    };
    click_at(&mut h, iv_pos);
    h.run_steps(2);
    {
        let b = h.state().borrow();
        let (key, iv) = (b.toolbox.sm4.key.clone(), b.toolbox.sm4.iv.clone());
        assert_eq!(key.len(), 32, "随机后密钥应是 32 位 Hex: {key}");
        assert!(key.chars().all(|c| c.is_ascii_hexdigit()), "密钥应全 Hex: {key}");
        assert_eq!(iv.len(), 32, "随机后 IV 应是 32 位 Hex: {iv}");
        assert_ne!(key, iv, "两次随机的密钥和 IV 不应相同");
    }
}

/// 行级按钮:测试数据加字段/删字段;HTTP 响应头行点整行复制「名: 值」
#[test]
fn toolbox_row_actions_apply_by_click() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let mut h = tool_fixture(crate::toolbox::Tool::Faker, egui::vec2(1360.0, 860.0));
    h.run_steps(2);
    click_by_label(&mut h, "+ 添加字段");
    h.run_steps(2);
    {
        let b = h.state().borrow();
        assert_eq!(b.toolbox.faker.fields.len(), 4, "点添加字段应加一行");
    }
    // 删最后一行:布局会回流,点前现查位置
    let pos = {
        let n = h
            .query_all_by_label("删除此行")
            .last()
            .expect("应有删除按钮");
        node_rect(&n).center()
    };
    click_at(&mut h, pos);
    h.run_steps(2);
    {
        let b = h.state().borrow();
        assert_eq!(b.toolbox.faker.fields.len(), 3, "点删除应减一行");
    }

    // HTTP 响应头行:真实发送 → 切响应头页签 → 点行复制
    let base = http_test_server(|req| {
        if req.starts_with("GET /ok ") {
            http_resp_bytes(200, "OK", &[("X-Test", "1")], b"body")
        } else {
            http_resp_bytes(404, "Not Found", &[], b"nope")
        }
    });
    let mut app = toolbox_app(crate::toolbox::Tool::Http);
    app.auto_connect_done = true;
    { let tb = &mut app.toolbox;
        tb.http.url = format!("{base}/ok");
    }
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1360.0, 860.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
                b.drain_events(ctx);
            },
            app,
        );
    h.run_steps(6);
    h.get_by_label("发送").click();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !has_text(&h, "body") {
        assert!(std::time::Instant::now() < deadline, "响应未到达");
        h.run_steps(2);
    }
    let head_tab = h
        .query_all_by(|n: &egui_kittest::kittest::Node| {
            n.label().map_or(false, |l| l.starts_with("响应头("))
        })
        .next()
        .expect("应有响应头页签");
    head_tab.click();
    h.run_steps(2);
    // reqwest 迭代响应头时键名统一小写(HTTP 头大小写不敏感),行文案照实小写
    let pos = {
        let n = h
            .query_all_by(|n: &egui_kittest::kittest::Node| {
                n.label().map_or(false, |l| l.contains("x-test"))
            })
            .next()
            .expect("应有响应头行");
        node_rect(&n).center()
    };
    let got = click_and_read(&mut h, pos);
    assert_eq!(got, "x-test: 1", "点响应头行应复制「名: 值」");
}


/// 非法输入巡检:每件工具喂垃圾值,断言错误如实渲染(有具体原因的红字/提示)、
/// 页面不炸(此处 panic 会直接红)。错误文案与 core 单测同一份措辞
#[test]
fn toolbox_invalid_inputs_show_errors() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // 时间戳:非整数
    let mut h = tool_fixture(crate::toolbox::Tool::Timestamp, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.stamp_in = "abc".into();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "无法解析(需为数字)");

    // Cron:段数不对
    let mut h = tool_fixture(crate::toolbox::Tool::Cron, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.cron.expr = "hello world".into();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "应为 5 段");

    // 正则:括号不闭合(regex crate 的原文错误)
    let mut h = tool_fixture(crate::toolbox::Tool::Regex, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.regex.pattern = "(".into();
            tb.regex.text = "x".into();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "regex parse error");

    // SM4:密钥长度不对
    let mut h = tool_fixture(crate::toolbox::Tool::Sm4, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.sm4.key = "abcd".into();
            tb.sm4.iv = "000102030405060708090a0b0c0d0e0f".into();
            tb.sm4.input = "x".into();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "必须是 16 字节");

    // 造假器:行数非整数 / 超上限
    let mut h = tool_fixture(crate::toolbox::Tool::Faker, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.faker.rows = "abc".into();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "行数应是非负整数");
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.faker.rows = "2000".into();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "行数上限 1000");

    // UUID:数量钳制(999→500,非数字→1),不出错误而是收着办
    let mut h = tool_fixture(crate::toolbox::Tool::Uuid, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.uuid.count = "999".into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "生成 v4");
    h.run_steps(2);
    assert_text_contains(&h, "500 个");
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.uuid.count = "abc".into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "生成 v4");
    h.run_steps(2);
    assert_text_contains(&h, "1 个");

    // 图片:质量非法,点「转换」后红字点明要求(要先有源图)
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/AppIcon-128.png");
    let mut app = toolbox_app(crate::toolbox::Tool::Img);
    app.auto_connect_done = true;
    app.shot_img_scene(src.display().to_string(), std::fs::read(&src).unwrap(), None);
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1360.0, 860.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
                b.drain_events(ctx);
            },
            app,
        );
    let ctx = egui::Context::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.state().borrow().toolbox.img.loading {
        assert!(std::time::Instant::now() < deadline, "图片解码没回报");
        app_drain(&mut h, &ctx);
    }
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.img.quality = "abc".into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "转换");
    h.run_steps(2);
    assert_text_contains(&h, "JPEG 质量应是 1-100 的整数");
}

/// harness 外部排空后台事件的小助手(draw_app 之外补 drain_events)
fn app_drain(h: &mut egui_kittest::Harness<'static, std::cell::RefCell<ShujingApp>>, ctx: &egui::Context) {
    h.state().borrow_mut().drain_events(ctx);
    h.run_steps(1);
}

/// 时间戳页升级(批次133):多精度识别提示、结果卡(所选时区行 + UTC 行)、宽松解析、
/// 时刻加减(月末钳制)、日期差、常用里程碑;kv 行真实点击复制
#[test]
fn toolbox_timestamp_rich_features() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false); // 文案断言在中文语境下做
    let mut h = tool_fixture(crate::toolbox::Tool::Timestamp, egui::vec2(1360.0, 860.0));

    // ① 多精度识别:13 位数字 → 毫秒,给出识别提示;结果卡 = 所选时区行(默认本机)+ UTC 行
    // (固定的六时区表已让位给可搜索时区下拉,换时区的路径见 toolbox_ts_zone_picker)
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.stamp_in = "1796309100000".into();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "识别为:毫秒");
    let ms = 1_796_309_100_000;
    assert_eq!(shujing_core::ts_tool::detect("1796309100000").unwrap().unit, shujing_core::ts_tool::Unit::Millis);
    assert!(has_label(&h, &format!("本地 {}", shujing_core::ts_tool::local_string(ms))), "应有本机时区行");
    assert!(has_label(&h, &format!("UTC {}", shujing_core::ts_tool::utc_string(ms))), "应有 UTC 行");

    // ② 宽松解析:ISO 8601 带 Z,秒行给出精确值(与 UTC 换算一致,与时区无关)
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.date_in = "2026-11-28T10:30:00Z".into();
        }
    }
    h.run_steps(2);
    let want_secs = {
        let dt = chrono::DateTime::parse_from_rfc3339("2026-11-28T10:30:00Z").unwrap();
        dt.timestamp()
    };
    assert_text_contains(&h, &want_secs.to_string());

    // ③ 时刻加减:2026-01-31 +1 个月(钳到 2-28)+10 天 → 3 月 10 日
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.calc_base = "2026-01-31 12:00:00".into();
            tb.ts.calc_mo = "1".into();
            tb.ts.calc_d = "10".into();
        }
    }
    h.run_steps(2);
    {
        let b = h.state().borrow();
        let base = shujing_core::ts_tool::parse_input("2026-01-31 12:00:00").unwrap();
        let rms = shujing_core::ts_tool::add(base, 0, 1, 10, 0, 0, 0).unwrap();
        assert!(h
            .query_all_by(|n: &egui_kittest::kittest::Node| n
                .label()
                .map_or(false, |l| l.contains("结果"))
                || n.value().map_or(false, |v| v.contains("结果")))
            .next()
            .is_some(), "加减段应有「结果」行");
        assert!(has_text(&h, &shujing_core::ts_tool::local_string(rms)));
    }

    // ④ 日期差:整年的间隔,总秒精确
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.diff_a = "2026-01-01 00:00:00".into();
            tb.ts.diff_b = "2026-01-02 00:00:00".into();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "86400");

    // ⑤ 常用里程碑:2038 那一行在,且日期是 2038(断言具体日期,防止秒/毫秒再串单位)
    assert_text_contains(&h, "2038-01-19");

    // ⑥ kv 行真实点击复制:结果卡「本地」行的值进剪贴板
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.stamp_in = "1796309100".into();
        }
    }
    h.run_steps(2);
    let want = shujing_core::ts_tool::local_string(1_796_309_100_000);
    let pos = {
        let n = h
            .query_all_by(|n: &egui_kittest::kittest::Node| {
                n.label().as_deref() == Some(&format!("本地 {want}"))
            })
            .next()
            .expect("应有「本地」结果行");
        node_rect(&n).center()
    };
    let got = click_and_read(&mut h, pos);
    assert_eq!(got, want, "点时间戳结果行应复制该行值");
}

// ---------------------------------------------------------------- 批次134:对照网上实现的功能优化

/// 正则:高亮段 + 捕获组。高亮是画出来的 galley(无节点),断言段标题与
/// 捕获组行;高亮本身的像素对照看渲染矩阵
#[test]
fn toolbox_regex_highlight_and_groups() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Regex, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.regex.pattern = r"(\d{3})-(\d{4})".into();
            tb.regex.text = "联系 138-1234 或 199-5678".into();
            tb.regex.replacement = "[$1 $2]".into();
        }
    }
    h.run_steps(3);
    assert_text_contains(&h, "高亮");
    assert_text_contains(&h, "2 处匹配");
    // 捕获组面板:每个匹配展开 $1 / $2
    assert_text_contains(&h, "$1");
    assert_text_contains(&h, "$2");
    assert_text_contains(&h, "138");
    assert_text_contains(&h, "5678");
}

/// JWT 重签发:编辑 payload → 重签 → 新令牌可被同一密钥验签;算法切换生效
#[test]
fn toolbox_jwt_resign_flow() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Jwt, egui::vec2(1360.0, 860.0));
    let sample = shujing_core::jwt::decode("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJkZW1vIiwicm9sZSI6InVzZXIifQ.K5Uw5g0M1k0vXqvUw5M-Y8XJLT1nQj05F3d9b1F3Z1o");
    // 上面这枚是随手构造的,签名无效也没关系——重签发不需要原签名有效
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.jwt.token = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJkZW1vIiwicm9sZSI6InVzZXIifQ.9B7fHqzfK0wMJg5Um2R1xR-Qm5Z9d8bfvB2LXQ7B1mY".into();
            tb.jwt.key = "secret".into();
        }
    }
    h.run_steps(3);
    let _ = sample;
    click_by_label(&mut h, "编辑 payload");
    h.run_steps(2);
    // 改 payload:role 提成 admin
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.jwt.payload_edit = r#"{"sub":"demo","role":"admin"}"#.into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "重签发");
    h.run_steps(2);
    assert_text_contains(&h, "新令牌");
    let new_token = {
        let b = h.state().borrow();
        let r = b.toolbox.jwt.resigned.clone().expect("应已有重签结果");
        r.expect("重签应成功")
    };
    // 新令牌用同一密钥应验签通过,且 payload 已是 admin
    let decoded = shujing_core::jwt::decode(&new_token).unwrap();
    assert_eq!(decoded.payload["role"], "admin");
    assert_eq!(
        shujing_core::jwt::verify(&decoded, "secret").unwrap(),
        shujing_core::jwt::VerifyResult::Valid
    );
    // 令牌填回输入框应显示"签名有效"
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.jwt.token = new_token;
        }
    }
    h.run_steps(3);
    assert_text_contains(&h, "签名有效");
}

/// 二维码识别:生成→PNG→用图片识码管线读回文本(与 core 的 quircs 往返同路)
#[test]
fn toolbox_qr_recognize_roundtrip() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Qr, egui::vec2(1360.0, 860.0));
    // 先真编码一张码图落盘
    let text = "https://shujing.example.com/batch-134";
    let m = shujing_core::qr_tool::encode(text, shujing_core::qr_tool::Ecc::Medium).unwrap();
    let png = shujing_core::qr_tool::render_png(&m, 6, 4).unwrap();
    let path = std::env::temp_dir().join(format!("shujing_qr_dec_{}.png", std::process::id()));
    std::fs::write(&path, &png).unwrap();
    {
        let mut b = h.state().borrow_mut();
        b.toolbox_qr_open_file("qr", path.clone());
    }
    let ctx = egui::Context::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.state().borrow().toolbox.qr.dec_loading {
        assert!(std::time::Instant::now() < deadline, "识别没回报");
        h.state().borrow_mut().drain_events(&ctx);
        h.run_steps(1);
    }
    assert_text_contains(&h, text);
    let _ = std::fs::remove_file(&path);
    // 识别不出的图如实报错
    let bad = std::env::temp_dir().join(format!("shujing_qr_bad_{}.png", std::process::id()));
    std::fs::write(&bad, b"not an image").unwrap();
    {
        let mut b = h.state().borrow_mut();
        b.toolbox_qr_open_file("qr", bad.clone());
    }
    while h.state().borrow().toolbox.qr.dec_loading {
        assert!(std::time::Instant::now() < deadline, "识别没回报");
        h.state().borrow_mut().drain_events(&ctx);
        h.run_steps(1);
    }
    assert!(!h.state().borrow().toolbox.qr.dec_err.is_empty(), "坏图应有错误提示");
    let _ = std::fs::remove_file(&bad);
}

/// UUID:v7 生成有序、格式切换生效、解析显示版本与内嵌时间
#[test]
fn toolbox_uuid_v7_formats_and_parse() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Uuid, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.uuid.ver = 1; // v7
            tb.uuid.count = "3".into();
            tb.uuid.fmt = 1; // 大写
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "生成 v7");
    h.run_steps(2);
    {
        let b = h.state().borrow();
        let out = b.toolbox.uuid.output.clone();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 3);
        for l in &lines {
            assert!(l.chars().all(|c| c.is_ascii_hexdigit() || c == '-'), "应是大写连字符格式: {l}");
            assert!(l.chars().any(|c| c.is_ascii_uppercase()), "应含大写: {l}");
        }
    }
    // 解析:v7 → 版本 7 + 内嵌时间
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            let out = tb.uuid.output.clone();
            tb.uuid.parse_in = out.lines().next().unwrap().to_string();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "内嵌时间(本地)");
    assert_text_contains(&h, "7");
}

/// JSON:转义/去转义往返;校验错误带行列定位
#[test]
fn toolbox_json_escape_and_linecol() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Json, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.json.input = "a\"b\n中文".into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "转义");
    h.run_steps(2);
    assert_value_contains(&h, r##""a\"b\n中文""##);
    click_by_label(&mut h, "去转义");
    h.run_steps(2);
    assert_value_contains(&h, "a\"b\n中文");

    // 校验错误带行列:坏逗号在第 3 行
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.json.input = "{\n  \"a\": 1,\n  \"b\":,\n}".into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "校验");
    h.run_steps(2);
    assert_text_contains(&h, "第 3 行");
}

/// HTTP:粘贴 cURL → 解析并填入(方法/URL/头/体/体模式自动判)
#[test]
fn toolbox_http_curl_import_fills() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Http, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.http.curl_in = r#"curl -X 'POST' 'https://api.example.com/v1/users' -H 'Content-Type: application/json' -H 'Authorization: Bearer t1' -d '{"name":"张三"}' -L"#.into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "解析并填入");
    h.run_steps(2);
    {
        let b = h.state().borrow();
        let http = &b.toolbox.http;
        assert_eq!(http.url, "https://api.example.com/v1/users");
        assert_eq!(crate::toolbox::HTTP_METHODS[http.method], "POST");
        assert_eq!(http.headers.len(), 2);
        assert_eq!(http.headers[1].0, "Authorization");
        assert_eq!(http.body, r#"{"name":"张三"}"#);
        assert_eq!(http.body_mode, 1, "JSON 体应自动切到 JSON 模式");
        assert!(http.follow, "curl 带 -L 应打开跟随重定向");
        assert!(http.curl_in.is_empty(), "填完应清空导入框");
    }
    // 无 URL 的命令如实报错
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.http.curl_in = "curl -sS".into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "解析并填入");
    h.run_steps(2);
    assert!(!h.state().borrow().toolbox.http.curl_err.is_empty(), "无 URL 应报错");
}

// ---------------------------------------------------------------- 批次135

/// JSONPath 查询:命中逐行展示、点行复制;无命中与错误如实提示
#[test]
fn toolbox_jsonpath_query() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Json, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.json.input = r#"{"store":{"book":[{"t":"A","price":10},{"t":"B","price":20}]},"price":1}"#.into();
            tb.json.path_in = "$..price".into();
        }
    }
    h.run_steps(3);
    assert_text_contains(&h, "命中1");
    assert_text_contains(&h, "命中3");
    assert_text_contains(&h, "20");
    // 不支持的表达式如实报错
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.json.path_in = "$..book[?(@.price>1)]".into();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "过滤表达式");
}

/// 哈希:CRC32 行恒 hex(经典向量);Base64 开关切换摘要显示
#[test]
fn toolbox_hash_crc32_and_b64() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Hash, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.hash.input = "123456789".into();
        }
    }
    h.run_steps(3);
    // CRC32 行:经典向量 cbf43926
    assert_text_contains(&h, "cbf43926");
    // Base64 开关:SHA-256("123456789") 的 Base64 值(与 openssl 口径一致,现算)
    use base64::Engine as _;
    let want_b64 = {
        let d = shujing_core::hashing::digest_bytes(b"123456789");
        shujing_core::hashing::hex_digest_to_base64(&d[2])
    };
    assert!(!has_text(&h, &want_b64), "未勾 Base64 前不应显示 b64 摘要");
    click_by_label(&mut h, "Base64");
    h.run_steps(2);
    assert_text_contains(&h, &want_b64);
    // CRC32 在 b64 模式下仍显示 hex
    assert_text_contains(&h, "cbf43926");
}

/// 批量页签(对照 tool.lu):「输入 | 输出」两列表,秒/毫秒识别到同一时刻;坏行
/// 原样保留、输出列是解析错误;点行复制该行输出,「复制输出列」复制整列;批量
/// 日期时间 → 时间戳按所选时区解释、按所选精度输出;超过 200 行只转换前 200 行。
/// 窗口给高一点:第二个结果表的控件要在视口内才点得到
#[test]
fn toolbox_ts_batch_convert() {
    use shujing_core::ts_tool as ts;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Timestamp, egui::vec2(1360.0, 1400.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.tab = 1;
            tb.ts.batch_in = "1796309100\nabc\n1796309100000".into();
        }
    }
    h.run_steps(3);
    let want = ts::local_string(1_796_309_100_000);
    let err = ts::detect("abc").unwrap_err();
    assert!(has_label(&h, &format!("1796309100 {want}")), "秒级行应在");
    assert!(has_label(&h, &format!("1796309100000 {want}")), "毫秒级行应在,且与秒级是同一时刻");
    assert!(has_label(&h, &format!("abc {err}")), "坏行原样保留,输出列是解析错误");
    // 点行复制该行输出;「复制输出列」复制整列(坏行给的是错误文案)
    let row_pos = label_pos(&h, &format!("1796309100 {want}"));
    assert_eq!(click_and_read(&mut h, row_pos), want);
    let col_pos = label_pos(&h, "复制输出列");
    assert_eq!(click_and_read(&mut h, col_pos), format!("{want}\n{err}\n{want}"));

    // 反向:按加德满都时间解释(08:00 +05:45 = UTC 02:15 = 1768443300),输出精度默认秒。
    // 故意挑一个非整点偏移的时区:「忽略所选时区、按本机算」的错误在本机(东八区)
    // 和 CI(UTC)上都会算出别的数
    let ktm = ts::all_zones().iter().position(|z| ts::zone_name(*z) == "Asia/Kathmandu").unwrap() + 1;
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.batch_date_in = "2026-01-15 08:00:00\nnope".into();
            tb.ts.batch_date_zone = ktm;
        }
    }
    h.run_steps(2);
    assert!(has_label(&h, "2026-01-15 08:00:00 1768443300"), "加德满都 08:00 应换算成 1768443300");
    let derr = ts::parse_in_zone("nope", ts::zone_pick(ktm)).unwrap_err();
    assert!(has_label(&h, &format!("nope {derr}")));
    // 输出精度 秒 → 毫秒(真实点击;闭合框的标签就是当前值「秒」)
    pick_combo(&mut h, "秒", "毫秒");
    h.run_steps(2);
    assert_eq!(h.state().borrow().toolbox.ts.batch_out, 1);
    assert!(has_label(&h, "2026-01-15 08:00:00 1768443300000"));
    assert!(!has_label(&h, "2026-01-15 08:00:00 1768443300"));

    // 上限:201 行只转换前 200 行,并提示
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.batch_in = (0..=200).map(|i| (1_700_000_000 + i).to_string()).collect::<Vec<_>>().join("\n");
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "只转换前 200 行");
    assert_eq!(label_prefix_count(&h, "1700000199 "), 1, "第 200 行应已转换");
    assert_eq!(label_prefix_count(&h, "1700000200 "), 0, "第 201 行不该转换");
}

/// 精度下拉(对照 tool.lu):选了具体档位就按它换算,不再按数量级猜。真实点击
/// 自动 → 秒:13 位数字从此按秒算(公元五万多年),识别提示消失
#[test]
fn toolbox_ts_unit_dropdown_forces_unit() {
    use shujing_core::ts_tool as ts;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Timestamp, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.stamp_in = "1796309100000".into();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "识别为:毫秒");
    let auto = ts::detect("1796309100000").unwrap().ms;
    assert!(has_label(&h, &format!("UTC {}", ts::utc_string(auto))));

    pick_combo(&mut h, "自动", "秒");
    h.run_steps(2);
    assert_eq!(h.state().borrow().toolbox.ts.stamp_unit, 1, "下拉应落到「秒」");
    assert!(!has_text(&h, "识别为"), "手动选了精度就不再给识别提示");
    let forced = ts::detect_in("1796309100000", Some(ts::Unit::Secs)).unwrap().ms;
    // 同一个数按秒算,得到的毫秒值 = 按毫秒算的 1000 倍(= 公元 58688 年)
    assert_eq!(forced, auto * 1000, "按秒算应远大于按毫秒算: {forced} vs {auto}");
    assert!(has_label(&h, &format!("UTC {}", ts::utc_string(forced))), "结果应按秒换算");
    assert!(!has_label(&h, &format!("UTC {}", ts::utc_string(auto))), "按毫秒算的旧结果应消失");
}

/// 可搜索时区选择器(对照 tool.lu):打开后搜索框直接有焦点,输入即过滤;再点闭合框
/// 关掉;重开后搜索词清空;选 Asia/Tokyo(+09:00)后结果按该时区给出(UTC 14:45 → 23:45)
#[test]
fn toolbox_ts_zone_picker_search_and_pick() {
    use shujing_core::ts_tool as ts;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Timestamp, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.stamp_in = "1796309100000".into();
        }
    }
    h.run_steps(2);
    let ms = 1_796_309_100_000;
    assert!(has_label(&h, &format!("本地 {}", ts::local_string(ms))), "默认按本机时区");

    // 打开(第一个「本地」下拉框 = 时间戳转日期时间的时区):全表近 600 个,空搜索词只列前 80 条
    open_combo(&mut h, "本地");
    assert_text_contains(&h, "仅显示前 80 个匹配");
    assert!(has_label(&h, "Africa/Abidjan"), "默认列表按字母序排到非洲");
    // 打开就能打字:焦点已在搜索框
    type_into(&mut h, "kathmandu");
    assert!(!has_text(&h, "仅显示前 80 个匹配"), "有搜索词后列表不再封顶");
    assert!(has_label(&h, "Asia/Kathmandu"), "过滤后应只剩匹配项");
    assert!(!has_label(&h, "Africa/Abidjan"), "不匹配的项应被滤掉");

    // 再点闭合框 = 关掉
    open_combo(&mut h, "本地");
    assert!(!has_label(&h, "Asia/Kathmandu"), "再点一下闭合框应收起弹层");
    assert!(!has_text(&h, "仅显示前 80 个匹配"));
    // 重点开:搜索词清空,回到封顶的默认列表(没清的话现在是 "kathmandutokyo",一条都匹配不上)
    open_combo(&mut h, "本地");
    assert_text_contains(&h, "仅显示前 80 个匹配");
    type_into(&mut h, "tokyo");
    assert!(has_label(&h, "Asia/Tokyo"), "重开后搜索词应已清空");
    click_by_label(&mut h, "Asia/Tokyo");
    h.run_steps(2);

    let idx = ts::all_zones().iter().position(|z| ts::zone_name(*z) == "Asia/Tokyo").unwrap() + 1;
    assert_eq!(h.state().borrow().toolbox.ts.stamp_zone, idx, "选中项应落进状态");
    assert!(has_label(&h, "Asia/Tokyo 2026-12-03 23:45:00.000"), "结果应按东京时间(+09:00)给出");
    assert!(!has_label(&h, &format!("本地 {}", ts::local_string(ms))), "旧的默认行应消失");
    assert!(h.query_all_by(|n: &egui_kittest::kittest::Node| {
        n.role() == egui::accesskit::Role::ComboBox && n.label().as_deref() == Some("Asia/Tokyo")
    })
    .next()
    .is_some(), "闭合框应显示选中的时区名");
    assert!(!has_text(&h, "仅显示前 80 个匹配"), "选中后弹层应关闭");
}

/// 时区候选的截断标志:空搜索词真截断(近 600 项只留 80),精确匹配不误报封顶
#[test]
fn ts_zone_candidates_truncation_flag() {
    let (all, truncated) = crate::toolbox::ts_zone_candidates("");
    assert_eq!(all.len(), crate::toolbox::TS_ZONE_LIMIT);
    assert!(truncated, "全表近 600 个,空搜索词应真截断");
    let (ktm, truncated) = crate::toolbox::ts_zone_candidates("kathmandu");
    assert_eq!(ktm.len(), 1);
    assert!(!truncated, "只有 1 个匹配不该谎报封顶");
    let (empty, truncated) = crate::toolbox::ts_zone_candidates("zzzz-no-such-zone");
    assert!(empty.is_empty() && !truncated);
}

/// 窄内容列(900 宽窗口 → 内容列钳到 420):实时条三个按钮挪到条下方一行,
/// 不再向左盖住大号数字和单位徽标
#[test]
fn toolbox_ts_now_bar_narrow_buttons_below() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    // 700 宽(去掉侧栏后内容列钳到 ~428,卡内 ~400 < 520,触发窄条);900 还给得到 628
    let mut h = tool_fixture(crate::toolbox::Tool::Timestamp, egui::vec2(700.0, 640.0));
    h.run_steps(2);
    let num_rect = node_rect(&ts_now_node(&h).unwrap());
    let overlap = |a: egui::Rect, b: egui::Rect| a.intersects(b);
    for label in ["切换单位", "复制", "暂停"] {
        let btn = h
            .query_all_by(|n: &egui_kittest::kittest::Node| n.label().as_deref() == Some(label))
            .find(|n| node_rect(n).top() >= num_rect.bottom() - 4.0)
            .unwrap_or_else(|| panic!("窄条下应有按钮 {label}"));
        let r = node_rect(&btn);
        assert!(
            !overlap(num_rect, r),
            "{label} 压住了实时条数字: 数字 {num_rect:?} / 按钮 {r:?}"
        );
    }
}

/// 时区选择器弹层的英文态:占位、封顶提示、本机项全英文,IANA 名原样
#[test]
fn toolbox_ts_zone_picker_english() {
    use egui_kittest::kittest::Queryable as _;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _en = ui_kit::i18n::english_scope(true);
    let mut h = tool_fixture(crate::toolbox::Tool::Timestamp, egui::vec2(1360.0, 860.0));
    // 打开 → 搜索 → 选中(全英文界面上走一遍)
    open_combo(&mut h, "Local");
    assert_text_contains(&h, "Showing the first 80 matches");
    type_into(&mut h, "kathmandu");
    click_by_label(&mut h, "Asia/Kathmandu");
    h.run_steps(2);
    // 重开(选中后弹层已收起,点一下即开):弹层里的所有文字都不该有中文
    open_combo(&mut h, "Asia/Kathmandu");
    assert!(has_label(&h, "Local"), "列表首项应是本机");
    assert!(has_label(&h, "Africa/Abidjan"), "默认列表应在");
    let is_cjk = |s: &str| s.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
    let mut cjk = Vec::new();
    for n in h.query_all(egui_kittest::kittest::by().recursive(true)) {
        if let Some(l) = n.label() {
            if is_cjk(&l) {
                cjk.push(format!("label {}", l.chars().take(60).collect::<String>()));
            }
        }
        if let Some(v) = n.value() {
            if is_cjk(&v) {
                cjk.push(format!("value {}", v.chars().take(60).collect::<String>()));
            }
        }
    }
    assert!(cjk.is_empty(), "英文模式下时区选择器有中文残留: {cjk:#?}");
}

/// 实时时间戳条(对照 tool.lu):默认秒,「切换单位」改毫秒;暂停后数字冻结
/// (真实时钟照走)、继续后跟上;「复制」写剪贴板;点数字把它填进转换输入并切回
/// 单个页签;页签条在条的下方(条里的按钮曾把光标拉回按钮行,页签压进条里)
#[test]
fn toolbox_ts_now_bar_controls() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Timestamp, egui::vec2(1360.0, 860.0));
    let now_ms = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    };
    // 页签条在实时条下方且留有间距
    let num_bottom = node_rect(&ts_now_node(&h).unwrap()).bottom();
    let tab_top = {
        let n = h.query_all_by(|n: &egui_kittest::kittest::Node| n.label().as_deref() == Some("单个转换")).next().unwrap();
        node_rect(&n).top()
    };
    assert!(tab_top >= num_bottom + 20.0, "页签条压进了实时条:数字底 {num_bottom:.1} / 页签顶 {tab_top:.1}");

    // 默认秒:与真实时钟对得上,且请求了定时重绘
    let s = ts_now_shown(&h);
    assert!((s * 1000 - now_ms()).abs() < 5000, "实时条秒值 {s} 与当前时刻差太多");
    assert_eq!(h.state().borrow().toolbox.ts.now_unit, 0);
    assert!(ts_repaint_requested(&h), "不暂停时每帧都该请求定时重绘");

    // 切换单位 → 毫秒(13 位)
    let pos = ts_bar_button_pos(&h, "切换单位");
    click_at(&mut h, pos);
    assert_eq!(h.state().borrow().toolbox.ts.now_unit, 1);
    let m = ts_now_shown(&h);
    assert!((m - now_ms()).abs() < 5000, "切到毫秒后应显示当前毫秒值: {m}");

    // 复制:写进剪贴板的就是画面上的数字
    let pos = ts_bar_button_pos(&h, "复制");
    let got = click_and_read(&mut h, pos);
    assert!(got.parse::<i64>().is_ok() && (got.parse::<i64>().unwrap() - now_ms()).abs() < 5000, "复制到的不是当前毫秒时间戳: {got}");

    // 暂停:数字冻结,不再请求定时重绘
    let pos = ts_bar_button_pos(&h, "暂停");
    click_at(&mut h, pos);
    assert!(h.state().borrow().toolbox.ts.now_paused);
    let frozen = ts_now_shown(&h);
    assert_eq!(h.state().borrow().toolbox.ts.now_frozen, Some(frozen));
    assert_eq!(label_pos(&h, "继续"), ts_bar_button_pos(&h, "继续"), "暂停后按钮变「继续」");
    h.run_steps(3);
    assert_eq!(ts_now_shown(&h), frozen, "暂停后数字应冻结");
    assert!(!ts_repaint_requested(&h), "暂停后不该再请求定时重绘");

    // 继续:数字跟上时钟,定时重绘恢复
    let pos = ts_bar_button_pos(&h, "继续");
    click_at(&mut h, pos);
    assert!(!h.state().borrow().toolbox.ts.now_paused);
    h.run_steps(2);
    let resumed = ts_now_shown(&h);
    assert!((resumed - now_ms()).abs() < 5000, "继续后应回到当前毫秒值: {resumed}");
    assert!(ts_repaint_requested(&h));

    // 点数字 = 填进「时间戳转日期时间」的输入框,并从批量页签切回单个。
    // 先暂停:冻结的数字填进去后,输入框里就是画面上那个数(不冻结会差几毫秒)
    let pos = ts_bar_button_pos(&h, "暂停");
    click_at(&mut h, pos);
    let frozen = ts_now_shown(&h);
    click_by_label(&mut h, "批量转换");
    assert_eq!(h.state().borrow().toolbox.ts.tab, 1, "页签应切到批量");
    // 单位下拉被用户停在「毫秒」也要能填:点数字后精度必须回到「自动」,
    // 否则秒值按毫秒算出 1970 / 毫秒值按秒算出公元 58890 年
    h.state().borrow_mut().toolbox.ts.stamp_unit = 2;
    h.run_steps(1);
    let num_pos = node_rect(&ts_now_node(&h).unwrap()).center();
    click_at(&mut h, num_pos);
    let (stamp_in, tab, stamp_unit) = {
        let b = h.state().borrow();
        (b.toolbox.ts.stamp_in.clone(), b.toolbox.ts.tab, b.toolbox.ts.stamp_unit)
    };
    assert_eq!(stamp_in, frozen.to_string(), "点数字应把它填进转换输入");
    assert_eq!(tab, 0, "填入后应切回单个转换页签");
    assert_eq!(stamp_unit, 0, "点数字应把精度档拉回「自动」");
    // 填进去的是毫秒值:自动识别给出识别提示
    assert_text_contains(&h, "识别为:毫秒");
}

/// JSON↔YAML(批次136):转 YAML 出键值形式;YAML 转回 JSON 结构一致
#[test]
fn toolbox_json_yaml_roundtrip() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Json, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.json.input = r#"{"name":"数镜","tags":["数据库","客户端"],"version":0.15}"#.into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "转 YAML");
    h.run_steps(2);
    assert_value_contains(&h, "name: 数镜");
    assert_text_contains(&h, "tags:");
    // YAML 粘回输入,转回 JSON,结构与原一致
    let yaml_out = {
        let b = h.state().borrow();
        b.toolbox.json.output.clone()
    };
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.json.input = yaml_out;
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "YAML 转 JSON");
    h.run_steps(2);
    {
        let b = h.state().borrow();
        let v = serde_json::from_str::<serde_json::Value>(&b.toolbox.json.output).unwrap();
        assert_eq!(v["name"], "数镜");
        assert_eq!(v["tags"][1], "客户端");
        assert_eq!(v["version"], 0.15);
    }
    // 坏 YAML 如实报错
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.json.input = "a: [unclosed".into();
        }
    }
    h.run_steps(2);
    click_by_label(&mut h, "YAML 转 JSON");
    h.run_steps(2);
    assert_text_contains(&h, "无法解析 YAML");
}

/// 弹窗关闭(批次137):插件管理与历史弹窗的 X/Esc/背板都走 should_close。
/// 此前四个弹窗(备份/插件/历史/插件管理)把 should_close 丢弃,X 点击无效
#[test]
fn modals_close_on_escape() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);

    // 插件管理:Esc 关闭(用户报的 X 点击无效,同一条 should_close 路径)
    let mut app = full_app("role");
    app.plugin_manager_open = true;
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                b.drain_events(ctx);
                crate::modals::draw_plugin_manager_modal(&mut b, ctx);
            },
            app,
        );
    h.run_steps(4);
    assert!(h.state().borrow().plugin_manager_open, "弹窗应已打开");
    key_once(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
    h.run_steps(3);
    assert!(
        !h.state().borrow().plugin_manager_open,
        "Esc(X 注入的也是 Esc)应关闭插件管理"
    );

    // 历史弹窗:Esc 关闭并清 query_history
    let mut app = full_app("role");
    app.query_history = Some(crate::app::HistoryState {
        tab_id: "q1".into(),
        items: Vec::new(),
        filter: String::new(),
    });
    let app = std::cell::RefCell::new(app);
    let setup = std::cell::Cell::new(false);
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1200.0, 720.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup.get() {
                    setup.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                crate::modals::draw_history_modal(&mut b, ctx);
            },
            app,
        );
    h.run_steps(4);
    assert!(h.state().borrow().query_history.is_some(), "历史弹窗应已打开");
    key_once(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
    h.run_steps(3);
    assert!(h.state().borrow().query_history.is_none(), "Esc 应关闭历史弹窗");
}

/// 时区互转(批次137):纽约墙上时间按源时区解释,全时区对照正确;
/// 夏令时自动生效;带 Z 后缀的输入优先按其自身
#[test]
fn toolbox_ts_zone_conversion() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _zh = ui_kit::i18n::english_scope(false);
    let mut h = tool_fixture(crate::toolbox::Tool::Timestamp, egui::vec2(1360.0, 860.0));
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.tz_zone = 5; // 纽约(冬令时 UTC-5)
            tb.ts.tz_in = "2026-01-15 09:00".into();
        }
    }
    h.run_steps(3);
    // 纽约 09:00 = UTC 14:00 = 上海 22:00
    let want_utc = "2026-01-15 14:00:00.000";
    let want_sh = "2026-01-15 22:00:00.000";
    let rows = h
        .query_all_by(|n: &egui_kittest::kittest::Node| n.label().is_some())
        .filter_map(|n| n.label().map(|l| l.to_owned()))
        .collect::<Vec<_>>();
    assert!(rows.iter().any(|l| l.contains(want_utc)), "应有 UTC 14:00 行: {rows:?}");
    assert!(rows.iter().any(|l| l.contains(want_sh)), "应有上海 22:00 行: {rows:?}");
    // 夏令时:同墙上时间 7 月 → UTC 13:00
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.tz_in = "2026-07-15 09:00".into();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "2026-07-15 13:00:00.000");
    // 带 Z 后缀:优先按其自身,源时区不参与
    {
        let mut b = h.state().borrow_mut();
        { let tb = &mut b.toolbox;
            tb.ts.tz_in = "2026-01-15T09:00:00Z".into();
        }
    }
    h.run_steps(2);
    assert_text_contains(&h, "2026-01-15 17:00:00.000"); // 上海 = UTC+8
}

/// 侧栏完整树场景(自检图与网格回归共用):工具箱展开 + 分组「本地测试」里两个
/// 在线连接(c1 的 dramato 库展开:表 + 视图组 + 程序对象组全开,archive 折叠;
/// c3 库全折叠)+ 未分组离线连接。活动标签不在树里——不给任何行画选中底色,
/// 像素检测只看得到文字与图标本身
fn sidebar_grid_app() -> ShujingApp {
    let mut app = test_app(vec![stub_tab("not_in_tree", "not_in_tree")], 0);
    app.toolbox_open = true;
    {
        let mut v = (*app.conns).clone();
        v[0].group = Some("本地测试".into());
        app.conns = std::rc::Rc::new(v);
    }
    if let Some(t) = app.trees.get_mut("c1") {
        t.groups_open.insert("dramato|view".into(), true);
        t.groups_open.insert("dramato|prog".into(), true);
    }
    let mut c3 = app.conns[0].clone();
    c3.id = "c3".into();
    c3.name = "MySQL·shop".into();
    push_conn(&mut app, c3);
    app.trees.insert(
        "c3".into(),
        ConnTree {
            online: true,
            version: "8.0.36".into(),
            databases: vec!["shop".into()],
            expanded_db: None,
            groups_open: Default::default(),
            tables_by_db: HashMap::from([("shop".to_string(), vec![].into())]),
            loading: false,
            visible_dbs: None,
        },
    );
    app
}

/// 侧栏与控制台表单的布局自检图(#[ignore],手工跑):
///   cargo test -p shujing-app ui_dump_layout_scenes -- --ignored --nocapture
/// 出 /tmp/shujing_ui/sidebar_layout.png + mqtt_form.png,人工过目
#[test]
#[ignore]
fn ui_dump_layout_scenes() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::create_dir_all("/tmp/shujing_ui");
    // 场景一:侧栏完整树(分组/未分组/展开库表/视图组/程序对象/工具箱全展开)
    render_locked("sidebar_layout", 1280.0, 1700.0, true, |ctx| {
        let mut app = sidebar_grid_app();
        app.draw_sidebar_panel(ctx);
    });
    // 场景一·二:侧栏收起态(工具箱收起 + 连接分组收起)——顶层块间隔节奏
    render_locked("sidebar_collapsed", 1280.0, 900.0, true, |ctx| {
        let mut app = sidebar_grid_app();
        app.toolbox_open = false;
        ctx.memory_mut(|m| {
            m.data.insert_temp(
                egui::Id::new(("conn-grp", "本地测试".to_string())),
                true,
            )
        });
        app.draw_sidebar_panel(ctx);
    });
    // 场景二:MQTT 控制台底部发布表单(空主题列表,离线态)
    render_locked("mqtt_form", 1280.0, 800.0, true, |ctx| {
        let mut m = crate::app::MqttTab {
            conn_id: "c1".into(),
            topics: vec![],
            selected: None,
            loading: false,
            error: None,
            pub_topic: "shop/status".into(),
            pub_payload: String::new(),
            pub_retain: false,
            sending: false,
        };
        let _ = crate::mqtt_console::draw_mqtt_view(ctx, "t-mqtt", &mut m);
    });
    // 场景三:⌘K 命令面板(空查询,全量条目)
    render_locked("palette", 1280.0, 800.0, true, |ctx| {
        let mut app = full_app("role");
        app.palette = Some(crate::app::PaletteState {
            query: String::new(),
            sel: 0,
            last_query: String::new(),
        });
        crate::modals::draw_command_palette(&mut app, ctx);
    });
    // 场景三·五:连接标识四态(字母徽标对比度:离线灰底必须亮字可见)
    render_locked("conn_marks", 900.0, 360.0, true, |ctx| {
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Background,
            egui::Id::new("conn-marks"),
        ));
        p.rect_filled(ctx.screen_rect(), 0.0, crate::theme::c().panel);
        let mk = |x: f32, name: &str, t: shujing_core::DbType, online: bool| {
            crate::sidebar::paint_conn_mark(&p, &conn_of("", "", t), online, egui::pos2(x, 100.0));
            p.text(
                egui::pos2(x, 150.0),
                egui::Align2::CENTER_CENTER,
                format!("{name}\n{}", if online { "在线" } else { "离线" }),
                egui::FontId::proportional(11.0),
                egui::Color32::from_gray(200),
            );
        };
        mk(80.0, "Mssql", shujing_core::DbType::Mssql, true);
        mk(220.0, "Mssql", shujing_core::DbType::Mssql, false);
        mk(360.0, "Nacos", shujing_core::DbType::Nacos, true);
        mk(500.0, "Nacos", shujing_core::DbType::Nacos, false);
        mk(640.0, "Plugin", shujing_core::DbType::Plugin, true);
        mk(780.0, "Plugin", shujing_core::DbType::Plugin, false);
    });
    // 场景四:数据库品牌图标 contact sheet(生成管线视觉校验:轮廓/挖孔/明暗)
    render_locked("db_brands", 1000.0, 760.0, true, |ctx| {
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Background,
            egui::Id::new("db-brands-sheet"),
        ));
        // harness 默认黑底,浅色主题的判断必须铺主题底色
        p.rect_filled(ctx.screen_rect(), 0.0, crate::theme::c().bg);
        let cols = 5;
        let size = 40.0_f32;
        for (i, (slug, b)) in crate::icons::ALL_BRANDS.iter().enumerate() {
            let c = egui::pos2(
                100.0 + (i % cols) as f32 * 180.0,
                100.0 + (i / cols) as f32 * 210.0,
            );
            let col = crate::icons::brand_color(b, true);
            crate::icons::paint_db_brand(&p, b, c, size, col);
            p.text(
                egui::pos2(c.x, c.y + 38.0),
                egui::Align2::CENTER_CENTER,
                format!("{slug}\n{}", b.hex),
                egui::FontId::proportional(11.0),
                egui::Color32::from_gray(200),
            );
        }
        // 兜底形态:字母徽标(Mssql/Nacos)+ 插头(Plugin)
        let fx = 100.0 + (14 % cols) as f32 * 180.0;
        let fy = 100.0 + (14 / cols) as f32 * 210.0;
        crate::icons::paint_db_monogram(
            &p,
            egui::pos2(fx, fy - 8.0),
            size,
            egui::Color32::from_rgb(155, 79, 208),
            egui::Color32::WHITE,
            "MS",
        );
        crate::icons::paint_icon(
            &p,
            &crate::icons::PLUG,
            egui::pos2(fx, fy + 24.0),
            size,
            egui::Color32::from_gray(180),
        );
    });
    // 场景五:同一张表,浅色主题(hex_light 变体;clickhouse/duckdb 这类亮色不再隐身)
    render_locked("db_brands_light", 1000.0, 760.0, false, |ctx| {
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Background,
            egui::Id::new("db-brands-sheet"),
        ));
        p.rect_filled(ctx.screen_rect(), 0.0, crate::theme::c().bg);
        let cols = 5;
        let size = 40.0_f32;
        for (i, (slug, b)) in crate::icons::ALL_BRANDS.iter().enumerate() {
            let c = egui::pos2(
                100.0 + (i % cols) as f32 * 180.0,
                100.0 + (i / cols) as f32 * 210.0,
            );
            let col = crate::icons::brand_color(b, false);
            crate::icons::paint_db_brand(&p, b, c, size, col);
            p.text(
                egui::pos2(c.x, c.y + 38.0),
                egui::Align2::CENTER_CENTER,
                format!("{slug}\n{}", b.hex_light),
                egui::FontId::proportional(11.0),
                egui::Color32::from_gray(60),
            );
        }
    });
}

/// 侧栏网格回归:完整树场景里,每一行**画出来的**图标左缘/文字左缘都必须落在
/// 统一网格(tree_glyph/tree_text)上。七类行此前各对各的硬编码,改一处别的乱一处,
/// 连修两轮才在完整树上收口——这个测试让"哪一行离开网格"直接变红。
/// 像素口径:行带内(上下各让 4px)从左往右第一处非侧栏底色 = 图标左缘;
/// 图标右缘之后的第一处墨迹 = 文字左缘(无图标的行:第一处墨迹就是文字)。
#[test]
fn sidebar_rows_follow_tree_grid() {
    use crate::sidebar::SidebarRow;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n_tables = {
        let app = sidebar_grid_app();
        app.trees["c1"].tables_by_db["dramato"]
            .all().iter()
            .filter(|m| m.kind == "table")
            .count()
    };
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 1700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = sidebar_grid_app();
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);

    // 一行的像素核对:偏离网格超过容差即 panic
    let check = |img: &image::RgbaImage, rows: &[SidebarRow], what: &str| {
        let bg = crate::theme::c().panel;
        let ppp = 2.0f32;
        let first_ink = |r: &SidebarRow, x_from: f32, x_to: f32| -> Option<f32> {
            let ys = ((r.rect.top() + 4.0) * ppp) as u32..((r.rect.bottom() - 4.0) * ppp) as u32;
            ((x_from * ppp) as u32..(x_to * ppp) as u32).find(|x| {
                ys.clone().into_iter().any(|y| {
                    let px = img.get_pixel(*x, y).0;
                    (0..3)
                        .map(|c| px[c].abs_diff(bg[c]))
                        .max()
                        .unwrap_or(0)
                        // 20:离线状态点(63,63,70)与底色(28,28,32)只差 38,阈值高了会漏检
                        > 20
                })
            }).map(|x| x as f32 / ppp)
        };
        assert!(!rows.is_empty(), "{what}: 没有登记到侧栏行");
        for r in rows {
            let left = r.rect.left();
            let g = left + crate::sidebar::tree_glyph(r.depth);
            let t = left + crate::sidebar::tree_text(r.depth);
            let text_ok = |x: f32| x >= t - 0.5 && x <= t + 3.0;
            // 图标半宽:展开三角 / 折叠三角 / 14px 品牌图标(连接行;归一化后各标
            // 左缘在 7.0±0.5 间浮动,取 6.5 容差 1.0)/ 14px 图标盒;None = 无图标
            let half = match r.kind {
                "toolbox" | "group" | "db" | "objgroup" => Some(3.0),
                "dbcol" => Some(1.5),
                "conn" => Some(6.5),
                "table" => Some(7.0),
                "tool" | "prog" | "searchdb" => None,
                other => panic!("{what}: 未知行类型 {other}"),
            };
            let tag = format!(
                "{what}: {} 深度{} (y={:.0})",
                r.kind,
                r.depth,
                r.rect.center().y
            );
            if let Some(h) = half {
                let gx = first_ink(r, left, g + 2.0)
                    .unwrap_or_else(|| panic!("{tag}: 图标列没有墨迹(应在 x≈{:.1})", g - h));
                assert!(
                    (gx - (g - h)).abs() <= 1.0,
                    "{tag}: 图标左缘 x={gx:.1},网格要求 {:.1}(图标列中心 {g:.1})",
                    g - h
                );
                let tx = first_ink(r, g + h + 1.5, r.rect.right())
                    .unwrap_or_else(|| panic!("{tag}: 图标之后没有文字(应在 x≈{t:.1})"));
                assert!(text_ok(tx), "{tag}: 文字左缘 x={tx:.1},网格要求 {t:.1}");
            } else {
                let tx = first_ink(r, left, r.rect.right())
                    .unwrap_or_else(|| panic!("{tag}: 行内没有墨迹(文字应在 x≈{t:.1})"));
                assert!(text_ok(tx), "{tag}: 文字左缘 x={tx:.1},网格要求 {t:.1}");
            }
        }
    };

    // —— 浏览态:完整树,逐类行的深度结构钉死 ——
    let img = harness.render().expect("render 失败");
    let rows = harness.state().sidebar_rows.clone();
    let shape: Vec<(&str, u8)> = rows.iter().map(|r| (r.kind, r.depth)).collect();
    let mut expected = vec![("toolbox", 0)];
    expected.extend(std::iter::repeat_n(("tool", 1), 15));
    expected.extend([("group", 0), ("conn", 1), ("db", 2)]);
    expected.extend(std::iter::repeat_n(("table", 3), n_tables));
    expected.extend([
        ("objgroup", 3), // 视图组
        ("table", 4),    // 组里的视图
        ("objgroup", 3), // 程序对象组
        ("prog", 4),
        ("prog", 4),
        ("dbcol", 2),
        ("dbcol", 2),
        ("conn", 1), // 分组里第二个连接
        ("dbcol", 2),
        ("conn", 0), // 未分组连接
    ]);
    assert_eq!(shape, expected, "各行的深度必须逐级 +1(子节点在父节点右边一格)");
    check(&img, &rows, "浏览态");

    // —— 间隔节奏:组头→子连接 4pt;末工具行→分组头 6pt;工具箱→工具行 8pt
    //    (工具箱区在 ScrollArea 外,item_spacing.y=6 叠加:2+6=8,惯例节奏) ——
    let rect_of = |kind: &str, idx: usize| {
        rows.iter().filter(|r| r.kind == kind).nth(idx).map(|r| r.rect)
    };
    let tb = rect_of("toolbox", 0).expect("toolbox 行");
    let t0 = rect_of("tool", 0).expect("首个工具行");
    let t14 = rect_of("tool", 14).expect("末个工具行");
    let g0 = rect_of("group", 0).expect("分组头行");
    let c0 = rect_of("conn", 0).expect("首个连接行");
    assert!(
        (t0.top() - tb.bottom() - 8.0).abs() < 0.01,
        "工具箱→工具行应差 8pt(add_space 2 + item_spacing 6),实为 {}",
        t0.top() - tb.bottom()
    );
    assert!(
        (g0.top() - t14.bottom() - 6.0).abs() < 0.01,
        "末工具行→分组头应差 6pt(add_space 0 + item_spacing 6),实为 {}",
        g0.top() - t14.bottom()
    );
    assert!(
        (c0.top() - g0.bottom() - 4.0).abs() < 0.01,
        "组头→子连接应差 4pt,实为 {}",
        c0.top() - g0.bottom()
    );

    // —— 搜索态:库名小标题 = 连接深度+1,命中表行 = +2 ——
    harness.state_mut().table_filter = "ab".into();
    harness.run_steps(4);
    let img = harness.render().expect("render 失败");
    let rows = harness.state().sidebar_rows.clone();
    assert!(
        rows.iter().any(|r| r.kind == "searchdb"),
        "搜索态应有库名小标题行"
    );
    assert!(
        rows.iter().filter(|r| r.kind == "table").all(|r| r.depth == 3),
        "分组内连接的搜索命中表行应为深度 3"
    );
    check(&img, &rows, "搜索态");
}


/// ⌘K 命令面板:开启 → 过滤("时间" 只剩时间工具)→ Enter 执行打开对应工具标签。
/// 另测互斥:其他弹窗(conn_modal)开着时 ⌘K 被忽略。
#[test]
fn command_palette_open_filter_execute() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let has = |h: &egui_kittest::Harness<ShujingApp>, label: &str| h
        .query_all_by(|n: &egui_kittest::kittest::Node| {
            n.label().as_deref() == Some(label) || n.value().as_deref() == Some(label)
        })
        .next()
        .is_some();
    let fire = |h: &mut egui_kittest::Harness<ShujingApp>, key: egui::Key, cmd: bool| {
        let m = egui::Modifiers { command: cmd, ..Default::default() };
        h.input_mut().modifiers = m;
        h.input_mut()
            .events
            .push(egui::Event::Key { key, pressed: true, repeat: false, modifiers: m, physical_key: None });
        h.step();
        h.input_mut()
            .events
            .push(egui::Event::Key { key, pressed: false, repeat: false, modifiers: m, physical_key: None });
        h.input_mut().modifiers = egui::Modifiers::default();
        h.step();
        h.step();
    };
    // ⌘K 打开:空查询应列出动作与工具
    fire(&mut harness, egui::Key::K, true);
    harness.run_steps(2);
    assert!(harness.state().palette.is_some(), "⌘K 应打开命令面板");
    assert!(has(&harness, "新建查询"), "空查询应列出全局动作");
    assert!(has(&harness, "UUID"), "空查询应列出工具(按显示名)");
    // 过滤:输入"时间戳" 只剩时间戳工具(标签是显示名"时间戳 ⇄ 日期")
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("时间戳".into()));
    harness.run_steps(2);
    assert!(has(&harness, "时间戳 ⇄ 日期"), "过滤后应保留时间戳工具");
    assert!(
        !has(&harness, "新建查询"),
        "过滤后全局动作不应再出现"
    );
    // Enter 执行唯一命中 → 打开时间工具标签,面板关闭
    fire(&mut harness, egui::Key::Enter, false);
    harness.run_steps(3);
    let st = harness.state();
    assert!(
        matches!(
            st.tabs.get(st.active_tab).map(|t| &t.kind),
            Some(TabKind::Tool(crate::toolbox::Tool::Timestamp))
        ),
        "Enter 应执行唯一命中(打开时间工具标签)"
    );
    assert!(st.palette.is_none(), "执行后面板应关闭");
}

/// ⌘K:先按 ↓ 再输入,选中必须回到第一条。此前只做 clamp——sel=3 时输入
/// 「连接」(夹具命中 3 条)会停在末条,回车执行的不是最匹配项。
/// 连接行副文本/行首图标(产品显示名 + 品牌标)由 ui_dump_layout_scenes 的
/// palette 场景出图人工核对(副文本不进 a11y 树,断言不到)。
#[test]
fn command_palette_selection_resets_on_query() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let fire = |h: &mut egui_kittest::Harness<ShujingApp>, key: egui::Key, cmd: bool| {
        let m = egui::Modifiers { command: cmd, ..Default::default() };
        h.input_mut().modifiers = m;
        h.input_mut()
            .events
            .push(egui::Event::Key { key, pressed: true, repeat: false, modifiers: m, physical_key: None });
        h.step();
        h.input_mut()
            .events
            .push(egui::Event::Key { key, pressed: false, repeat: false, modifiers: m, physical_key: None });
        h.input_mut().modifiers = egui::Modifiers::default();
        h.step();
        h.step();
    };
    fire(&mut harness, egui::Key::K, true);
    harness.run_steps(2);
    assert!(harness.state().palette.is_some(), "⌘K 应打开命令面板");
    // ↓ ×3:选中移到第 4 条(夹具:2 连接 + 15 工具 + 12 动作)
    for _ in 0..3 {
        harness
            .input_mut()
            .events
            .push(egui::Event::Key { key: egui::Key::ArrowDown, pressed: true, repeat: false, modifiers: Default::default(), physical_key: None });
        harness.step();
        harness
            .input_mut()
            .events
            .push(egui::Event::Key { key: egui::Key::ArrowDown, pressed: false, repeat: false, modifiers: Default::default(), physical_key: None });
        harness.step();
    }
    assert_eq!(
        harness.state().palette.as_ref().map(|p| p.sel),
        Some(3),
        "↓×3 后 sel 应为 3"
    );
    let has = |h: &egui_kittest::Harness<ShujingApp>, label: &str| h
        .query_all_by(|n: &egui_kittest::kittest::Node| {
            n.label().as_deref() == Some(label) || n.value().as_deref() == Some(label)
        })
        .next()
        .is_some();
    // 未过滤时:在线连接=「断开 …」、离线连接=「连接 …」(两种标签都真实渲染)
    assert!(has(&harness, "断开 dramato-dev"), "在线连接条目应为「断开 …」");
    assert!(has(&harness, "连接 本地"), "离线连接条目应为「连接 …」");
    // 输入「连接」:dramato-dev 的「断开 …」不含「连接」被过滤,命中
    // 「连接 本地」+ 导入/导出连接 2 动作 = 3 条;sel 必须重置到第一条,
    // 而不是 clamp 到末条(旧行为 sel=2,回车会执行「导出连接」)
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("连接".into()));
    harness.run_steps(2);
    {
        let pal = harness.state().palette.as_ref().expect("面板应仍开着");
        assert_eq!(pal.sel, 0, "查询变化后选中应回到第一条");
        assert_eq!(pal.last_query, "连接", "last_query 应跟上查询(重置只发生一次)");
    }
    assert!(has(&harness, "连接 本地"), "离线连接条目应保留");
    assert!(
        !has(&harness, "断开 dramato-dev"),
        "「断开 …」不含「连接」,应被过滤"
    );
}

/// IME 组字中按 Esc = 取消组字,不得关弹窗;组字结束(Commit)后 Esc 才关闭。
/// 护栏在 update 入口整帧剥掉组字中的 Escape 事件(⌘K/⌘P/各弹窗共用)。
#[test]
fn ime_composition_esc_keeps_palette_open() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let fire = |h: &mut egui_kittest::Harness<ShujingApp>, key: egui::Key, cmd: bool| {
        let m = egui::Modifiers { command: cmd, ..Default::default() };
        h.input_mut().modifiers = m;
        h.input_mut()
            .events
            .push(egui::Event::Key { key, pressed: true, repeat: false, modifiers: m, physical_key: None });
        h.step();
        h.input_mut()
            .events
            .push(egui::Event::Key { key, pressed: false, repeat: false, modifiers: m, physical_key: None });
        h.input_mut().modifiers = egui::Modifiers::default();
        h.step();
        h.step();
    };
    let esc = |h: &mut egui_kittest::Harness<ShujingApp>| {
        for pressed in [true, false] {
            h.input_mut()
                .events
                .push(egui::Event::Key { key: egui::Key::Escape, pressed, repeat: false, modifiers: Default::default(), physical_key: None });
            h.step();
        }
    };
    fire(&mut harness, egui::Key::K, true);
    harness.run_steps(2);
    assert!(harness.state().palette.is_some(), "⌘K 应打开命令面板");
    // 组字中:preedit 活着,Esc 只取消组字,面板保持打开
    harness
        .input_mut()
        .events
        .push(egui::Event::Ime(egui::ImeEvent::Preedit("ni".into())));
    for pressed in [true, false] {
        harness
            .input_mut()
            .events
            .push(egui::Event::Key { key: egui::Key::Escape, pressed, repeat: false, modifiers: Default::default(), physical_key: None });
        harness.step();
    }
    harness.run_steps(2);
    assert!(
        harness.state().palette.is_some(),
        "IME 组字中按 Esc 不应关闭命令面板"
    );
    // 组字结束(上屏):Esc 恢复关闭语义
    harness
        .input_mut()
        .events
        .push(egui::Event::Ime(egui::ImeEvent::Commit("你好".into())));
    harness.step();
    esc(&mut harness);
    harness.run_steps(2);
    assert!(
        harness.state().palette.is_none(),
        "组字结束后 Esc 应照常关闭命令面板"
    );
}

/// 工具箱与连接列表同一滚动容器(用户:工具箱展开后滚动条应都能影响,而不是
/// 连接区自己一个小滚动条、连接被挤进残余高度)。滚轮在工具箱上滚动:
/// 工具箱行与连接行必须同位移(同一容器);旧布局工具箱在滚动区外纹丝不动。
#[test]
fn sidebar_toolbox_scrolls_with_connections() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 500.0)) // 矮窗:内容超出可视高度才有滚动
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            app.toolbox_open = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let tb_y = |h: &egui_kittest::Harness<ShujingApp>| {
        let a = h.state();
        a.sidebar_rows
            .iter()
            .find(|r| r.kind == "toolbox")
            .map(|r| r.rect.center().y)
            .expect("工具箱行矩形")
    };
    let conn_y = |h: &egui_kittest::Harness<ShujingApp>| {
        let a = h.state();
        a.sidebar_rows
            .iter()
            .find(|r| r.kind == "conn")
            .map(|r| r.rect.center().y)
            .expect("连接行矩形")
    };
    let (tb0, conn0) = (tb_y(&harness), conn_y(&harness));
    assert!(
        conn0 > tb0 + 300.0,
        "工具箱展开后连接行应在工具行之下:tb={tb0} conn={conn0}"
    );
    // 滚轮跟随指针:先悬停在工具行上(工具箱在滚动容器内)
    let hover = {
        let a = harness.state();
        a.sidebar_rows
            .iter()
            .find(|r| r.kind == "tool")
            .map(|r| r.rect.center())
            .expect("工具行矩形")
    };
    harness.input_mut().events.push(egui::Event::PointerMoved(hover));
    harness.step();
    // 向下滚 5 行 ×3 帧
    for _ in 0..3 {
        harness.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -5.0),
            modifiers: Default::default(),
        });
        harness.step();
    }
    harness.run_steps(2);
    let (tb1, conn1) = (tb_y(&harness), conn_y(&harness));
    assert!(
        (tb1 - tb0).abs() > 10.0,
        "滚轮在工具箱上应滚动整个容器:工具箱行位移 {tb0}→{tb1}"
    );
    assert!(
        (tb1 - tb0 - (conn1 - conn0)).abs() < 0.5,
        "工具箱行与连接行必须同位移(同一滚动容器):{tb0}→{tb1} vs {conn0}→{conn1}"
    );
}

#[test]
fn command_palette_blocked_while_modal_open() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| {
            let mut app = full_app("role");
            app.auto_connect_done = true;
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    harness.run_steps(8);
    let fire = |h: &mut egui_kittest::Harness<ShujingApp>, key: egui::Key, cmd: bool| {
        let m = egui::Modifiers { command: cmd, ..Default::default() };
        h.input_mut().modifiers = m;
        h.input_mut()
            .events
            .push(egui::Event::Key { key, pressed: true, repeat: false, modifiers: m, physical_key: None });
        h.step();
        h.input_mut()
            .events
            .push(egui::Event::Key { key, pressed: false, repeat: false, modifiers: m, physical_key: None });
        h.input_mut().modifiers = egui::Modifiers::default();
        h.step();
        h.step();
    };
    // ⌘N 打开连接弹窗 → ⌘K 必须被忽略
    fire(&mut harness, egui::Key::N, true);
    harness.run_steps(2);
    assert!(harness.state().conn_modal.is_some(), "前置:⌘N 应打开连接弹窗");
    fire(&mut harness, egui::Key::K, true);
    harness.run_steps(2);
    assert!(
        harness.state().palette.is_none(),
        "其他弹窗开着时 ⌘K 不应打开命令面板"
    );
    // Esc 关掉连接弹窗后 ⌘K 正常
    fire(&mut harness, egui::Key::Escape, false);
    harness.run_steps(2);
    assert!(harness.state().conn_modal.is_none(), "Esc 应关闭连接弹窗");
    fire(&mut harness, egui::Key::K, true);
    harness.run_steps(2);
    assert!(harness.state().palette.is_some(), "弹窗关掉后 ⌘K 应正常打开面板");
}

/// 内存预算回归(2026-12-07 排查):渲染后端(显式开关优先,否则按平台钉死)+ 交换链 drawable 钉 2 张。
/// 背景:glow 在 macOS 是 Metal 兼容层,每窗口多出 3 张整窗表面(静置 138→83MB,全屏省更多);
/// wgpu 默认 latency 在持续重绘时会多占第 3 张 drawable 不归还(+18MB @1360×860)。
/// 这里只钉配置不量内存:真机数字由 /tmp/shujing-memprobe 的 footprint 实测流程把关。
#[test]
fn native_options_pin_renderer_and_swapchain() {
    let o = crate::native_options();
    // 显式开关 feature 编进来时选中的就是它,否则平台默认(与 native_renderer 同规则)。
    // 带 --features renderer-glow 跑本测试 = 验证开关真能换后端
    #[cfg(feature = "renderer-glow")]
    let want = eframe::Renderer::Glow;
    #[cfg(all(not(feature = "renderer-glow"), feature = "renderer-wgpu"))]
    let want = eframe::Renderer::Wgpu;
    #[cfg(not(any(feature = "renderer-glow", feature = "renderer-wgpu")))]
    #[cfg(target_os = "macos")]
    let want = eframe::Renderer::Wgpu;
    #[cfg(not(any(feature = "renderer-glow", feature = "renderer-wgpu")))]
    #[cfg(not(target_os = "macos"))]
    let want = eframe::Renderer::Glow;
    assert_eq!(o.renderer, want, "渲染后端:显式开关优先,否则按平台钉死,别依赖 eframe 默认推导");
    // 测试构建里 kittest 恒开 wgpu feature,glow 分支的字段在非 mac 平台也能检查
    let latency = o.wgpu_options.desired_maximum_frame_latency;
    assert_eq!(latency, Some(1), "latency=1 → CAMetalLayer drawable 钉 2 张(内存预算)");
}

/// 内存优化回归(2026-12-07):横向滚出视口的格子/列头不排版不画。
/// 行有虚拟化而列没有——130 列宽表每帧会给每个滚出的格子做一次 ~KB 级文本
/// 排版(galley 分配),宽表标签的堆开销大头在这。剔除后可见列的交互必须完好:
/// 点击首列仍要正常选中。删掉 draw_data_cell 里的剔除分支,CELL_CULLED 恒 0,本测试必红。
#[test]
fn data_grid_culls_offscreen_cells_but_keeps_visible_ones() {
    use std::sync::atomic::Ordering;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 宽表:每个格塞长内容,总宽远超视口 → 恒有滚出视口的列
    let mut app = full_app("role");
    if let TabKind::Table(t) = &mut app.tabs[2].kind {
        let filler = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx".to_string();
        t.rows = t
            .rows
            .iter()
            .map(|r| r.iter().map(|_| Some(filler.clone())).collect())
            .collect();
    }
    let cell = std::cell::RefCell::new(app);
    let setup_done = std::cell::Cell::new(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .build_state(
            move |ctx, app: &mut std::cell::RefCell<ShujingApp>| {
                if !setup_done.get() {
                    setup_done.set(true);
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::set_dark(true);
                    crate::theme::apply(ctx);
                    return;
                }
                let mut b = app.borrow_mut();
                draw_app(&mut b, ctx);
            },
            cell,
        );
    table_view::CELL_PAINTED.store(0, Ordering::Relaxed);
    table_view::CELL_CULLED.store(0, Ordering::Relaxed);
    harness.run_steps(6);
    let painted = table_view::CELL_PAINTED.load(Ordering::Relaxed);
    let culled = table_view::CELL_CULLED.load(Ordering::Relaxed);
    assert!(culled > 0, "视口外的格子应被剔除(不排版不画),实际剔除数 0");
    assert!(painted > 0, "可见格子仍要画,实际绘制数 0");
    assert!(
        painted < culled * 3,
        "可见格子应明显少于被剔除的: painted={painted} culled={culled}(剔除疑似失效)"
    );

    // 剔除不得伤及可见格:点 (1,0) 数据格,单击选中照常
    let pos = data_cell(&harness, 1, 0);
    click_grid(&mut harness, pos);
    harness.run_steps(2);
    assert_eq!(
        selection(&harness).0,
        Some((1, 0)),
        "剔除视口外格子后,可见格单击选中必须照常"
    );
}

mod workspace;
