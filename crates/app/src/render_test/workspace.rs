use super::*;

/// 手动基准。仅测 egui 构帧，排除字体初始化、数据库与 GPU 提交。
/// cargo test -p shujing-app bench_sidebar_large_catalog -- --ignored --nocapture
#[test]
#[ignore]
fn bench_sidebar_large_catalog() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = large_catalog_app(10_000);
    let ctx = egui::Context::default();
    ShujingApp::apply_fonts(&ctx);
    crate::theme::apply(&ctx);
    for filter in ["", "orders", "9999"] {
        app.table_filter = filter.into();
        let mut samples = Vec::new();
        for i in 0..15 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 720.0),
                )),
                ..Default::default()
            };
            let start = std::time::Instant::now();
            let _ = ctx.run(input, |ctx| app.draw_sidebar_panel(ctx));
            if i >= 4 {
                samples.push(start.elapsed());
            }
        }
        samples.sort();
        let rows = app
            .sidebar_rows
            .iter()
            .filter(|r| r.kind == "table")
            .count();
        eprintln!(
            "filter={filter:?} rows={rows} median={:?}",
            samples[samples.len() / 2]
        );
    }
}

fn large_catalog_app(count: usize) -> ShujingApp {
    let mut app = test_app(vec![], 0);
    let tree = app.trees.get_mut("c1").unwrap();
    let tables = (0..count)
        .map(|i| shujing_core::TableMeta {
            name: format!("orders_{i:05}"),
            kind: "table".into(),
            owner: None,
        })
        .collect::<Vec<_>>();
    tree.tables_by_db.insert("dramato".into(), tables.into());
    app
}

#[test]
fn catalog_search_reuses_indices_and_refreshes_on_rename() {
    let mut app = test_app(vec![], 0);
    let old = app.trees["c1"].tables_by_db["dramato"].clone();
    let hits = old.search("role");
    assert!(Arc::ptr_eq(&hits, &old.clone().search("role")));
    assert_eq!(old.tables().len(), 12);
    assert_eq!(old.views().len(), 1);
    assert_eq!(old.programs().len(), 2);
    app.open_quick_open();
    let mut tables = old.all().to_vec();
    tables[hits[0]].name = "订单_ÄBC".into();
    app.event_tx
        .send(BgEvent::TablesLoaded {
            conn_id: "c1".into(),
            database: Some("dramato".into()),
            tables: tables.into(),
        })
        .unwrap();
    app.drain_events(&egui::Context::default());
    let new = &app.trees["c1"].tables_by_db["dramato"];
    assert_eq!(new.search("订单_äbc").as_ref(), &[hits[0]]);
    assert_eq!(new.search("role").len(), hits.len() - 1);
    let mut q = app.quick_open.take().unwrap();
    crate::modals::quick_open_rebuild_if_stale(&mut q, &app.trees, &app.conns);
    assert!(q.all.iter().any(|t| t.1 == "订单_ÄBC"));
    assert!(!q.all.iter().any(|t| t.1 == old.all()[hits[0]].name));
}

pub(super) fn shell_harness(mut app: ShujingApp) -> Harness<'static, ShujingApp> {
    app.auto_connect_done = true;
    app.update_check_done = true;
    let mut h = Harness::builder()
        .with_size(egui::vec2(1024.0, 640.0))
        .with_pixels_per_point(2.0)
        .build_eframe(|cc| {
            ShujingApp::apply_fonts(&cc.egui_ctx);
            crate::theme::set_dark(true);
            app
        });
    h.run_steps(5);
    h
}

#[test]
fn sidebar_scrolls_to_last_match_and_clear_returns_to_top() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = large_catalog_app(10_000);
    app.table_filter = "OrDeRs".into();
    let mut h = shell_harness(app);
    let row_count = |app: &ShujingApp| {
        app.sidebar_rows
            .iter()
            .filter(|r| r.kind == "table")
            .count()
    };
    assert!((1..30).contains(&row_count(h.state())));
    assert!(h.query_by_label("orders_00000").is_some());
    assert!(h.query_by_label("orders_09999").is_none());
    h.input_mut()
        .events
        .push(egui::Event::PointerMoved(egui::pos2(130.0, 300.0)));
    h.step();
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -500_000.0),
        modifiers: Default::default(),
    });
    h.run_steps(4);
    assert!(h.query_by_label("orders_09999").is_some());
    assert!(h.query_by_label("orders_00000").is_none());
    assert!((1..30).contains(&row_count(h.state())));
    h.get_by_label("清空搜索").simulate_click();
    h.run_steps(3);
    assert!(h.state().table_filter.is_empty());
    assert!(h.query_by_label("orders_00000").is_some());
    assert!(h.query_by_label("orders_09999").is_none());
}

#[test]
fn sidebar_search_uses_program_actions_for_functions() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = test_app(vec![], 0);
    app.table_filter = "fn_HEAT".into();
    let mut h = shell_harness(app);
    let pos = node_rect(&h.get_by_label("fn_heat_score")).center();
    right_click_at(&mut h, pos);
    h.run_steps(3);
    assert!(h.query_by_label("查看 DDL").is_some());
    assert!(h.query_by_label("删除表…").is_none());
}

#[test]
fn welcome_actions_work_with_and_without_connections() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = shell_harness(test_app(vec![], 0));
    h.get_by_label("快速打开表").simulate_click();
    h.run_steps(3);
    assert_eq!(h.state().quick_open.as_ref().unwrap().all.len(), 23);
    h.press_key(egui::Key::Escape);
    h.run_steps(3);
    h.get_by_label("命令面板").simulate_click();
    h.run_steps(3);
    assert!(h.state().palette.is_some());
    h.press_key(egui::Key::Escape);
    h.run_steps(3);
    h.get_by_label("新建查询标签").simulate_click();
    h.run_steps(3);
    assert!(matches!(h.state().tabs[0].kind, TabKind::Query(_)));
    let mut app = test_app(vec![], 0);
    app.conns = Default::default();
    app.trees.clear();
    let mut h = shell_harness(app);
    assert!(h.query_by_label("快速打开表").is_none());
    h.get_by_label("添加连接").simulate_click();
    h.run_steps(3);
    assert!(h.state().conn_modal.is_some());
}

#[test]
fn render_welcome_light() {
    let mut app = test_app(vec![], 0);
    app.conns = Default::default();
    app.trees.clear();
    render("welcome_light", 1024.0, 640.0, false, move |ctx| {
        draw_shell(&mut app, ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(crate::theme::c().bg))
            .show(ctx, |ui| app.draw_welcome(ui));
    });
}

#[derive(Default)]
struct QueryProbe {
    requests: Vec<crate::app::ColumnKey>,
    columns: HashMap<crate::app::ColumnKey, Vec<String>>,
}

fn query_harness() -> Harness<'static, (QueryTab, QueryProbe)> {
    let mut q = test_query_tab();
    q.database = Some("dramato".into());
    let app = large_catalog_app(1000);
    let mut initialized = false;
    let mut h = Harness::builder()
        .with_size(egui::vec2(684.0, 560.0))
        .with_pixels_per_point(2.0)
        .build_state(
            move |ctx, (q, probe): &mut (QueryTab, QueryProbe)| {
                if !initialized {
                    initialized = true;
                    ShujingApp::apply_fonts(ctx);
                    crate::theme::apply(ctx);
                    return;
                }
                let tree = &app.trees["c1"];
                let actions = query::draw_query_view(
                    &app.conns,
                    ctx,
                    "ac-test",
                    q,
                    &[],
                    &tree.databases,
                    true,
                    tree.tables_by_db.get("dramato"),
                    &probe.columns,
                    Some("dramato"),
                    false,
                );
                for action in actions {
                    if let table_view::TabAction::AcLoadColumns { key } = action {
                        probe.requests.push(key);
                    }
                }
            },
            (q, QueryProbe::default()),
        );
    h.run_steps(4);
    h
}

#[test]
fn query_narrow_toolbar_keeps_history_clear_of_limit() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for english in [false, true] {
        let _lang = ui_kit::i18n::english_scope(english);
        let mut h = query_harness();
        for w in [684.0, 900.0, 1024.0, 1200.0] {
            h.set_size(egui::vec2(w, 560.0));
            for running in [false, true] {
                h.state_mut().0.running = running;
                h.run_steps(3);
                let limit = node_rect(&h.get_by_label(ui_kit::t!("1000 rows", "1000 行")));
                let history = h
                    .query_by_label(ui_kit::t!("Execution history", "执行历史"))
                    .unwrap_or_else(|| h.get_by_label(ui_kit::t!("History", "历史")));
                let right = node_rect(&history);
                assert!(
                    limit.right() < right.left(),
                    "{english} {w} {running}: {limit:?} {right:?}"
                );
            }
        }
    }
}

#[test]
fn query_completion_keyboard_scrolls_wraps_and_dismisses() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = query_harness();
    click_at(&mut h, egui::pos2(110.0, 112.0));
    h.input_mut().events.push(egui::Event::Text("ord".into()));
    h.run_steps(4);
    assert_eq!(h.state().0.sql, "ord");
    assert!(h.query_by_label("orders_00000").is_some());
    assert!(h.query_by_label("orders_00999").is_none());
    for _ in 0..13 {
        h.press_key(egui::Key::ArrowDown);
        h.step();
    }
    h.press_key(egui::Key::ArrowUp);
    h.run_steps(3);
    assert_eq!(h.state().0.ac.as_ref().unwrap().selected, 12);
    assert!(h.query_by_label("orders_00012").is_some());
    h.press_key(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.state().0.ac.is_none());
    h.press_key_modifiers(egui::Modifiers::CTRL, egui::Key::Space);
    h.run_steps(3);
    h.press_key(egui::Key::ArrowUp);
    h.run_steps(3);
    assert_eq!(h.state().0.ac.as_ref().unwrap().selected, 1000);
    assert!(h.query_by_label("ORDER BY").is_some());
    h.press_key(egui::Key::Tab);
    h.run_steps(3);
    assert_eq!(h.state().0.sql, "ORDER BY");
    assert!(h.state().0.ac.is_none());
}

#[test]
fn query_missing_columns_do_not_retry_on_repaint() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = query_harness();
    click_at(&mut h, egui::pos2(110.0, 112.0));
    h.input_mut()
        .events
        .push(egui::Event::Text("orders.".into()));
    h.run_steps(8);
    let probe = &mut h.state_mut().1;
    assert_eq!(probe.requests.len(), 1);
    let mut key = probe.requests[0].clone();
    assert_eq!(key.database.as_deref(), Some("dramato"));
    assert_eq!(key.table, "orders");
    probe.columns.insert(key.clone(), vec!["order_id".into()]);
    key.database = Some("archive".into());
    probe.columns.insert(key, vec!["unrelated".into()]);
    h.run_steps(4);
    assert!(h.query_by_label("order_id").is_some());
    assert!(h.query_by_label("unrelated").is_none());
}

#[test]
fn theme_reuses_unchanged_style_and_updates_each_context() {
    use crate::theme;
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ctx = egui::Context::default();
    let other = egui::Context::default();
    let density = theme::density_idx();
    let preset = theme::preset_idx();
    let accent = theme::accent_idx();
    theme::apply_if_needed(&ctx);
    let initial = ctx.style();
    theme::apply_if_needed(&ctx);
    assert!(Arc::ptr_eq(&initial, &ctx.style()));
    theme::set_dark(!theme::is_dark());
    theme::set_density(1 - density);
    theme::set_accent((accent + 1) % theme::ACCENTS.len());
    for context in [&ctx, &other] {
        theme::apply_if_needed(context);
        assert_eq!(context.style().visuals.panel_fill, theme::c().bg);
        assert_eq!(context.style().visuals.hyperlink_color, theme::c().accent);
        assert_eq!(context.style().spacing.item_spacing, theme::m().item_gap);
    }
    ctx.set_style(egui::Style::default());
    theme::apply_if_needed(&ctx);
    assert_eq!(ctx.style().visuals.panel_fill, theme::c().bg);
    theme::set_preset(preset);
    theme::set_density(density);
    theme::set_accent(accent);
}

/// 新搜索词进入侧栏后的首帧，包括查找和可见行排版。重复相同序列，不复用上次词。
#[test]
#[ignore]
fn bench_catalog_typing() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut app = large_catalog_app(100_000);
    let ctx = egui::Context::default();
    ShujingApp::apply_fonts(&ctx);
    crate::theme::apply(&ctx);
    let mut samples = vec![];
    for cycle in 0..6 {
        for word in [
            "o",
            "or",
            "ord",
            "orders",
            "orders_",
            "orders_9",
            "orders_97",
            "orders_978",
            "978",
            "9999",
        ] {
            app.table_filter = word.into();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 720.0),
                )),
                ..Default::default()
            };
            let start = std::time::Instant::now();
            let _ = ctx.run(input, |ctx| app.draw_sidebar_panel(ctx));
            if cycle > 0 {
                samples.push(start.elapsed());
            }
        }
    }
    samples.sort();
    eprintln!(
        "sidebar changed filter median={:?} p95={:?}",
        samples[24], samples[47]
    );
}

#[test]
fn table_footer_keeps_page_controls_clear_and_stable() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for english in [false, true] {
        let _language = ui_kit::i18n::english_scope(english);
        let mut tab = role_tab();
        tab.table = "backend_订单明细_".repeat(12);
        tab.database = Some("archive".repeat(14));
        tab.load_sql = "SELECT * FROM long_table ".repeat(60);
        tab.active_filter = Some("customer_id = 123456789 AND status IS NOT NULL".repeat(3));
        tab.changes
            .edit_query(1, "role_name", None, Some("编辑".into()));
        let mut setup = false;
        let mut h = Harness::builder()
            .with_size(egui::vec2(684.0, 500.0))
            .build_state(
                move |ctx, state: &mut (TableTab, Vec<table_view::TabAction>)| {
                    if !setup {
                        ShujingApp::apply_fonts(ctx);
                        crate::theme::apply(ctx);
                        setup = true;
                        return;
                    }
                    state.1.extend(table_view::draw_table_view(
                        ctx,
                        "footer-test",
                        &mut state.0,
                        &[],
                    ));
                },
                (tab, vec![]),
            );
        let clear = ui_kit::t!("Clear Filter", "清除筛选");
        let size = ui_kit::t!("100 rows / page", "100 行/页");
        let next = ui_kit::t!("Next page", "下一页");
        let selection = ui_kit::t!("Selected 3 rows", "已选 3 行");
        for width in [684.0, 760.0, 1024.0, 1440.0] {
            h.set_size(egui::vec2(width, 500.0));
            let mut anchors = None;
            for total in [None, Some(9_876_543_210), Some(312)] {
                h.state_mut().0.total = total;
                h.run_steps(3);
                let buttons =
                    [clear, selection, size, next].map(|name| node_rect(&h.get_by_label(name)));
                assert!(
                    buttons.windows(2).all(|w| w[0].right() < w[1].left()),
                    "{width}: {buttons:?}"
                );
                assert!(buttons[0].left() > 0.0 && buttons[3].right() <= width);
                assert_eq!(buttons, *anchors.get_or_insert(buttons));
            }
        }
        h.set_size(egui::vec2(684.0, 500.0));
        h.run_steps(3);
        h.get_by_label(clear).simulate_click();
        h.run_steps(3);
        assert!(matches!(
            h.state_mut().1.pop(),
            Some(table_view::TabAction::ApplyTableFilter { filter: None, .. })
        ));
        h.get_by_label(next).simulate_click();
        h.run_steps(3);
        assert!(matches!(
            h.state_mut().1.pop(),
            Some(table_view::TabAction::SetPage { page: 2, .. })
        ));
        for key in [egui::Key::Escape, egui::Key::Enter] {
            h.get_by_label("1 / 4").simulate_click();
            h.run_steps(3);
            h.input_mut().events.push(egui::Event::Text("9".into()));
            h.step();
            h.press_key(key);
            h.run_steps(3);
            if key == egui::Key::Escape {
                assert!(h.state().1.is_empty(), "Esc should cancel page changes");
            } else {
                assert!(matches!(
                    h.state_mut().1.pop(),
                    Some(table_view::TabAction::SetPage { page: 4, .. })
                ));
            }
        }
        h.get_by_label(size).simulate_click();
        h.run_steps(3);
        h.get_by_label(ui_kit::t!("200 rows", "200 行"))
            .simulate_click();
        h.run_steps(3);
        assert!(matches!(
            h.state_mut().1.pop(),
            Some(table_view::TabAction::SetPageSize { size: 200, .. })
        ));
    }
}

/// 离线恢复路径，测到标签状态就绪为止，不连接任何数据库。
#[test]
#[ignore]
fn bench_session_startup() {
    let dir = std::env::temp_dir().join(format!("sj-restore-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let tabs = (0..600)
        .map(|i| {
            serde_json::json!({
                "kind":"table", "conn":"c1", "database":"main", "table":format!("orders_{i:04}")
            })
        })
        .collect::<Vec<_>>();
    let data =
        serde_json::json!({"tabs":tabs,"active": 359,"online":["c1"],"expanded":{"c1":"main"}});
    std::fs::write(
        dir.join("session.json"),
        serde_json::to_vec_pretty(&data).unwrap(),
    )
    .unwrap();
    let mut samples = vec![];
    for i in 0..12 {
        let mut app = test_app(vec![], 0);
        app.trees.clear();
        app.config_dir = dir.clone();
        app.service = Arc::new(shujing_core::Service::new(&dir));
        let start = std::time::Instant::now();
        assert!(app.restore_session());
        if i > 0 {
            samples.push(start.elapsed());
        }
        assert_eq!(app.tabs.len(), 600);
        assert_eq!(app.active_tab, 359);
        if i == 11 {
            let loads = app
                .tabs
                .iter()
                .filter(|t| matches!(&t.kind,TabKind::Table(t) if t.load_seq>0))
                .count();
            eprintln!("restore early table loads={loads}");
        }
    }
    samples.sort();
    eprintln!("restore 600 median={:?}", samples[5]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// 检查连续输入后，已离屏的历史排版对象有多少仍被强引用。
#[test]
#[ignore]
fn bench_sql_edit_lifetime() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ctx = egui::Context::default();
    ShujingApp::apply_fonts(&ctx);
    crate::theme::apply(&ctx);
    let mut sql = "SELECT id, name FROM users WHERE id = 123;\n".repeat(1000);
    let mut weak = Vec::new();
    let mut times = Vec::new();
    for i in 0..24 {
        sql.push('x');
        let start = std::time::Instant::now();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let text = crate::sql_highlight::highlight_cached(ctx, &sql, 800.0);
            std::hint::black_box(text.rows.len());
            weak.push(Arc::downgrade(&text));
        });
        if i > 0 {
            times.push(start.elapsed());
        }
    }
    times.sort();
    for _ in 0..3 {
        let _ = ctx.run(egui::RawInput::default(), |_| {});
    }
    eprintln!(
        "edit median={:?} retained={}",
        times[times.len() / 2],
        weak.iter().filter(|item| item.strong_count() > 0).count()
    );
}

#[test]
fn restored_tabs_load_once_when_selected_and_online() {
    let dir = std::env::temp_dir().join(format!("sj-restore-db-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = test_app(vec![], 0);
    app.config_dir = dir.clone();
    app.service = Arc::new(shujing_core::Service::new(&dir));
    app.trees.clear();
    let mut info = app.conns[1].clone();
    std::fs::File::create_new(dir.join("test.db")).unwrap();
    info.file_path = Some(dir.join("test.db").to_string_lossy().into_owned());
    app.conns = std::rc::Rc::new(vec![info.clone()]);
    let ctx = egui::Context::default();
    std::fs::write(
        dir.join("session.json"),
        r#"{"active":1,"online":["c2"],"expanded":{"c2":"main"},"tabs":[
        {"kind":"table","table":"orders","conn":"c2","database":"main"},
        {"kind":"table","table":"items","conn":"c2","database":"main"},
        {"kind":"query","sql":"DELETE FROM orders","conn":"c2"},
        {"kind":"structure","table":"missing","conn":"removed"}
    ]}"#,
    )
    .unwrap();
    assert!(app.restore_session());
    assert!(matches!(&app.tabs[3].kind,TabKind::Structure(s) if !s.loading && s.error.is_some()));
    app.resume_active_tab();
    assert_eq!(app.tabs[1].table_data().unwrap().load_seq, 0);
    app.event_tx
        .send(BgEvent::ConnectDone {
            conn_id: "c2".into(),
            result: Err("offline".into()),
        })
        .unwrap();
    app.drain_events(&ctx);
    assert_eq!(
        app.tabs[1].table_data().unwrap().error.as_deref(),
        Some("offline")
    );
    let rt = crate::net::runtime();
    rt.block_on(async {
        app.service.connect(info).await.unwrap();
        for sql in [
            "CREATE TABLE orders (id INTEGER PRIMARY KEY)",
            "CREATE TABLE items (id INTEGER PRIMARY KEY)",
            "INSERT INTO orders VALUES (111)",
            "INSERT INTO items VALUES (222)",
        ] {
            app.service.run_sql("c2", sql.into(), None).await.unwrap();
        }
    });
    app.trees.insert("c2".into(), ConnTree::default());
    app.event_tx
        .send(BgEvent::ConnectDone {
            conn_id: "c2".into(),
            result: Ok("sqlite".into()),
        })
        .unwrap();
    app.drain_events(&ctx);
    let wait_table = |app: &mut ShujingApp, idx: usize, expected: &str| {
        app.active_tab = idx;
        let start = std::time::Instant::now();
        loop {
            app.resume_active_tab();
            app.drain_events(&ctx);
            let tab = app.tabs[idx].table_data().unwrap();
            if !tab.loading && !tab.pk_cols.is_empty() {
                assert_eq!(tab.load_seq, 1);
                assert_eq!(tab.error, None);
                assert_eq!(tab.rows[0][0].as_deref(), Some(expected));
                break;
            }
            assert!(
                start.elapsed().as_secs() < 5,
                "sqlite error: {:?} rows={} pk={:?}",
                tab.error,
                tab.rows.len(),
                tab.pk_cols
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    wait_table(&mut app, 1, "222");
    assert_eq!(app.tabs[0].table_data().unwrap().load_seq, 0);
    app.active_tab = 2;
    app.resume_active_tab();
    assert!(
        matches!(&app.tabs[2].kind, TabKind::Query(q) if !q.running && q.history.is_empty() && q.results.is_empty())
    );
    wait_table(&mut app, 0, "111");
    wait_table(&mut app, 1, "222");
    app.close_tab(3);
    assert!(app.restoring_tabs.is_empty());
    rt.block_on(app.service.disconnect("c2")).unwrap();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn closing_tabs_releases_rows_undo_and_disconnected_columns() {
    let mut q = test_query_tab();
    let mut rows = shujing_core::RowStore::new();
    let text = "x".repeat(1024);
    for _ in 0..10_000 {
        rows.push_row([Some(text.as_str())]);
    }
    let result = shujing_core::ExecResult {
        columns: vec!["payload".into()],
        rows: Arc::new(rows),
        ..Default::default()
    };
    let weak = Arc::downgrade(&result.rows);
    q.results = vec![result];
    q.conn_id = "c1".into();
    let mut app = test_app(
        vec![
            Tab {
                id: "big".into(),
                title: "big".into(),
                kind: TabKind::Query(q),
            },
            stub_tab("keep", "keep"),
        ],
        1,
    );
    let ctx = egui::Context::default();
    let id = query::editor_id("big");
    egui::TextEdit::store_state(&ctx, id, Default::default());
    app.release_closed_editors(&ctx);
    assert!(egui::TextEdit::load_state(&ctx, id).is_some());
    app.close_tab(0);
    app.release_closed_editors(&ctx);
    assert!(egui::TextEdit::load_state(&ctx, id).is_none());
    assert!(weak.upgrade().is_none());
    let key = crate::app::ColumnKey {
        conn_id: "c1".into(),
        database: None,
        table: "orders".into(),
    };
    app.ac_columns.insert(key.clone(), vec![]);
    let mut other = key.clone();
    other.conn_id = "c2".into();
    app.ac_columns.insert(other.clone(), vec!["id".into()]);
    let mut other_tab = stub_tab("active", "active");
    other_tab.table_data_mut().unwrap().conn_id = "c2".into();
    app.tabs.push(other_tab);
    app.tabs.push(stub_tab("close", "close"));
    app.active_tab = 1;
    app.close_tabs_for_connection("c1");
    app.event_tx
        .send(BgEvent::AcColumnsDone {
            key: key.clone(),
            cols: vec!["stale".into()],
        })
        .unwrap();
    app.drain_events(&ctx);
    assert!(app.ac_columns.contains_key(&other));
    assert!(!app.ac_columns.contains_key(&key));
    assert_eq!(app.tabs[app.active_tab].title, "active");
}

#[test]
fn session_preserves_pending_database_and_newest_layout() {
    let dir = std::env::temp_dir().join(format!("sj-session-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = test_app(vec![stub_tab("test", "orders")], 0);
    app.config_dir = dir.clone();
    app.pending_expanded.insert("c2".into(), "archive".into());
    app.save_session();
    let first = app.session_signature();
    app.trees.get_mut("c1").unwrap().expanded_db = Some("main".into());
    assert_ne!(first, app.session_signature());
    app.save_session();
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("session.json")).unwrap()).unwrap();
    assert_eq!(json["expanded"]["c2"], "archive");
    assert_eq!(json["expanded"]["c1"], "main");
    let mut restored = test_app(vec![], 0);
    restored.config_dir = dir.clone();
    restored.trees.clear();
    assert!(restored.restore_session());
    assert_eq!(restored.session_signature(), restored.last_session_sig);
    assert!(!restored.session_dirty);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

/// 表页粘贴与查询页待保存变更的滚动开销，不含连接、数据库和 GPU 提交。
#[test]
#[ignore]
fn bench_grid_pending() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let columns = ["id", "name", "region", "state", "code", "note"].map(String::from);
    let pk = ["id".to_owned()];
    let vis = [0, 1, 2, 3, 4, 5];
    let base: Vec<_> = (0..2000)
        .map(|i| vec![Some(i.to_string()); columns.len()])
        .collect();
    let block = vec![vec!["changed"; 5]; base.len()];
    let mut samples = Vec::new();
    let mut changes = Default::default();
    for _ in 0..6 {
        let mut rows = base.clone();
        changes = Default::default();
        let start = std::time::Instant::now();
        let last = table_view::paste_block(
            &mut rows,
            &columns,
            &pk,
            &mut Default::default(),
            &mut changes,
            &vis,
            (0, 1),
            &block,
        );
        samples.push(start.elapsed());
        assert_eq!(last, Some((1999, 5)));
        assert_eq!(changes.len(), 10_000);
    }
    samples.remove(0);
    samples.sort();
    eprintln!("paste 10000 median={:?}", samples[2]);
    let ctx = egui::Context::default();
    ShujingApp::apply_fonts(&ctx);
    crate::theme::apply(&ctx);
    let rows = shujing_core::RowStore::from_vecs(base);
    let mut editing = None;
    let mut draft = String::new();
    let mut frozen = 0;
    samples.clear();
    for i in 0..24 {
        let input = egui::RawInput {
            time: Some(i as f64 / 60.0),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 720.0),
            )),
            events: vec![
                egui::Event::PointerMoved(egui::pos2(300.0, 300.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -60.0),
                    modifiers: Default::default(),
                },
            ],
            ..Default::default()
        };
        let start = std::time::Instant::now();
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                crate::grid::result_rows_editable(
                    ui,
                    "bench-grid",
                    &columns,
                    &[],
                    &rows,
                    &changes,
                    &mut editing,
                    &mut draft,
                    &mut frozen,
                    None,
                    None,
                );
            });
        });
        if i >= 5 {
            samples.push(start.elapsed());
        }
    }
    samples.sort();
    eprintln!("scroll 10000 median={:?}", samples[9]);
}

/// 大选区转 TSV，计时范围止于生成剪贴板字符串。
#[test]
#[ignore]
fn bench_grid_copy() {
    let columns = ["id", "name", "region", "state", "note"].map(String::from);
    let mut rows = shujing_core::RowStore::with_capacity(100_000, 5);
    for i in 0..100_000 {
        rows.push_display(i);
        rows.push_cell(Some("customer"));
        rows.push_cell(Some("华东"));
        rows.push_cell(None);
        rows.push_cell(Some("a\tb\nc"));
        rows.end_row();
    }
    let mut samples = Vec::new();
    for _ in 0..8 {
        let start = std::time::Instant::now();
        let output = crate::grid::selection_tsv_vis(
            &columns,
            &rows,
            &[0, 1, 2, 3, 4],
            ((0, 0), (99_999, 4)),
            true,
        );
        samples.push(start.elapsed());
        assert!(
            output.starts_with("id\tname\tregion\tstate\tnote\n0\tcustomer\t华东\tNULL\ta b c\n")
        );
        assert!(output.ends_with("\n99999\tcustomer\t华东\tNULL\ta b c"));
        assert_eq!(output.lines().count(), 100_001);
    }
    samples.remove(0);
    samples.sort();
    eprintln!("copy 500000 median={:?}", samples[3]);
}

#[test]
fn result_bar_copies_pending_values_and_reverting_clears_changes() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = result_grid_harness(1100.0, 720.0, true);
    click_cell(&mut h, 0, 1);
    h.input_mut()
        .events
        .push(egui::Event::Paste("运营\t运营专员\n审核\t".into()));
    h.run_steps(4);
    assert_eq!(q_snap(&h).changes.len(), 4);
    assert_eq!(
        key_once(&mut h, egui::Key::C, cmd()),
        "运营\t运营专员\n审核\tNULL"
    );
    h.get_by_label("复制所选内容和列名").simulate_click();
    assert_eq!(
        drain_copies(&mut h, 5),
        ["role\trole_name\n运营\t运营专员\n审核\tNULL"]
    );
    click_cell(&mut h, 1, 2);
    assert_eq!(key_once(&mut h, egui::Key::C, cmd()), "NULL");
    h.input_mut().events.push(egui::Event::Copy);
    assert_eq!(drain_copies(&mut h, 2), ["NULL"]);
    click_cell(&mut h, 0, 1);
    h.input_mut()
        .events
        .push(egui::Event::Paste("role_0\t\nrole_1\t角色 1".into()));
    h.run_steps(4);
    assert!(q_snap(&h).changes.is_empty());
    assert!(h.query_by_label("保存修改 ⌘S").is_none());
}

#[test]
fn result_bar_switches_without_transferring_changes_or_selection() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = result_grid_harness(1100.0, 720.0, true);
    {
        let mut cell = h.state().borrow_mut();
        let q = cell.as_mut().unwrap();
        q.results.resize(3, q.results[0].clone());
    }
    h.run_steps(3);
    click_cell(&mut h, 0, 1);
    h.input_mut()
        .events
        .push(egui::Event::Paste("admin".into()));
    h.run_steps(4);
    drag_cells(&mut h, (0, 1), (2, 2));
    assert!(h.query_by_label("3 × 2 · 6 格").is_some());
    std::fs::create_dir_all("/tmp/shujing_ui").unwrap();
    h.render()
        .unwrap()
        .save("/tmp/shujing_ui/query_selection.png")
        .unwrap();
    for (name, target) in [("结果 2", 1), ("结果 3", 2), ("结果 1 •", 0)] {
        h.get_by_label(name).simulate_click();
        h.run_steps(4);
        let cell = h.state().borrow();
        let q = cell.as_ref().unwrap();
        assert_eq!(q.active_set, target);
        assert_eq!(q.q_changes_set, 0);
        assert_eq!(q.q_changes.get(0, "role"), Some(Some("admin")));
        assert_eq!(h.query_by_label("保存修改 ⌘S").is_some(), target == 0);
        assert_eq!(
            h.query_by_label("复制所选内容和列名").is_some(),
            target == 0
        );
    }
    h.get_by_label("复制所选内容和列名").simulate_click();
    assert_eq!(
        drain_copies(&mut h, 4),
        ["role\trole_name\nadmin\tNULL\nrole_1\t角色 1\nrole_2\t角色 2"]
    );
}

#[test]
fn result_bar_stays_stable_on_narrow_layout_and_switches_many_sets() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for english in [false, true] {
        let _language = ui_kit::i18n::english_scope(english);
        let mut h = result_grid_harness(684.0, 640.0, false);
        {
            let mut cell = h.state().borrow_mut();
            let q = cell.as_mut().unwrap();
            q.results[0].truncated = true;
            q.results.resize(25, q.results[0].clone());
            q.result_lineage = Some(vec![shujing_core::lineage::ColLineage {
                output: "role".into(),
                source: "roles.role".into(),
            }]);
        }
        h.run_steps(4);
        let top = crate::grid::debug_geom(&h.ctx, RG_ID).unwrap().2;
        drag_cells(&mut h, (0, 1), (2, 2));
        assert_eq!(crate::grid::debug_geom(&h.ctx, RG_ID).unwrap().2, top);
        let label = ui_kit::t!("Result 1 / 25", "结果 1 / 25");
        let select = node_rect(&h.get_by_label(label));
        let time = node_rect(&h.get_by_label("42 ms"));
        let copy = node_rect(&h.get_by_label(ui_kit::t!(
            "Copy selected cells with headers",
            "复制所选内容和列名"
        )));
        assert!(
            select.right() < time.left() && time.right() < copy.left() && copy.right() <= 684.0,
            "{english} {select:?} {time:?} {copy:?}"
        );
        h.get_by_label(label).simulate_click();
        h.run_steps(4);
        h.get_by_label(ui_kit::t!("Result 3", "结果 3"))
            .simulate_click();
        h.run_steps(4);
        assert_eq!(h.state().borrow().as_ref().unwrap().active_set, 2);
    }
}

#[test]
fn result_bar_switch_during_edit_keeps_draft_in_source_set() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = result_grid_harness(1100.0, 720.0, true);
    {
        let mut cell = h.state().borrow_mut();
        let q = cell.as_mut().unwrap();
        q.results.resize(2, q.results[0].clone());
    }
    h.run_steps(3);
    click_cell(&mut h, 1, 1);
    type_into(&mut h, "x");
    assert_eq!(q_snap(&h).editing, Some((1, 1)));
    h.get_by_label("结果 2").simulate_click();
    h.run_steps(4);
    let cell = h.state().borrow();
    let q = cell.as_ref().unwrap();
    assert_eq!(q.active_set, 1);
    assert_eq!(q.q_editing, None);
    assert_eq!(q.q_changes_set, 0);
    assert_eq!(q.q_changes.get(1, "role"), Some(Some("x")));
}

#[test]
fn grid_saves_grouped_changes_by_original_key_in_sqlite() {
    let dir = std::env::temp_dir().join(format!("sj-edits-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = test_app(vec![], 0);
    app.config_dir = dir.clone();
    app.service = Arc::new(shujing_core::Service::new(&dir));
    let mut info = app.conns[1].clone();
    let db = dir.join("edits.db");
    std::fs::File::create_new(&db).unwrap();
    info.file_path = Some(db.to_string_lossy().into_owned());
    app.conns = std::rc::Rc::new(vec![info.clone()]);
    let rt = crate::net::runtime();
    rt.block_on(app.service.connect(info)).unwrap();
    let service = app.service.clone();
    let sql = |s: &str| {
        rt.block_on(service.run_sql("c2", s.to_string(), None))
            .unwrap()
    };
    sql("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT, note TEXT)");
    sql("INSERT INTO items VALUES (1,'a','first'), (2,'b','second')");
    let mut t = TableTab::new("c2".into(), "items".into(), None);
    t.columns = ["id", "name", "note"].map(String::from).into();
    t.pk_cols = vec!["id".into()];
    t.rows = vec![vec![
        Some("1".into()),
        Some("a".into()),
        Some("first".into()),
    ]].into();
    for (col, val) in [(0, "11"), (1, "甲"), (1, "甲"), (2, "")] {
        table_view::stage_cell(
            &mut t.rows,
            &t.columns,
            &t.pk_cols,
            &mut t.orig_pks,
            &mut t.changes,
            0,
            col,
            val.into(),
        );
    }
    assert_eq!(t.changes.len(), 3);
    app.tabs.push(Tab {
        id: "edit".into(),
        title: "items".into(),
        kind: TabKind::Table(t),
    });
    let ctx = egui::Context::default();
    let (tx, rx) = std::sync::mpsc::channel();
    app.event_tx = tx;
    let expect_saved = || {
        let reply = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let BgEvent::ChangesSaved { result, .. } = reply else {
            panic!("expected ChangesSaved")
        };
        assert_eq!(result.unwrap(), 1);
    };
    app.skip_edit_preview = true;
    table_view::execute_tab_action(
        &mut app,
        &ctx,
        table_view::TabAction::SaveChanges {
            tab_id: "edit".into(),
        },
    );
    expect_saved();
    let mut q = test_query_tab();
    q.results = sql("SELECT * FROM items ORDER BY id");
    assert_eq!(q.results[0].rows.cell(1, 1), Some("甲"));
    assert_eq!(q.results[0].rows.cell(1, 2), None);
    q.result_pk = vec!["id".into()];
    q.pk_checked = true;
    q.result_table = Some("items".into());
    q.result_conn_id = Some("c2".into());
    q.q_changes
        .edit_query(0, "name", Some("b"), Some("乙".into()));
    q.q_changes.edit_query(0, "note", Some("second"), None);
    q.q_changes
        .edit_query(0, "note", Some("second"), Some("second".into()));
    app.tabs.push(Tab {
        id: "query".into(),
        title: "query".into(),
        kind: TabKind::Query(q),
    });
    table_view::execute_tab_action(
        &mut app,
        &ctx,
        table_view::TabAction::SaveQueryChanges {
            tab_id: "query".into(),
        },
    );
    expect_saved();
    let data = sql("SELECT * FROM items ORDER BY id");
    let rows = &data[0].rows;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.cell(0, 0), Some("2"));
    assert_eq!(rows.cell(0, 1), Some("乙"));
    assert_eq!(rows.cell(0, 2), Some("second"));
    assert_eq!(rows.cell(1, 0), Some("11"));
    assert_eq!(rows.cell(1, 1), Some("甲"));
    rt.block_on(service.disconnect("c2")).unwrap();
    drop(service);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn table_grid_copy_obeys_hidden_columns_order_and_selection() {
    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = keyboard_grid_harness(8);
    {
        let mut app = h.state().borrow_mut();
        let t = app.tabs[2].table_data_mut().unwrap();
        t.hidden_cols = vec![
            "role_name".into(),
            "access_urls".into(),
            "status".into(),
            "created_at".into(),
        ];
        t.col_order = vec!["role".into(), "id".into()];
        t.sel_range = Some(((1, 1), (0, 0)));
        t.multi_sel.clear();
        t.selected = Some((0, 0));
    }
    h.run_steps(3);
    assert_eq!(key_once(&mut h, egui::Key::C, cmd()), "admin\t1\neditor\t2");
    {
        let mut app = h.state().borrow_mut();
        let t = app.tabs[2].table_data_mut().unwrap();
        t.sel_range = None;
        t.multi_sel = vec![0, 2];
        t.rows[2][1] = None;
    }
    h.input_mut().events.push(egui::Event::Copy);
    assert_eq!(drain_copies(&mut h, 2), ["admin\t1\nNULL\t3"]);
}

#[test]
fn inactive_table_roundtrip_preserves_edits_and_ignores_stale_responses() {
    let mut app = test_app(vec![stub_tab("a", "a"), stub_tab("b", "b")], 0);
    let ctx = egui::Context::default();
    app.park_previous_table();
    app.table_tab_mut("t-b").unwrap().load_seq = 2;
    for (seq, text) in [(2, "正确"), (1, "过期")] {
        let mut rows = shujing_core::RowStore::new();
        rows.push_row([Some("7".into()), Some(text.repeat(4096)), None]);
        app.event_tx.send(BgEvent::RowsLoaded {
            tab_id: "t-b".into(),
            seq,
            result: Ok(shujing_core::ExecResult {
                columns: vec!["id".into(), "name".into(), "note".into()],
                rows: Arc::new(rows),
                ..Default::default()
            }.into()),
            sql: String::new(),
        }).unwrap();
    }
    app.drain_events(&ctx);
    let b = app.table_tab_mut("t-b").unwrap();
    assert_eq!(b.rows.len(), 1);
    assert!(!b.rows.park(), "the background page has not been expanded");
    app.active_tab = 1;
    app.park_previous_table();
    let b = app.table_tab_mut("t-b").unwrap();
    assert_eq!(b.rows[0][1], Some("正确".repeat(4096)));
    assert_eq!(b.rows[0][2], None);
    app.tabs.swap(0, 1);
    app.park_previous_table();
    assert!(!app.table_tab_mut("t-b").unwrap().rows.park(), "clean page parked by ID");
    app.active_tab = 0;
    app.park_previous_table();
    let b = app.table_tab_mut("t-b").unwrap();
    b.pk_cols = vec!["id".into()];
    table_view::stage_cell(
        &mut b.rows,
        &b.columns,
        &b.pk_cols,
        &mut b.orig_pks,
        &mut b.changes,
        0, 0, "8".into(),
    );
    b.editing = Some((0, 1));
    b.draft = "未确认".into();
    app.active_tab = 1;
    app.park_previous_table();
    app.active_tab = 0;
    app.park_previous_table();
    let b = app.table_tab("t-b").unwrap();
    assert_eq!(b.load_seq, 2);
    assert_eq!(b.rows_gen, 1);
    assert_eq!(b.rows[0][0].as_deref(), Some("8"));
    assert_eq!(b.changes.len(), 1);
    assert_eq!(b.orig_pks[&0], [("id".to_string(), "7".to_string())]);
    assert_eq!(b.editing, Some((0, 1)));
    assert_eq!(b.draft, "未确认");
}

#[test]
fn font_atlas_limit_respects_smaller_devices() {
    let mut app = test_app(vec![], 0);
    let ctx = egui::Context::default();
    for (limit, expected) in [(None, None), (Some(2048), Some(2048)), (Some(16384), Some(4096))] {
        let mut input = egui::RawInput { max_texture_side: limit, ..Default::default() };
        eframe::App::raw_input_hook(&mut app, &ctx, &mut input);
        assert_eq!(input.max_texture_side, expected);
    }
}

#[test]
fn table_grid_borrows_row_store_for_view_copy_and_context_menu() {
    use egui_kittest::kittest::Queryable as _;

    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut h = keyboard_grid_harness(8);
    let source = Arc::new(shujing_core::RowStore::from_vecs(role_tab().rows.clone()));
    {
        let mut app = h.state().borrow_mut();
        let tab = app.tabs[2].table_data_mut().unwrap();
        tab.rows = shujing_core::TableRows::deferred(source.clone());
        tab.base_widths.clear();
    }
    h.run_steps(3);
    // 两行数据共用表体裁剪区，避免为每个格子创建独立绘制批次。
    let clips: Vec<_> = h.output().shapes.iter().filter_map(|shape| {
        if let egui::Shape::Text(t) = &shape.shape {
            if matches!(t.galley.text(), "admin" | "editor") {
                return Some(shape.clip_rect);
            }
        }
        None
    }).collect();
    assert_eq!(clips.len(), 2);
    assert_eq!(clips[0], clips[1]);
    assert_eq!(Arc::strong_count(&source), 2, "draw keeps the shared page");
    let pos = data_cell(&h, 1, 1);
    right_click_at(&mut h, pos);
    h.get_by_label("复制单元格").simulate_click();
    assert_eq!(drain_copies(&mut h, 6), ["editor"]);
    assert_eq!(Arc::strong_count(&source), 2, "copy keeps the shared page");
    let pos = data_cell(&h, 0, 1);
    click_grid(&mut h, pos);
    h.run_steps(3);
    assert!(h.state().borrow().tabs[2].table_data().unwrap().detail);
    assert_eq!(Arc::strong_count(&source), 2, "opening details keeps the shared page");
}

#[test]
fn compact_table_exports_keep_null_empty_and_line_breaks_distinct() {
    let mut rows = shujing_core::RowStore::new();
    rows.push_row([None, Some(""), Some("中文|x\ny")]);
    let columns = ["a", "b", "c"].map(String::from);
    assert_eq!(
        table_view::export_rows_text(&columns, &rows, '\t'),
        "a\tb\tc\n\t\t中文|x y\n"
    );
    assert_eq!(
        table_view::export_rows_markdown(&columns, &rows),
        "| a | b | c |\n| --- | --- | --- |\n| NULL |  | 中文\\|x y |\n"
    );
}

/// 两种上传方式使用同一份 egui 输出。连续改变网格大小和字形，覆盖缓冲增长、
/// 缩小和复用旧帧时的切片偏移。普通离屏截图默认不会申请可映射主缓冲区。
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn metal_mesh_upload_matches_staging_across_resizes() {
    use eframe::egui_wgpu::{wgpu, WgpuSetup};
    use egui_kittest::wgpu::{create_render_state, WgpuTestRenderer};
    use egui_kittest::TestRenderer as _;

    let _guard = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = create_render_state(crate::mac_wgpu_options().wgpu_setup);
    let info = state.adapter.get_info();
    let mapping = wgpu::Features::MAPPABLE_PRIMARY_BUFFERS;
    let supported = info.backend == wgpu::Backend::Metal
        && info.device_type == wgpu::DeviceType::IntegratedGpu
        && state.adapter.features().contains(mapping);
    let opted_out = std::env::var("SHUJING_WGPU_UPLOAD").is_ok_and(|v| v == "staging");
    assert_eq!(
        state.device.features().contains(mapping),
        supported && !opted_out
    );

    let mut native = WgpuTestRenderer::from_render_state(state);
    let mut staging = WgpuTestRenderer::from_setup(WgpuSetup::default());
    let ctx = egui::Context::default();
    ShujingApp::apply_fonts(&ctx);
    crate::theme::apply(&ctx);
    let mut tab = role_tab();
    for (i, (w, h)) in [(760., 420.), (1272., 780.), (684., 362.), (1024., 700.)]
        .into_iter()
        .enumerate()
    {
        tab.rows[0][1] = Some(format!("用户 {i} · 金额 ¥{}", i * 127));
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(w, h),
            )),
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            let _ = table_view::draw_table_view(ctx, "upload-test", &mut tab, &[]);
        });
        native.handle_delta(&output.textures_delta);
        staging.handle_delta(&output.textures_delta);
        let actual = native.render(&ctx, &output).unwrap();
        let expected = staging.render(&ctx, &output).unwrap();
        assert!(
            actual == expected,
            "mesh upload changed pixels at {w} × {h}"
        );
    }
}
