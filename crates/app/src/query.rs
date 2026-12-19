//! 查询标签:SQL 编辑 + 执行 + 多结果集。
use ui_kit::theme::RespTip;

use crate::app::QueryTab;
use crate::table_view::TabAction;
use crate::{grid, icons, theme};
use egui::{Align, Color32, Layout, RichText, Sense};
use shujing_core::ConnInfo;

pub fn draw_query_view(
    conns: &[ConnInfo],
    ctx: &egui::Context,
    tab_id: &str,
    q: &mut QueryTab,
    snippets: &[String],
    databases: &[String],
    show_db: bool,
    ac_tables: &[String],
    ac_columns: &std::collections::HashMap<String, Vec<String>>,
    ac_db: Option<&str>,
    modal_open: bool,
) -> Vec<TabAction> {
    let mut actions = Vec::new();
    let p = theme::c();

    egui::TopBottomPanel::top("query_toolbar")
        .show_separator_line(false)
        .exact_height(theme::toolbar_h())
        .frame(egui::Frame::new().fill(p.panel).inner_margin(egui::Margin {
            left: 14,
            right: 10,
            top: 0,
            bottom: 0,
        }))
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                // 只列能在查询页里跑的连接(SQL 型 + Redis 命令通道):此前全部连接
                // 都列,在 SQL 查询页里能把 Kafka/Consul 选成目标,运行才报"无 SQL 执行面"
                let opts: Vec<(String, String)> = conns
                    .iter()
                    .filter(|c| c.db_type.has_query_surface())
                    .map(|c| (c.id.clone(), c.name.clone()))
                    .collect();
                let sel_name = conns
                    .iter()
                    .find(|c| c.id == q.conn_id)
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| ui_kit::t!("Select connection", "选择连接").into());
                ui.label(RichText::new(ui_kit::t!("Connection", "连接")).size(theme::fs_aux()).color(p.muted));
                if let Some(new_id) =
                    theme::select(ui, "query-conn-select", &sel_name, &opts, 180.0)
                {
                    q.conn_id = new_id;
                }
                // 会话库下拉(MySQL 多库连接):执行前 USE,否则裸表名报 No database selected
                if show_db && !databases.is_empty() {
                    let db_opts: Vec<(String, String)> = databases
                        .iter()
                        .map(|d| (d.clone(), d.clone()))
                        .collect();
                    let sel_db = q
                        .database
                        .clone()
                        .unwrap_or_else(|| ui_kit::t!("(default db)", "(连接默认库)").into());
                    ui.label(RichText::new(ui_kit::t!("DB", "库")).size(theme::fs_aux()).color(p.muted));
                    if let Some(new_db) =
                        theme::select(ui, "query-db-select", &sel_db, &db_opts, 150.0)
                    {
                        q.database = Some(new_db);
                    }
                }
                let is_redis = conns
                    .iter()
                    .find(|c| c.id == q.conn_id)
                    .map(|c| c.db_type == shujing_core::DbType::Redis)
                    .unwrap_or(false);
                if !is_redis {
                    let lim_opts: Vec<(String, String)> = crate::app::QUERY_MAX_ROW_OPTS
                        .iter()
                        .map(|&n| (n.to_string(), ui_kit::tf!("{n} rows", "{n} 行")))
                        .collect();
                    let cur_lim = ui_kit::tf!("{} rows", "{} 行", q.max_rows.max(1));
                    ui.label(RichText::new(ui_kit::t!("Limit", "上限")).size(theme::fs_aux()).color(p.muted));
                    if let Some(v) = theme::select(ui, "query-limit-select", &cur_lim, &lim_opts, 92.0) {
                        if let Ok(n) = v.parse::<usize>() {
                            q.max_rows = n;
                        }
                    }
                }
                if q.running {
                    ui.add(egui::Spinner::new().size(theme::fs_px(11.0)).color(p.muted));
                    if theme::button(ui, ui_kit::t!("Cancel", "取消"), theme::BtnKind::Secondary).clicked() {
                        actions.push(TabAction::CancelQuery {
                            tab_id: tab_id.to_string(),
                        });
                    }
                }
                if let Some(err) = &q.error {
                    ui.label(
                        RichText::new(crate::icons::clip(err, 90))
                            .size(theme::fs_aux())
                            .color(p.red),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let runnable = !q.running && !q.sql.trim().is_empty() && !q.conn_id.is_empty();
                    let run = theme::button_shortcut(
                        ui,
                        if is_redis {
                            ui_kit::t!("Execute", "执行命令")
                        } else {
                            ui_kit::t!("Run", "运行")
                        },
                        "⌘↵",
                        if runnable {
                            theme::BtnKind::Primary
                        } else {
                            theme::BtnKind::Secondary
                        },
                    );
                    run.clone().tip(if is_redis {
                        ui_kit::t!("Execute Redis command (⌘↵)", "执行 Redis 命令 (⌘↵)")
                    } else {
                        ui_kit::t!("Run SQL (⌘↵)", "运行 SQL (⌘↵)")
                    });
                    if runnable && run.clicked() {
                        actions.push(if is_redis {
                            TabAction::RunRedisCmd {
                                tab_id: tab_id.to_string(),
                            }
                        } else {
                            TabAction::RunQuery {
                                tab_id: tab_id.to_string(),
                            }
                        });
                    }
                    let has_grid = q
                        .results
                        .get(q.active_set)
                        .map(|r| !r.columns.is_empty())
                        .unwrap_or(false);
                    // 导出收纳为单一菜单:CSV/Excel/Parquet/JSON 四格式
                    // (按钮常驻,不可用时菜单内灰置——随结果集异步出现/消失会把
                    // 右侧按钮整体平移,按压中的点击被吞)
                    let exp = theme::tool_menu(
                        ui,
                        Some(&crate::icons::DOWNLOAD),
                        ui_kit::t!("Export", "导出"),
                        "",
                        |ui| {
                            ui.set_min_width(180.0);
                            macro_rules! item {
                                ($label:expr, $enabled:expr) => {{
                                    theme::menu_item_ex(ui, $label, false, false, $enabled).clicked()
                                }};
                            }
                            if item!(ui_kit::t!("Export CSV", "导出 CSV"), has_grid) {
                                actions.push(TabAction::ExportQueryCsv {
                                    tab_id: tab_id.to_string(),
                                });
                                ui.close_menu();
                            }
                            let mut push_xlsx = false;
                            let mut push_parquet = false;
                            if item!(ui_kit::t!("Export Excel", "导出 Excel"), has_grid) {
                                push_xlsx = true;
                            }
                            if item!(ui_kit::t!("Export Parquet", "导出 Parquet"), has_grid) {
                                push_parquet = true;
                            }
                            if push_xlsx || push_parquet {
                                if let Some(r) = q.results.get(q.active_set) {
                                    if !r.columns.is_empty() {
                                        if push_xlsx {
                                            actions.push(TabAction::ExportXlsx {
                                                suggest: ui_kit::t!("query-results.xlsx", "查询结果.xlsx")
                                                    .into(),
                                                columns: r.columns.clone(),
                                                rows: r.rows.to_vecs(),
                                            });
                                        }
                                        if push_parquet {
                                            actions.push(TabAction::ExportParquet {
                                                suggest: ui_kit::t!(
                                                    "query-results.parquet",
                                                    "查询结果.parquet"
                                                )
                                                .into(),
                                                columns: r.columns.clone(),
                                                rows: r.rows.to_vecs(),
                                            });
                                        }
                                    }
                                }
                                ui.close_menu();
                            }
                            if item!(ui_kit::t!("Export JSON", "导出 JSON"), has_grid) {
                                actions.push(TabAction::ExportQueryJson {
                                    tab_id: tab_id.to_string(),
                                });
                                ui.close_menu();
                            }
                        },
                    );
                    if !has_grid {
                        exp.tip(ui_kit::t!(
                            "Nothing to export in this result set (no grid)",
                            "当前结果集不可导出(无表格)"
                        ));
                    }
                    // 低频操作收进「更多」:存为新表/插件/计划/优化
                    // (工具栏可见控件收敛到 运行/AI/格式化/片段/历史/导出/更多)
                    let _ = theme::tool_menu(
                        ui,
                        Some(&crate::icons::ELLIPSIS),
                        ui_kit::t!("More", "更多"),
                        "",
                        |ui| {
                            ui.set_min_width(200.0);
                            macro_rules! low_item {
                                ($label:expr, $tip:expr, $enabled:expr) => {{
                                    let b = theme::menu_item_ex(ui, $label, false, false, $enabled);
                                    b.clone().tip($tip);
                                    b.clicked()
                                }};
                            }
                            if low_item!(
                                ui_kit::t!("Save as Table", "存为新表"),
                                ui_kit::t!("Save the result set as a new table", "结果集保存为新表"),
                                has_grid
                            ) {
                                actions.push(TabAction::SaveResultAsTableOpen {
                                    tab_id: tab_id.to_string(),
                                });
                                ui.close_menu();
                            }
                            if low_item!(
                                ui_kit::t!("Plugin", "插件"),
                                ui_kit::t!("Transform the result set with a plugin", "用插件处理结果集"),
                                has_grid
                            ) {
                                actions.push(TabAction::PluginRun {
                                    tab_id: tab_id.to_string(),
                                });
                                ui.close_menu();
                            }
                            if !is_redis {
                                if low_item!(
                                    ui_kit::t!("Plan (EXPLAIN)", "计划 (EXPLAIN)"),
                                    ui_kit::t!(
                                        "EXPLAIN plan (result goes to the results area, not history)",
                                        "EXPLAIN 执行计划(结果进结果区,不进历史)"
                                    ),
                                    true
                                ) {
                                    actions.push(TabAction::ExplainQuery {
                                        tab_id: tab_id.to_string(),
                                    });
                                    ui.close_menu();
                                }
                                if low_item!(
                                    ui_kit::t!("Optimize", "优化"),
                                    ui_kit::t!(
                                        "SQL optimization analysis (EXPLAIN + rule diagnostics)",
                                        "SQL 优化分析(EXPLAIN + 规则诊断)"
                                    ),
                                    true
                                ) {
                                    q.optimize = Some(super::app::OptimizeState {
                                        running: false,
                                        ran: false,
                                        plan: None,
                                        error: None,
                                        frozen: 0,
                                    });
                                    ui.close_menu();
                                }
                            }
                        },
                    );
                    if !is_redis {
                        let ai = icons::icon_button(ui, &crate::icons::SPARKLES, "");
                        let ai_clicked = ai.clicked();
                        ai.tip(ui_kit::t!(
                            "AI Assistant: generate SQL / explain / optimization tips (configure API in Settings)",
                            "AI 助手:生成 SQL / 解释 / 优化建议(设置里配 API)"
                        ));
                        if ai_clicked {
                            actions.push(TabAction::OpenAiAssist {
                                tab_id: tab_id.to_string(),
                                mode: 0,
                            });
                        }
                    }
                    // 格式化:与同栏其它入口同一张脸(此前 格式化/AI 是带框按钮,
                    // 历史/片段/导出是裸文字)
                    let format_clicked = !is_redis
                        && theme::tool_button(
                            ui,
                            Some(&crate::icons::ALIGN_LEFT),
                            ui_kit::t!("Format", "格式化"),
                            ui_kit::t!(
                                "Beautify SQL (uppercase keywords + line breaks and indent)",
                                "美化 SQL(关键字大写+换行缩进)"
                            ),
                        );
                    if format_clicked && !q.sql.trim().is_empty() {
                        q.sql = shujing_core::sql_format::format_sql(&q.sql);
                    }
                    // 片段:保存当前 SQL / 点一条插入编辑器 / 右侧 × 删除
                    let _ = theme::tool_menu(
                        ui,
                        Some(&crate::icons::BOOKMARK),
                        ui_kit::t!("Snippets", "片段"),
                        "",
                        |ui| {
                            ui.set_min_width(300.0);
                            if !is_redis && !q.sql.trim().is_empty() {
                                if theme::menu_item(ui, &ui_kit::t!(
                                        "Save Current SQL as Snippet",
                                        "保存当前 SQL 为片段"
                                    ))
                                    .clicked()
                                {
                                    actions.push(TabAction::SnippetSave {
                                        sql: q.sql.clone(),
                                    });
                                    ui.close_menu();
                                }
                                ui.separator();
                            }
                            if snippets.is_empty() {
                                ui.label(
                                    RichText::new(ui_kit::t!("No snippets", "暂无片段"))
                                        .size(theme::fs_px(12.0))
                                        .color(p.muted),
                                );
                            }
                            for (i, snip) in snippets.iter().enumerate() {
                                let preview: String = snip.chars().take(56).collect();
                                ui.horizontal(|ui| {
                                    if ui
                                        .button(RichText::new(preview).font(theme::mono(11.5)))
                                        .tip(snip)
                                        .clicked()
                                    {
                                        if !q.sql.trim().is_empty() {
                                            q.sql.push('\n');
                                        }
                                        q.sql.push_str(snip);
                                        ui.close_menu();
                                    }
                                    if icons::icon_button(
                                        ui,
                                        &crate::icons::X,
                                        ui_kit::t!("Delete snippet", "删除片段"),
                                    )
                                    .clicked()
                                    {
                                        actions.push(TabAction::SnippetDelete { idx: i });
                                        ui.close_menu();
                                    }
                                });
                            }
                        },
                    );
                    // 执行历史:点一条回到编辑器;完整历史另开弹窗
                    let history = q.history.clone();
                    let _ = theme::tool_menu(
                        ui,
                        Some(&crate::icons::HISTORY),
                        ui_kit::t!("History", "历史"),
                        ui_kit::t!("Execution history", "执行历史"),
                        |ui| {
                            ui.set_min_width(280.0);
                            if history.is_empty() {
                                ui.label(
                                    RichText::new(ui_kit::t!("No history", "暂无记录"))
                                        .size(theme::fs_px(12.0))
                                        .color(p.muted),
                                );
                            }
                            for (i, h) in history.iter().enumerate() {
                                let preview: String = h.chars().take(52).collect();
                                if ui
                                    .button(
                                        RichText::new(format!("{}. {}", i + 1, preview))
                                            .font(theme::mono(11.5)),
                                    )
                                    .tip(h)
                                    .clicked()
                                {
                                    q.sql = h.clone();
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                            if ui
                                .button(
                                    RichText::new(ui_kit::t!("Open full history…", "打开完整历史…"))
                                        .size(theme::fs_px(12.0)),
                                )
                                .clicked()
                            {
                                actions.push(TabAction::OpenQueryHistory {
                                    tab_id: tab_id.to_string(),
                                });
                                ui.close_menu();
                            }
                        },
                    );
                });
            });
            theme::hairline_bottom(ui);
        });

    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(p.bg)
                .inner_margin(egui::Margin::symmetric(12, 12)),
        )
        .show(ctx, |ui| {
            let is_redis = conns
                .iter()
                .find(|c| c.id == q.conn_id)
                .map(|c| c.db_type == shujing_core::DbType::Redis)
                .unwrap_or(false);
            // 编辑器卡片:有无结果都保持上下分割结构,运行后无布局跳动
            let editor_h = if !q.results.is_empty() {
                (ui.available_height() * 0.32).clamp(110.0, 260.0)
            } else {
                // 空态也只占上部(预留底部诊断条 20px),下方留给结果占位区
                ((ui.available_height() - 20.0) * 0.45).clamp(140.0, 320.0)
            };
            // 实时诊断条(恒定占位 16px,有无问题不跳布局):本地静态检查,
            // 文本哈希缓存,同一文本不重算;Redis 命令页不适用。
            // 位置必须在卡片上方:Frame::show 吃满剩余矩形(0.31 坑),放卡片下方会被挤出面板底
            if !is_redis {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                q.sql.hash(&mut h);
                let hash = h.finish();
                let stale = q
                    .lint_cache
                    .as_ref()
                    .map(|(k, _)| *k != hash)
                    .unwrap_or(true);
                if stale {
                    q.lint_cache = Some((hash, shujing_core::sql_lint::lint(&q.sql)));
                }
                let findings = q
                    .lint_cache
                    .as_ref()
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default();
                ui.allocate_ui(egui::vec2(ui.available_width(), 16.0), |ui| {
                    if findings.is_empty() {
                        // 无问题:只占位不画字
                        let _ = ui.label(RichText::new("").size(theme::fs_px(10.5)));
                    } else {
                        let ft = |f: &shujing_core::sql_lint::Finding| -> String {
                            let msg = match f.kind {
                                shujing_core::sql_lint::LintKind::UpdateNoWhere => ui_kit::t!(
                                    "UPDATE without WHERE — affects the whole table",
                                    "UPDATE 语句没有 WHERE,会改动全表"
                                )
                                .to_string(),
                                shujing_core::sql_lint::LintKind::DeleteNoWhere => ui_kit::t!(
                                    "DELETE without WHERE — removes all rows",
                                    "DELETE 语句没有 WHERE,会清空全表"
                                )
                                .to_string(),
                                shujing_core::sql_lint::LintKind::UnclosedQuote => {
                                    ui_kit::t!("Unclosed single quote", "单引号不闭合").to_string()
                                }
                                shujing_core::sql_lint::LintKind::UnbalancedParens => {
                                    ui_kit::t!("Unbalanced parentheses", "括号不配对").to_string()
                                }
                            };
                            if f.line > 0 {
                                ui_kit::tf!("Line {}: {}", "第 {} 行:{}", f.line, msg)
                            } else {
                                msg
                            }
                        };
                        let first = ft(&findings[0]);
                        let label = if findings.len() == 1 {
                            first
                        } else {
                            format!("{} (+{})", first, findings.len() - 1)
                        };
                        let danger = findings.iter().any(|f| {
                            matches!(
                                f.kind,
                                shujing_core::sql_lint::LintKind::UpdateNoWhere
                                    | shujing_core::sql_lint::LintKind::DeleteNoWhere
                            )
                        });
                                                let resp = ui.label(
                            RichText::new(format!("● {}", icons::clip(&label, 120)))
                                .size(theme::fs_px(10.5))
                                .color(if danger { p.red } else { theme::c().orange }),
                        );
                        let tip = findings
                            .iter()
                            .map(|f| ft(f))
                            .collect::<Vec<_>>()
                            .join("\n");
                        resp.tip(tip);
                    }
                });
            }

            // 编辑器容器:比页面底亮半级(input_bg)+描边圆角,传达"代码区"语义;
            // 左内边距留出行号 gutter(与高亮 layouter 同源行高,滚动同步)
            let editor_frame = egui::Frame::new()
                .fill(p.input_bg)
                .stroke(egui::Stroke::new(1.0, p.border))
                .corner_radius(egui::CornerRadius::same(theme::radius_card() as u8))
                .inner_margin(egui::Margin {
                    left: 44,
                    right: 12,
                    top: 12,
                    bottom: 12,
                });
            editor_frame.show(ui, |ui| {
                ui.set_min_height(editor_h);
                ui.set_max_height(editor_h);
                // 行高取高亮 layouter 的真实行高(TextEdit 布局即 layout job)
                let one = crate::sql_highlight::highlight_cached(ui.ctx(), "1", 10.0);
                let lh = one.rect.height().max(14.0);
                let content_rect = ui.max_rect();
                let sa = egui::ScrollArea::vertical()
                        .id_salt(format!("sql-editor-scroll-{tab_id}"))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let mut layouter = |ui: &egui::Ui, sql: &str, wrap_width: f32| {
                                // 缓存版:输入停顿/滚动时不再每帧全量重排长 SQL
                                crate::sql_highlight::highlight_cached(ui.ctx(), sql, wrap_width)
                            };
                            // 补全弹层打开时先消费 ↑↓/Tab/Enter/Esc,TextEdit 不再响应。
                            // 仅当编辑器持有焦点才吞:焦点在别处(如结果网格的单元格编辑器)
                            // 时这些键属于那个控件,吞掉会劫持其 Enter 提交/Esc 取消
                            let te_id = egui::Id::new(format!("sql-editor-{tab_id}"));
                            let ac_was_open = q.ac.is_some()
                                && !is_redis
                                && ui.ctx().memory(|m| m.has_focus(te_id));
                            let mut ac_key: Option<egui::Key> = None;
                            if ac_was_open {
                                for key in [
                                    egui::Key::ArrowDown,
                                    egui::Key::ArrowUp,
                                    egui::Key::Tab,
                                    egui::Key::Enter,
                                    egui::Key::Escape,
                                ] {
                                    if ui
                                        .input_mut(|i| i.consume_key(egui::Modifiers::NONE, key))
                                    {
                                        ac_key = Some(key);
                                        break;
                                    }
                                }
                            }
                            let te_resp = ui.add(
                                egui::TextEdit::multiline(&mut q.sql)
                                    .id(te_id)
                                    .code_editor()
                                    .frame(false)
                                    .margin(egui::Margin::ZERO)
                                    .hint_text(
                                        RichText::new(if is_redis {
                                            ui_kit::t!("GET key    ⌘↵ Execute", "GET key    ⌘↵ 执行命令")
                                        } else {
                                            ui_kit::t!("SELECT / INSERT / UPDATE / DDL …    ⌘↵ Run    ⌃Space Complete", "SELECT / INSERT / UPDATE / DDL …    ⌘↵ 运行    ⌃Space 补全")
                                        })
                                        .font(theme::mono(12.0))
                                        .color(p.muted),
                                    )
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(5)
                                    .layouter(&mut layouter),
                            );
                            if !is_redis {
                                draw_autocomplete(
                                    ui,
                                    &te_resp,
                                    te_id,
                                    tab_id,
                                    q,
                                    ac_tables,
                                    ac_columns,
                                    ac_key,
                                    &mut actions,
                                );
                            }
                        });
                // 行号 gutter:画在 editor_frame 左侧 44pt 的留白里,
                // 不能画在 content_rect 内部——否则行号会压在 SQL 代码上。
                let off_y = sa.state.offset.y;
                let clip = content_rect;
                let gutter_clip = egui::Rect::from_min_max(
                    egui::pos2(content_rect.left() - 44.0, clip.top()),
                    egui::pos2(content_rect.left(), clip.bottom()),
                );
                let gp = ui.painter().with_clip_rect(gutter_clip);
                let line_x = content_rect.left() - 6.0;
                let nlines = q.sql.lines().count().max(1);
                gp.line_segment(
                    [
                        egui::pos2(line_x, clip.top()),
                        egui::pos2(line_x, clip.bottom()),
                    ],
                    egui::Stroke::new(1.0, p.border),
                );
                for i in 0..nlines {
                    // content_rect 已在 editor_frame 的内边距之内(顶部 12pt 已扣掉),
                    // 这里再加 12 会把行号整体下推一行。
                    let y = content_rect.top() + (i as f32 + 0.5) * lh - off_y;
                    if y < clip.top() || y > clip.bottom() {
                        continue;
                    }
                    gp.text(
                        egui::pos2(line_x - 6.0, y),
                        egui::Align2::RIGHT_CENTER,
                        (i + 1).to_string(),
                        theme::mono(11.0),
                        p.muted,
                    );
                }
            });

// ⌘/:选中行注释切换(弹窗打开时不响应,防穿透后台执行)
            if !is_redis
                && !modal_open
                && ui.input(|i| i.key_pressed(egui::Key::Slash) && i.modifiers.command)
            {
                if let Some(state) =
                    egui::TextEdit::load_state(ui.ctx(), egui::Id::new(format!("sql-editor-{tab_id}")))
                {
                    if let Some(range) = state.cursor.char_range() {
                        let (a, b) = (range.primary.index, range.secondary.index);
                        let (a, b) = (a.min(b), a.max(b));
                        toggle_comment(&mut q.sql, a, b);
                    }
                }
            }
            // ⌘Enter 执行:弹窗打开时(⌘P 快速打开等)不响应——内容区先于弹窗绘制,
            // 不加门会在弹窗下静默重跑 SQL(尤其 UPDATE/DELETE)
            if !modal_open
                && ui.input(|i| {
                    i.key_pressed(egui::Key::Enter) && (i.modifiers.command || i.modifiers.ctrl)
                })
            {
                if is_redis {
                    actions.push(TabAction::RunRedisCmd {
                        tab_id: tab_id.to_string(),
                    });
                } else {
                    // 有选区只执行选中部分
                    let sel_sql = egui::TextEdit::load_state(
                        ui.ctx(),
                        egui::Id::new(format!("sql-editor-{tab_id}")),
                    )
                    .and_then(|st| st.cursor.char_range())
                    .and_then(|range| {
                        let (a, b) = (range.primary.index, range.secondary.index);
                        let (a, b) = (a.min(b), a.max(b));
                        (a < b).then(|| {
                            let start = q.sql.char_indices().nth(a).map(|(i, _)| i).unwrap_or(q.sql.len());
                            let end = q.sql.char_indices().nth(b).map(|(i, _)| i).unwrap_or(q.sql.len());
                            q.sql[start..end].trim().to_string()
                        })
                    })
                    .filter(|s| !s.is_empty());
                    match sel_sql {
                        Some(sel) => actions.push(TabAction::RunQuerySql {
                            tab_id: tab_id.to_string(),
                            sql: sel,
                        }),
                        None => actions.push(TabAction::RunQuery {
                            tab_id: tab_id.to_string(),
                        }),
                    }
                }
            }

            if q.results.is_empty() {
                // 结果占位区:维持分割布局,运行后编辑器不跳;提示快捷键
                let h = ui.available_height().max(64.0);
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::hover());
                let inner = rect.shrink2(egui::vec2(0.0, 10.0));
                ui.painter().rect_stroke(
                    inner,
                    egui::CornerRadius::same(theme::radius_card() as u8),
                    egui::Stroke::new(1.0, p.border),
                    egui::StrokeKind::Inside,
                );
                let msg = if is_redis {
                    ui_kit::t!("⌘↵ Execute — output shows here", "⌘↵ 执行命令,输出显示在这里")
                } else {
                    ui_kit::t!("⌘↵ Run — results show here", "⌘↵ 运行查询,结果显示在这里")
                };
                ui.painter().text(
                    inner.center(),
                    egui::Align2::CENTER_CENTER,
                    msg,
                    egui::FontId::proportional(theme::fs_px(12.0)),
                    p.muted,
                );
                return;
            }
            ui.add_space(10.0);

            // 结果集元信息 + 切换
            let r = &q.results[q.active_set.min(q.results.len().saturating_sub(1))];
            // 回写判定:单表 SELECT + 主键齐全 + 非只读连接
            let read_only = conns
                .iter()
                .find(|c| c.id == q.conn_id)
                .map(|c| c.read_only)
                .unwrap_or(false);
            let editable = !read_only
                && q.result_table.is_some()
                && q.pk_checked
                && !q.result_pk.is_empty()
                && q.result_pk.iter().all(|p| r.columns.contains(p))
                // 改动属于别的结果集时本集只读(行号跨集无意义,防错行 UPDATE)
                && (q.q_changes.is_empty() || q.q_changes_set == q.active_set);
            // 结果网格持焦时按 Esc 把焦点交回 SQL 编辑器(点选结果格后接着写 SQL 不用再点编辑器)
            let editor_focus = egui::Id::new(format!("sql-editor-{tab_id}"));
            let grid_id = format!("query-results-{tab_id}");
            ui.horizontal(|ui| {
                if q.results.len() > 1 {
                    let mut go: Option<usize> = None;
                    for i in 0..q.results.len() {
                        let label = format!("{} {}", ui_kit::t!("Result", "结果"), i + 1);
                        let selected = i == q.active_set;
                        let btn =
                            egui::Button::new(RichText::new(label).size(theme::fs_px(11.5)).color(if selected {
                                p.text
                            } else {
                                p.text2
                            }))
                            .fill(if selected {
                                theme::tint(p.accent, 48)
                            } else {
                                egui::Color32::TRANSPARENT
                            })
                            .stroke(egui::Stroke::NONE)
                            .corner_radius(egui::CornerRadius::same(theme::radius_ctrl() as u8))
                            .min_size(egui::vec2(0.0, 24.0));
                        if ui.add(btn).clicked() {
                            go = Some(i);
                        }
                    }
                    if let Some(i) = go {
                        // 切集:行号不可跨集复用。有未保存改动 → 归属锁定在产生它的
                        // 旧集(切回才能保存);无改动 → 归属跟随新集(本集可直接编辑)
                        if !q.q_changes.is_empty() {
                            q.q_changes_set = q.active_set;
                        } else {
                            q.q_changes_set = i;
                        }
                        q.active_set = i;
                    }
                    ui.add_space(6.0);
                }
                if r.columns.is_empty() {
                    ui.label(
                        RichText::new(ui_kit::tf!("OK · {} rows affected", "OK · 影响 {} 行", r.affected))
                        .size(theme::fs_px(11.5))
                        .color(p.green),
                    );
                } else {
                    ui.label(
                        RichText::new(format!(
                            "{} {}{} · {} ms",
                            r.rows.len(),
                            ui_kit::t!("rows", "行"),
                            if r.truncated {
                                ui_kit::t!(" · truncated", " · 已截断")
                            } else {
                                ""
                            },
                            r.elapsed_ms
                        ))
                        .size(theme::fs_px(11.5))
                        .color(p.text2),
                    );
                    // 右侧:结果网格的选中位置(选中态由网格按自己的 id 存,这里读的是上一帧的)
                    // 与字段来源摘要。原先常驻的按键提示("点选后 ⌘C 复制 · 右键更多")去掉了:
                    // 说明放悬停提示,不占画面
                    let sel = grid::selection(ui.ctx(), &grid_id, (r.rows.len(), r.columns.len()));
                    // 字段来源(完整版):解析 SELECT 清单,JOIN/别名消解/函数/星号全覆盖;
                    // CTE/子查询/UNION 诚实降级(core/lineage.rs 返回原因)。降级时没有可展示
                    // 的信息,不再常驻一行"未追踪"
                    // 字段来源来自执行时快照(result_lineage),不随编辑器改动漂移,
                    // 也不再每帧对当前 SQL 重新解析。
                    let lineage = match q.result_lineage.as_deref() {
                        Some(cols) if !cols.is_empty() => {
                            let pair = |c: &shujing_core::lineage::ColLineage| {
                                format!("{} ← {}", c.output, c.source)
                            };
                            let items: Vec<String> = cols.iter().map(&pair).collect();
                            let summary = if items.len() <= 3 {
                                format!(
                                    "{} · {}",
                                    ui_kit::t!("lineage", "字段来源"),
                                    icons::clip(&items.join(" · "), 80)
                                )
                            } else {
                                format!(
                                    "{} · {} {}",
                                    ui_kit::t!("lineage", "字段来源"),
                                    items.len(),
                                    ui_kit::t!("cols", "列")
                                )
                            };
                            Some((summary, items.join("\n")))
                        }
                        _ => None,
                    };
                    if sel.is_some() || lineage.is_some() {
                        ui.allocate_ui_with_layout(
                            egui::vec2(ui.available_width(), 20.0),
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                if let Some((summary, detail)) = lineage {
                                    ui.label(
                                        RichText::new(summary)
                                            .size(theme::fs_px(11.0))
                                            .color(p.muted),
                                    )
                                    .tip(detail);
                                }
                                if let Some(((r1, c1), (r2, c2))) = sel {
                                    let picked = if (r1, c1) == (r2, c2) {
                                        format!("R{} · {}", r1 + 1, r.columns[c1])
                                    } else {
                                        format!("{} × {}", r2 - r1 + 1, c2 - c1 + 1)
                                    };
                                    ui.label(
                                        RichText::new(picked)
                                            .size(theme::fs_px(11.5))
                                            .color(p.accent),
                                    );
                                }
                            },
                        );
                    }
                }
            });
            ui.add_space(4.0);
            // 结果网格:可编辑结果集(单表 + 主键)走回写通道,其余只读
            if !r.columns.is_empty() {
                if editable {
                    if !q.q_changes.is_empty() {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(ui_kit::tf!("{} changes (unsaved)", "{} 处修改(未保存)", q.q_changes.len()))
                                .size(theme::fs_px(11.5))
                                .color(theme::c().orange),
                            );
                            if theme::button(ui, ui_kit::t!("Commit Changes ⌘S", "保存修改 ⌘S"), theme::BtnKind::Primary)
                                .clicked()
                            {
                                actions.push(TabAction::SaveQueryChanges {
                                    tab_id: tab_id.to_string(),
                                });
                            }
                            if theme::button(ui, ui_kit::t!("Discard", "放弃"), theme::BtnKind::Secondary).clicked() {
                                q.q_changes.clear();
                                q.q_editing = None;
                            }
                        });
                        ui.add_space(4.0);
                    }
                    let (start, commits) = grid::result_rows_editable(
                        ui,
                        &grid_id,
                        &r.columns,
                        &r.column_types,
                        &r.rows,
                        &q.q_changes,
                        &mut q.q_editing,
                        &mut q.q_draft,
                        &mut q.q_frozen,
                        Some(editor_focus),
                        Some(&q.col_comments),
                    );
                    if let Some((ri, ci, old)) = start {
                        q.q_editing = Some((ri, ci));
                        q.q_draft = old;
                    }
                    // 逐格写入(粘贴块/批量填充会一次给出多格);与原值相同的不记
                    for (ri, ci, val) in commits {
                        let Some(col) = r.columns.get(ci) else {
                            continue;
                        };
                        if ri >= r.rows.len() {
                            continue;
                        }
                        let orig = r.rows.cell(ri, ci);
                        let new_v = if val.is_empty() { None } else { Some(val) };
                        if new_v.as_deref() != orig {
                            let col = col.clone();
                            q.q_changes.retain(|(r2, c2, _)| !(*r2 == ri && c2 == &col));
                            q.q_changes.push((ri, col, new_v));
                        }
                    }
                    // ⌘S 保存:全局层(update 循环)已覆盖查询标签,这里不再挂
                    // 处理器(同帧双重 push 会并发执行两批 UPDATE)
                } else {
                    grid::result_rows(
                        ui,
                        &grid_id,
                        &r.columns,
                        &r.column_types,
                        &r.rows,
                        &mut q.q_frozen,
                        Some(editor_focus),
                        Some(&q.col_comments),
                    );
                }
            }
        });

    // 优化分析弹窗
    if q.optimize.is_some() {
        let db_type = conns
            .iter()
            .find(|c| c.id == q.conn_id)
            .map(|c| c.db_type)
            .unwrap_or(shujing_core::DbType::MySql);
        actions.extend(draw_optimize_modal(ctx, tab_id, q, db_type, conns));
    }

    actions
}

/// SQL 优化分析弹窗:静态规则 + EXPLAIN 计划诊断
pub fn draw_optimize_modal(
    ctx: &egui::Context,
    tab_id: &str,
    q: &mut super::app::QueryTab,
    db_type: shujing_core::DbType,
    conns: &[ConnInfo],
) -> Vec<TabAction> {
    let mut actions = Vec::new();
    let Some(state) = q.optimize.as_ref() else {
        return actions;
    };
    let p = theme::c();
    let mut close = false;
    let mut plan_frozen_out = state.frozen;
    let modal = egui::Modal::new(egui::Id::new("sql-optimize"))
        .frame(theme::modal_frame())
        .backdrop_color(p.overlay)
        .show(ctx, |ui| {
            ui.set_width(740.0);
            theme::modal_title(ui, ui_kit::t!("SQL Optimization Analysis", "SQL 优化分析"));
            ui.spacing_mut().item_spacing.y = 8.0;

            // SQL 预览
            let sql = q.sql.trim().to_string();
            egui::Frame::new()
                .fill(p.input_bg)
                .corner_radius(egui::CornerRadius::same(theme::radius_ctrl() as u8))
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(crate::icons::clip(&sql, 160))
                                .font(theme::mono(11.5))
                                .color(p.text2),
                        )
                        .wrap_mode(egui::TextWrapMode::Truncate),
                    );
                });

            if state.running {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(theme::fs_px(12.0)).color(p.muted));
                    ui.label(
                        RichText::new(ui_kit::t!("EXPLAIN running…", "EXPLAIN 执行中…"))
                            .size(theme::fs_px(12.0))
                            .color(p.muted),
                    );
                });
            } else if let Some(err) = &state.error {
                ui.label(RichText::new(icons::clip(err, 120)).size(theme::fs_px(12.0)).color(p.red));
            } else if state.ran {
                // 诊断
                let mut findings = shujing_core::sql_advisor::static_check(&sql);
                if let Some(plan) = &state.plan {
                    findings.extend(shujing_core::sql_advisor::plan_check(db_type, plan));
                }
                let danger = findings
                    .iter()
                    .filter(|f| f.level == shujing_core::sql_advisor::Level::Danger)
                    .count();
                let warn = findings
                    .iter()
                    .filter(|f| f.level == shujing_core::sql_advisor::Level::Warn)
                    .count();
                let (grade, gcol) = if danger > 0 {
                    (ui_kit::t!("Needs Optimization", "需优化"), p.red)
                } else if warn > 0 {
                    (ui_kit::t!("Needs Improvement", "可改进"), theme::c().orange)
                } else {
                    (ui_kit::t!("Good", "良好"), p.green)
                };
                ui.horizontal(|ui| {
                    let g = ui.painter().layout_no_wrap(
                        grade.to_string(),
                        theme::bold(13.0),
                        Color32::PLACEHOLDER,
                    );
                    let gr = egui::Rect::from_center_size(
                        ui.cursor().left_center() + egui::vec2(g.size().x / 2.0 + 10.0, 0.0),
                        egui::vec2(g.size().x + 20.0, 22.0),
                    );
                    ui.allocate_rect(gr, Sense::hover());
                    ui.painter().rect_filled(
                        gr,
                        egui::CornerRadius::same(theme::radius_ctrl() as u8),
                        theme::tint(gcol, 36),
                    );
                    ui.painter().galley(
                        egui::pos2(
                            gr.center().x - g.size().x / 2.0,
                            gr.center().y - g.size().y / 2.0,
                        ),
                        g,
                        gcol,
                    );
                    ui.label(
                        RichText::new(ui_kit::tf!("{danger} risks · {warn} warnings · {} suggestions", "{danger} 项风险 · {warn} 项警告 · {} 条提示", findings.len() - danger - warn))
                        .size(theme::fs_px(11.5))
                        .color(p.muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let dialect = match db_type {
                            shujing_core::DbType::Sqlite => "sqlite · EXPLAIN QUERY PLAN",
                            shujing_core::DbType::Postgres => {
                                "postgres · EXPLAIN (ANALYZE, BUFFERS)"
                            }
                            _ => "mysql · EXPLAIN",
                        };
                        ui.label(RichText::new(dialect).size(theme::fs_px(11.0)).color(p.muted));
                    });
                });
                ui.add_space(2.0);
                ui.label(
                    theme::strong(ui_kit::t!("Recommendations", "诊断建议"), 12.0).color(p.text2),
                );
                // 建议列表有界滚动(按屏幕高度给足,小窗仍有界):原来无界,
                // 计划行多时弹窗被撑得超出窗口、底部被硬裁(渲染巡检实测)
                let scr_h = ui.ctx().screen_rect().height();
                egui::ScrollArea::vertical()
                    .id_salt("optimize-findings")
                    .max_height((scr_h * 0.42).clamp(140.0, 320.0))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for f in &findings {
                            let (badge, col) = match f.level {
                                shujing_core::sql_advisor::Level::Danger => {
                                    (ui_kit::t!("Danger", "危险"), p.red)
                                }
                                shujing_core::sql_advisor::Level::Warn => {
                                    (ui_kit::t!("Warning", "警告"), theme::c().orange)
                                }
                                shujing_core::sql_advisor::Level::Info => {
                                    (ui_kit::t!("Info", "提示"), p.accent)
                                }
                            };
                            ui.horizontal(|ui| {
                                let b = ui.painter().layout_no_wrap(
                                    badge.to_string(),
                                    theme::bold(9.5),
                                    Color32::PLACEHOLDER,
                                );
                                let br = egui::Rect::from_center_size(
                                    ui.cursor().left_center()
                                        + egui::vec2(b.size().x / 2.0 + 5.0, 0.0),
                                    egui::vec2(b.size().x + 10.0, 16.0),
                                );
                                ui.allocate_rect(br, Sense::hover());
                                ui.painter().rect_filled(
                                    br,
                                    egui::CornerRadius::same(theme::radius_small() as u8),
                                    theme::tint(col, 40),
                                );
                                ui.painter().galley(
                                    egui::pos2(
                                        br.center().x - b.size().x / 2.0,
                                        br.center().y - b.size().y / 2.0,
                                    ),
                                    b,
                                    col,
                                );
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&f.title).size(theme::fs_px(12.0)).color(p.text));
                                    ui.label(RichText::new(&f.detail).size(theme::fs_px(11.0)).color(p.muted));
                                });
                            });
                        }
                    });
                // 执行计划网格
                if let Some(plan) = &state.plan {
                    if !plan.columns.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            theme::strong(ui_kit::t!("Execution Plan", "执行计划"), 12.0)
                                .color(p.text2),
                        );
                        egui::ScrollArea::vertical()
                            .id_salt("optimize-plan-grid")
                            .max_height((scr_h * 0.3).clamp(120.0, 240.0))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                // 冻结数经局部变量带出闭包后写回 OptimizeState
                                let mut plan_frozen = plan_frozen_out;
                                super::grid::result_rows(
                                    ui,
                                    "optimize-plan",
                                    &plan.columns,
                                    &plan.column_types,
                                    &plan.rows,
                                    &mut plan_frozen,
                                    None,
                                    None,
                                );
                                plan_frozen_out = plan_frozen;
                            });
                    }
                }
            }
            ui.horizontal(|ui| {
                let runnable = !state.running && !sql.is_empty();
                if theme::button(
                    ui,
                    if state.running {
                        ui_kit::t!("Analyzing…", "分析中…")
                    } else {
                        ui_kit::t!("Run Analysis", "运行分析")
                    },
                    if runnable {
                        theme::BtnKind::Primary
                    } else {
                        theme::BtnKind::Secondary
                    },
                )
                .clicked()
                    && runnable
                {
                    actions.push(TabAction::OptimizeQuery {
                        tab_id: tab_id.to_string(),
                    });
                }
                ui.label(
                    RichText::new(ui_kit::t!(
                        "Static rules don't execute; EXPLAIN only reads the plan",
                        "静态规则不执行;EXPLAIN 仅读取计划"
                    ))
                    .size(theme::fs_px(11.0))
                    .color(p.muted),
                );
            });
        });
    if modal.should_close() {
        close = true;
    }
    // 冻结列数写回 OptimizeState(闭包借用已结束)
    if let Some(o) = q.optimize.as_mut() {
        o.frozen = plan_frozen_out;
    }
    if close {
        q.optimize = None;
    }
    actions
}


/// 选中行注释切换:已注释的去 `-- `,未注释的加
fn toggle_comment(sql: &mut String, sel_a: usize, sel_b: usize) {
    let char_at = |s: &str, n: usize| s.char_indices().nth(n).map(|(i, _)| i).unwrap_or(s.len());
    let (byte_a, byte_b) = (char_at(sql, sel_a), char_at(sql, sel_b));
    let line_start = sql[..byte_a].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end = sql[byte_b..]
        .find('\n')
        .map(|i| byte_b + i)
        .unwrap_or(sql.len());
    let block = &sql[line_start..line_end];
    let all_commented = block
        .lines()
        .filter(|l| !l.trim().is_empty())
        .all(|l| l.trim_start().starts_with("--"));
    let mut out = String::with_capacity(sql.len() + 16);
    for line in block.lines() {
        if all_commented {
            // 去一层注释
            if let Some(rest) = line.strip_prefix("-- ") {
                out.push_str(rest);
            } else if let Some(rest) = line.strip_prefix("--") {
                out.push_str(rest);
            } else {
                out.push_str(line);
            }
        } else if line.trim().is_empty() {
            out.push_str(line);
        } else {
            out.push_str("-- ");
            out.push_str(line);
        }
        out.push('\n');
    }
    if !block.ends_with('\n') {
        // 最后一行无换行:上面 push 了多余的 \n,去掉
        if out.ends_with('\n') {
            out.pop();
        }
    }
    *sql = format!("{}{}{}", &sql[..line_start], out, &sql[line_end..]);
}

// ---------------------------------------------------------------- SQL 自动补全

const SQL_KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "GROUP BY",
    "ORDER BY",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "INSERT INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE FROM",
    "CREATE TABLE",
    "ALTER TABLE",
    "DROP TABLE",
    "JOIN",
    "LEFT JOIN",
    "RIGHT JOIN",
    "INNER JOIN",
    "ON",
    "AS",
    "AND",
    "OR",
    "NOT",
    "NULL",
    "IS NULL",
    "IS NOT NULL",
    "IN",
    "LIKE",
    "BETWEEN",
    "EXISTS",
    "DISTINCT",
    "UNION ALL",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "COUNT(*)",
    "SUM(",
    "AVG(",
    "MIN(",
    "MAX(",
    "PRIMARY KEY",
    "FOREIGN KEY",
    "REFERENCES",
    "DEFAULT",
    "AUTO_INCREMENT",
    "EXPLAIN",
    "SHOW TABLES",
    "SHOW DATABASES",
    "DESCRIBE",
    "WITH",
];

/// 从光标向前扫标识符词(字母数字_$ 与点,支持 表. / 库.表. 链)
fn current_word(chars: &[char], cursor: usize) -> (String, usize) {
    let cursor = cursor.min(chars.len());
    let mut start = cursor;
    while start > 0 {
        let c = chars[start - 1];
        if c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '.' {
            start -= 1;
        } else {
            break;
        }
    }
    (chars[start..cursor].iter().collect(), start)
}

/// 光标处的词与词起点(char 下标)。不把整篇 SQL collect 成 Vec<char>(万行长 SQL
/// 每帧 KB 级分配):定位光标的字节偏移仍要从头线性数一遍,但不分配、词本身只往回
/// 扫到词首。词字符集与 current_word 一致
fn current_word_at(sql: &str, cursor: usize) -> (String, usize) {
    let cursor_b = sql
        .char_indices()
        .nth(cursor)
        .map(|(b, _)| b)
        .unwrap_or(sql.len());
    let mut start_b = cursor_b;
    while start_b > 0 {
        let c = sql[..start_b].chars().next_back().unwrap();
        if c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '.' {
            start_b -= c.len_utf8();
        } else {
            break;
        }
    }
    (
        sql[start_b..cursor_b].to_string(),
        sql[..start_b].chars().count(),
    )
}

/// 大小写无关的前缀匹配,零分配(needle 须已小写;此前每个候选每帧
/// to_lowercase 一次,表名多时全是白扔的分配)
fn starts_with_ci(haystack: &str, needle_lower: &str) -> bool {
    let mut it = haystack.chars().flat_map(char::to_lowercase);
    for nc in needle_lower.chars() {
        match it.next() {
            Some(hc) if hc == nc => {}
            _ => return false,
        }
    }
    true
}

/// 候选:(显示文本, 类别)。类别 "…" = 不可插入的提示行
fn build_candidates(
    word: &str,
    forced: bool,
    ac_tables: &[String],
    ac_columns: &std::collections::HashMap<String, Vec<String>>,
) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = Vec::new();
    if let Some(dot) = word.rfind('.') {
        // 表.列 补全:取点前最后一段作表名,在已过滤的列缓存里找
        let typed = &word[dot + 1..];
        let prefix = &word[..dot];
        let table = prefix.rsplit('.').next().unwrap_or(prefix).trim();
        if table.is_empty() {
            return out;
        }
        let cols = ac_columns
            .iter()
            .find(|(k, _)| k.rsplit('|').next() == Some(table))
            .map(|(_, v)| v.clone());
        match cols {
            Some(cols) if !cols.is_empty() => {
                let tl = typed.to_lowercase();
                for c in &cols {
                    if starts_with_ci(c, &tl) {
                        out.push((c.clone(), "列"));
                    }
                }
            }
            _ => out.push((
                ui_kit::tf!("{table}.*  loading columns…", "{table}.*  列名加载中…"),
                "…",
            )),
        }
        return out;
    }
    let wl = word.to_lowercase();
    if word.chars().count() >= 2 || forced {
        for t in ac_tables {
            if starts_with_ci(t, &wl) {
                out.push((t.clone(), "表"));
            }
        }
        for k in SQL_KEYWORDS {
            if starts_with_ci(k, &wl)
                && !ac_tables.iter().any(|t| t.eq_ignore_ascii_case(k))
            {
                out.push((k.to_string(), "关键字"));
            }
        }
    }
    out
}

/// 插入起点:词内含点时只替换最后一个点之后的部分("users.id"→只换 "id" 段)
fn insert_start(word: &str, word_start: usize) -> usize {
    word.rfind('.')
        .map(|d| word_start + word[..d].chars().count() + 1)
        .unwrap_or(word_start)
}

/// 插入候选:按 char 下标替换 [word_start..cursor]
fn ac_insert(
    ctx: &egui::Context,
    te_id: egui::Id,
    q: &mut QueryTab,
    word_start: usize,
    cursor: usize,
    repl: &str,
) {
    let chars: Vec<char> = q.sql.chars().collect();
    let cursor = cursor.min(chars.len());
    let head: String = chars[..word_start].iter().collect();
    let tail: String = chars[cursor..].iter().collect();
    q.sql = format!("{head}{repl}{tail}");
    let new_pos = word_start + repl.chars().count();
    if let Some(mut st) = egui::TextEdit::load_state(ctx, te_id) {
        st.cursor
            .set_char_range(Some(egui::text_selection::CCursorRange::one(
                egui::text::CCursor::new(new_pos),
            )));
        egui::TextEdit::store_state(ctx, te_id, st);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_autocomplete(
    ui: &mut egui::Ui,
    te_resp: &egui::Response,
    te_id: egui::Id,
    tab_id: &str,
    q: &mut QueryTab,
    ac_tables: &[String],
    ac_columns: &std::collections::HashMap<String, Vec<String>>,
    ac_key: Option<egui::Key>,
    actions: &mut Vec<TabAction>,
) {
    let p = theme::c();
    let ctrl_space = ui.input(|i| i.key_pressed(egui::Key::Space) && i.modifiers.command);
    // 读光标(TextEdit 本帧已更新 state)
    let cursor = egui::TextEdit::load_state(ui.ctx(), te_id)
        .and_then(|s| s.cursor.char_range())
        .map(|r| r.primary.index)
        .unwrap_or(0);
    let (word, word_start) = current_word_at(&q.sql, cursor);

    // Ctrl+Space:切换强制展开
    if ctrl_space {
        match &mut q.ac {
            Some(a) => {
                a.forced = !a.forced;
                if !a.forced && word.chars().count() < 2 {
                    q.ac = None;
                }
            }
            None => {
                q.ac = Some(crate::app::AcState {
                    word: word.clone(),
                    selected: 0,
                    forced: true,
                });
            }
        }
    }

    let forced = q.ac.as_ref().map(|a| a.forced).unwrap_or(false);
    let cands = build_candidates(&word, forced, ac_tables, ac_columns);
    let insertable = |c: &(String, &'static str)| c.1 != "…";

    // 更新弹层状态(词变了重置选中;无候选时强制模式也不算开,避免吞按键)
    let open = (forced && !cands.is_empty())
        || (word.chars().count() >= 2 && cands.iter().any(insertable));
    if open {
        let reset =
            q.ac.as_ref()
                .map(|a| a.word != word || a.forced != forced)
                .unwrap_or(true);
        match &mut q.ac {
            Some(a) => {
                a.word = word.clone();
                a.forced = forced;
                if reset {
                    a.selected = 0;
                }
            }
            None => {
                q.ac = Some(crate::app::AcState {
                    word: word.clone(),
                    selected: 0,
                    forced,
                });
            }
        }
        let n = cands.iter().filter(|c| insertable(c)).count();
        let sel = q.ac.as_mut().unwrap();
        if sel.selected >= n {
            sel.selected = 0;
        }
    } else {
        q.ac = None;
    }

    // 表.列 缺缓存时请求懒加载
    if word.contains('.') && cands.iter().any(|c| c.1 == "…") {
        if let Some(dot) = word.rfind('.') {
            let table = word[..dot]
                .rsplit('.')
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            if !table.is_empty() {
                actions.push(TabAction::AcLoadColumns {
                    tab_id: tab_id.to_string(),
                    table,
                });
            }
        }
    }

    // 键盘操作
    if let (Some(key), Some(a)) = (ac_key, q.ac.as_mut()) {
        let n = cands.iter().filter(|c| insertable(c)).count();
        match key {
            egui::Key::ArrowDown => a.selected = (a.selected + 1) % n.max(1),
            egui::Key::ArrowUp => {
                a.selected = a.selected.saturating_sub(1).max(n.saturating_sub(1))
            }
            egui::Key::Escape => q.ac = None,
            egui::Key::Enter | egui::Key::Tab => {
                // 插入当前选中(按"可插入序号"映射回候选);
                // 带点词只替换最后一个点之后的部分,保留 "表."/"库.表." 前缀
                if let Some((idx, _)) = cands
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| insertable(c))
                    .nth(a.selected)
                {
                    let repl = cands[idx].0.clone();
                    let ws = insert_start(&word, word_start);
                    let cur = cursor;
                    q.ac = None;
                    ac_insert(ui.ctx(), te_id, q, ws, cur, &repl);
                } else {
                    q.ac = None;
                }
            }
            _ => {}
        }
    }

    // 渲染弹层
    if let Some(a) = &q.ac {
        let rows: Vec<&(String, &'static str)> = cands.iter().collect();
        if rows.is_empty() {
            return;
        }
        let pos = te_resp.rect.left_bottom() + egui::vec2(0.0, 4.0);
        let mut insert_idx: Option<usize> = None;
        let mut close = false;
        egui::Area::new(egui::Id::new(("ac-popup", tab_id)))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(p.elevated)
                    .stroke(egui::Stroke::new(1.0, p.border))
                    .corner_radius(egui::CornerRadius::same(theme::radius_card() as u8))
                    .inner_margin(egui::Margin::same(6))
                    .shadow(egui::Shadow {
                        offset: [0, 6],
                        blur: 18,
                        spread: 0,
                        color: egui::Color32::from_black_alpha(80),
                    })
                    .show(ui, |ui| {
                        ui.set_min_width(230.0);
                        ui.set_max_width(330.0);
                        egui::ScrollArea::vertical()
                            .max_height(232.0)
                            .auto_shrink([false, false])
                            .id_salt("ac-list")
                            .show(ui, |ui| {
                                let mut vi = 0usize;
                                for (ci, (label, kind)) in rows.iter().enumerate() {
                                    let selectable = kind != &"…";
                                    let selected = selectable && Some(vi) == Some(a.selected);
                                    let (rect, resp) = ui.allocate_exact_size(
                                        egui::vec2(ui.available_width(), 24.0),
                                        if selectable {
                                            Sense::click()
                                        } else {
                                            Sense::hover()
                                        },
                                    );
                                    if selected {
                                        ui.painter().rect_filled(
                                            rect,
                                            egui::CornerRadius::same(5),
                                            p.active_row,
                                        );
                                    } else if resp.hovered() {
                                        ui.painter().rect_filled(
                                            rect,
                                            egui::CornerRadius::same(5),
                                            p.row_hover,
                                        );
                                    }
                                    let color = if *kind == "表" {
                                        p.accent
                                    } else if *kind == "列" {
                                        p.green
                                    } else {
                                        p.text2
                                    };
                                    let g = icons::text_galley(
                                        ui.painter(),
                                        label.clone(),
                                        theme::mono(12.0),
                                        Color32::PLACEHOLDER,
                                        rect.width() - 52.0,
                                    );
                                    ui.painter().galley(
                                        egui::pos2(
                                            rect.left() + 10.0,
                                            rect.center().y - g.size().y / 2.0,
                                        ),
                                        g,
                                        color,
                                    );
                                    // 右缘类别(kind 同时是内部比较标记,保持中文;仅渲染时按语言转换)
                                    let kind_label = match *kind {
                                        "表" => ui_kit::t!("table", "表"),
                                        "列" => ui_kit::t!("column", "列"),
                                        "关键字" => ui_kit::t!("keyword", "关键字"),
                                        _ => *kind,
                                    };
                                    ui.painter().text(
                                        egui::pos2(rect.right() - 10.0, rect.center().y),
                                        egui::Align2::RIGHT_CENTER,
                                        kind_label,
                                        egui::FontId::proportional(theme::fs_px(10.0)),
                                        p.muted,
                                    );
                                    if selectable {
                                        if resp.clicked() {
                                            insert_idx = Some(ci);
                                        }
                                        vi += 1;
                                    }
                                }
                            });
                        ui.label(
                            RichText::new(ui_kit::t!(
                                "↑↓ Select · Tab/Enter Insert · Esc Close",
                                "↑↓ 选择 · Tab/Enter 插入 · Esc 关闭"
                            ))
                            .size(theme::fs_px(10.0))
                            .color(p.muted),
                        );
                    });
            });
        if let Some(ci) = insert_idx {
            let repl = rows[ci].0.clone();
            let ws = insert_start(&word, word_start);
            q.ac = None;
            ac_insert(ui.ctx(), te_id, q, ws, cursor, &repl);
        }
        let _ = close;
    }
}

#[cfg(test)]
mod ac_tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    /// 窗口扫描版与整篇 collect 版语义一致(词字符集/char 下标)
    #[test]
    fn current_word_at_matches_current_word() {
        for (sql, cur) in [
            ("SELECT * FROM us", 16),
            ("SELECT u.", 9),
            ("FROM shop.users.", 16),
            ("", 0),
            ("中文列名 x", 7), // 多字节:cursor 是 char 下标,扫描按 char 回退
        ] {
            let c = chars(sql);
            let cur = cur.min(c.len());
            assert_eq!(current_word_at(sql, cur), current_word(&c, cur), "sql={sql:?} cur={cur}");
        }
    }

    /// 大小写无关前缀:零分配版本与 to_lowercase().starts_with 等价
    #[test]
    fn starts_with_ci_matches_lowercase_compare() {
        // 契约:needle 须已小写(调用点传的是 word.to_lowercase())
        for (hay, needle) in [
            ("Users", "use"),
            ("USERS", "use"),
            ("users", "use"),
            ("用户表", "用户"),
            ("Users", "userx"),
            ("üser", "üs"),
        ] {
            assert_eq!(
                starts_with_ci(hay, needle),
                hay.to_lowercase().starts_with(needle),
                "hay={hay:?} needle={needle:?}"
            );
        }
        assert!(starts_with_ci("Users", ""), "空前缀恒真");
    }

    #[test]
    fn word_scan_basic_and_dotted() {
        let c = chars("SELECT * FROM us");
        assert_eq!(current_word(&c, c.len()), ("us".into(), 14));
        let c = chars("SELECT u.");
        assert_eq!(current_word(&c, c.len()), ("u.".into(), 7));
        // 库.表. 链
        let c = chars("FROM shop.users.");
        assert_eq!(current_word(&c, c.len()), ("shop.users.".into(), 5));
        // 空词
        let c = chars("SELECT ");
        assert_eq!(current_word(&c, c.len()), (String::new(), 7));
    }

    #[test]
    fn insert_start_keeps_dot_prefix() {
        // 无点词:整词替换
        assert_eq!(insert_start("us", 14), 14);
        // 带点:只替换最后一个点之后的段(保留 表./库.表. 前缀)
        assert_eq!(insert_start("users.id", 10), 10 + "users.".chars().count());
        assert_eq!(
            insert_start("shop.users.id", 5),
            5 + "shop.users.".chars().count()
        );
        // 词尾就是点:插入点 = 词尾
        assert_eq!(insert_start("users.", 10), 16);
    }

    #[test]
    fn candidates_tables_and_keywords() {
        let tables = vec!["users".to_string(), "user_logs".to_string()];
        let mut cols = std::collections::HashMap::new();
        cols.insert(
            "c1|db|users".to_string(),
            vec!["id".to_string(), "user_name".to_string()],
        );
        // 前缀 us → 两张表
        let c = build_candidates("us", false, &tables, &cols);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0], ("users".to_string(), "表"));
        // 前缀 US 大小写不敏感
        assert_eq!(build_candidates("US", false, &tables, &cols).len(), 2);
        // 词太短且未强制 → 空
        assert!(build_candidates("u", false, &tables, &cols).is_empty());
        // 强制空词 → 表+关键字
        let c = build_candidates("", true, &tables, &cols);
        assert!(c.iter().any(|(l, k)| l == "users" && *k == "表"));
        assert!(c.iter().any(|(l, k)| l == "SELECT" && *k == "关键字"));
        // 表.列
        let c = build_candidates("users.id", false, &tables, &cols);
        assert_eq!(c, vec![("id".to_string(), "列")]);
        // 列缓存缺失 → 加载中提示(不可插入)
        let c = build_candidates("orders.o", false, &tables, &cols);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].1, "…");
    }
}
