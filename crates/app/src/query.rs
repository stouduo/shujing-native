//! 查询标签:SQL 编辑 + 执行 + 多结果集。
mod autocomplete;
mod gutter;
mod results;

use ui_kit::theme::RespTip;

use crate::app::QueryTab;
use crate::table_view::TabAction;
use crate::{icons, theme};
use egui::{Align, Color32, Layout, RichText, Sense};
use shujing_core::ConnInfo;

pub(crate) fn result_grid_id(tab_id: &str, index: usize) -> String {
    if index == 0 {
        format!("query-results-{tab_id}")
    } else {
        format!("query-results-{tab_id}-{index}")
    }
}

pub(crate) fn editor_id(tab_id: &str) -> egui::Id {
    egui::Id::new(format!("sql-editor-{tab_id}"))
}

pub fn draw_query_view(
    conns: &[ConnInfo],
    ctx: &egui::Context,
    tab_id: &str,
    q: &mut QueryTab,
    snippets: &[String],
    databases: &[String],
    show_db: bool,
    ac_tables: Option<&crate::app::DbObjects>,
    ac_columns: &std::collections::HashMap<crate::app::ColumnKey, Vec<String>>,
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
                // 主窗口最窄 1024pt，扣除可拖宽的侧栏后，查询页实际可能只剩 660pt。
                // 先收起按钮文字，再收窄下拉框；给执行/取消按钮保留固定位置。
                let compact = ui.available_width() < if ui_kit::i18n::is_english() { 940.0 } else { 830.0 };
                let has_db = show_db && !databases.is_empty();
                let conn_width = if compact && has_db { 124.0 } else { 180.0 };
                if !compact {
                    ui.label(RichText::new(ui_kit::t!("Connection", "连接")).size(theme::fs_aux()).color(p.muted));
                }
                let connections = conns.iter()
                    .filter(|c| c.db_type.has_query_surface())
                    .map(|c| (c.id.as_str(), c.name.as_str()));
                let selected = if q.conn_id.is_empty() {
                    ui_kit::t!("Select connection", "选择连接")
                } else {
                    &q.conn_id
                };
                if let Some(new_id) = theme::select_from(
                    ui, "query-conn-select", selected, connections, conn_width,
                ) {
                    if q.conn_id != new_id {
                        q.conn_id = new_id;
                        q.database = None;
                        q.ac = None;
                    }
                }
                if has_db {
                    if !compact {
                        ui.label(RichText::new(ui_kit::t!("DB", "库")).size(theme::fs_aux()).color(p.muted));
                    }
                    let selected = q.database.as_deref()
                        .unwrap_or(ui_kit::t!("(default db)", "(连接默认库)"));
                    if let Some(new_db) = theme::select_from(
                        ui, "query-db-select", selected,
                        databases.iter().map(|d| (d.as_str(), d.as_str())),
                        if compact { 112.0 } else { 150.0 },
                    ) {
                        q.database = Some(new_db);
                        q.ac = None;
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
                    if !compact {
                        ui.label(RichText::new(ui_kit::t!("Limit", "上限")).size(theme::fs_aux()).color(p.muted));
                    }
                    if let Some(v) = theme::select(ui, "query-limit-select", &cur_lim, &lim_opts, 92.0) {
                        if let Ok(n) = v.parse::<usize>() {
                            q.max_rows = n;
                        }
                    }
                }
                let icons_only = ui.available_width() < if ui_kit::i18n::is_english() { 620.0 } else { 510.0 };
                let label = |text: &'static str| if icons_only { "" } else { text };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if q.running {
                        if theme::button(ui, ui_kit::t!("Cancel", "取消"), theme::BtnKind::Secondary).clicked() {
                            actions.push(TabAction::CancelQuery { tab_id: tab_id.to_owned() });
                        }
                        ui.add(egui::Spinner::new().size(theme::fs_px(11.0)).color(p.muted));
                    } else {
                        let runnable = !q.sql.trim().is_empty() && !q.conn_id.is_empty();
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
                        label(ui_kit::t!("Export", "导出")),
                        ui_kit::t!("Export", "导出"),
                        |ui| {
                            ui.set_min_width(180.0);
                            use crate::export::Format;
                            for (title, format) in [
                                (ui_kit::t!("Export CSV", "导出 CSV"), Format::Csv),
                                (ui_kit::t!("Export Excel", "导出 Excel"), Format::Xlsx),
                                (ui_kit::t!("Export Parquet", "导出 Parquet"), Format::Parquet),
                                (ui_kit::t!("Export JSON", "导出 JSON"), Format::Json),
                            ] {
                                if theme::menu_item_ex(ui, title, false, false, has_grid).clicked() {
                                    actions.push(TabAction::ExportFile {
                                        tab_id: tab_id.to_owned(),
                                        format,
                                    });
                                    ui.close_menu();
                                }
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
                        label(ui_kit::t!("More", "更多")),
                        ui_kit::t!("More", "更多"),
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
                            label(ui_kit::t!("Format", "格式化")),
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
                        label(ui_kit::t!("Snippets", "片段")),
                        ui_kit::t!("Snippets", "片段"),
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
                    let history = &q.history;
                    let _ = theme::tool_menu(
                        ui,
                        Some(&crate::icons::HISTORY),
                        label(ui_kit::t!("History", "历史")),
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
            // 多行报错不再挤压工具栏。预览始终单行，悬停看全文，点击复制。
            if let Some(err) = &q.error {
                let preview = err.lines().next().unwrap_or_default();
                let resp = ui.add(
                    egui::Label::new(RichText::new(preview).color(p.red).size(theme::fs_px(12.0)))
                        .truncate().sense(Sense::click()),
                );
                if resp.clicked() {
                    ctx.copy_text(err.clone());
                }
                resp.tip(ui_kit::tf!("{err}\nClick to copy", "{err}\n点击复制完整错误"));
            }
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
                    .map(|(_, v)| v.as_slice())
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
                        if resp.hovered() {
                            let tip = findings.iter().map(ft).collect::<Vec<_>>().join("\n");
                            resp.tip(tip);
                        }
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
                            let te_id = editor_id(tab_id);
                            let editor_focused = !is_redis && !modal_open
                                && ui.ctx().memory(|m| m.has_focus(te_id));
                            let mut ac_key = None;
                            if editor_focused && ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::CTRL, egui::Key::Space)
                                    || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Space)
                            }) {
                                ac_key = Some(egui::Key::Space);
                            } else if editor_focused && q.ac.is_some() {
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
                            let editor = egui::TextEdit::multiline(&mut q.sql)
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
                                    .layouter(&mut layouter)
                                    .show(ui);
                            if !is_redis && !modal_open {
                                autocomplete::draw_autocomplete(
                                    ui,
                                    &editor,
                                    tab_id,
                                    q,
                                    ac_tables,
                                    ac_columns,
                                    ac_db,
                                    ac_key,
                                    &mut actions,
                                );
                            }
                            editor
                        });
                gutter::draw(ui, content_rect, &sa.inner);
            });

// ⌘/:选中行注释切换(弹窗打开时不响应,防穿透后台执行)
            if !is_redis
                && !modal_open
                && ui.input(|i| i.key_pressed(egui::Key::Slash) && i.modifiers.command)
            {
                if let Some(state) =
                    egui::TextEdit::load_state(ui.ctx(), editor_id(tab_id))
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
                        editor_id(tab_id),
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

            results::draw(ui, conns, tab_id, q, &mut actions);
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
