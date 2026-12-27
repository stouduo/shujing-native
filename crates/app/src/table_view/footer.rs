//! 数据表底栏。先从右边排分页和可交互状态，再用剩余宽度显示路径与查询信息。
use super::TabAction;
use crate::app::TableTab;
use crate::grid::norm_range;
use crate::{icons, theme};
use egui::{Align, Color32, FontId, Layout, Sense, Ui};
use shujing_core::ConnInfo;
use ui_kit::theme::RespTip;

pub(super) fn draw(
    ctx: &egui::Context,
    tab_id: &str,
    tab: &TableTab,
    conns: &[ConnInfo],
    actions: &mut Vec<TabAction>,
) {
    egui::TopBottomPanel::bottom("table_pager")
        .show_separator_line(false)
        .exact_height(theme::footer_h())
        .frame(
            egui::Frame::new()
                .fill(theme::c().header)
                .inner_margin(egui::Margin {
                    left: 14,
                    right: 12,
                    top: 0,
                    bottom: 0,
                }),
        )
        .show(ctx, |ui| {
            theme::hairline_top(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                pager(ui, tab_id, tab, actions);
                theme::vsep(ui);
                if status(ui, tab) {
                    actions.push(TabAction::ApplyTableFilter {
                        tab_id: tab_id.into(),
                        filter: None,
                    });
                }
                let left = ui.available_rect_before_wrap();
                if left.width() > 12.0 {
                    let mut summary = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("table-summary")
                            .max_rect(left)
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    summary.shrink_clip_rect(left);
                    describe(&mut summary, tab, conns);
                }
            });
        });
}

/// 在固定像素宽度内排一行文字，保留辅助功能名称。长 SQL 只为可见前缀排版。
fn text(ui: &mut Ui, label: &str, color: Color32, max: f32, font: FontId) -> egui::Response {
    let g = icons::text_galley(
        ui.painter(),
        icons::clip(label, 128),
        font,
        color,
        max.min(ui.available_width()),
    );
    let (rect, resp) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(rect.min, g, color);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label));
    resp
}

fn font() -> FontId {
    FontId::proportional(theme::fs_px(11.5))
}

fn describe(ui: &mut Ui, tab: &TableTab, conns: &[ConnInfo]) {
    let p = theme::c();
    let width = ui.available_width();
    let db = tab.database.as_deref().filter(|d| !d.is_empty());
    let conn = conns
        .iter()
        .find(|c| c.id == tab.conn_id)
        .map(|c| c.name.as_str());
    let total = match tab.total {
        Some(n) => ui_kit::tf!("{} rows", "共 {} 行", icons::thousands(n)),
        None => ui_kit::t!("Unknown rows", "行数未知").to_string(),
    };
    let shown_cols = if tab.hidden_cols.is_empty() {
        tab.columns.len()
    } else {
        tab.columns
            .iter()
            .filter(|c| !tab.hidden_cols.contains(c))
            .count()
    };
    let cols = ui_kit::tf!("{shown_cols} cols", "{shown_cols} 列");
    let time = tab.last_elapsed_ms.map(|ms| format!("{ms} ms"));
    ui.spacing_mut().item_spacing.x = 6.0;
    if tab.loading {
        ui.add(egui::Spinner::new().size(11.0).color(p.muted));
    }
    if let Some(err) = &tab.error {
        text(ui, err, p.red, ui.available_width(), font()).tip(err);
        return;
    }
    // 窄窗口保留表名和总行数，路径、列数、耗时、SQL 始终可以悬停查看。
    if width >= 570.0 {
        if let Some(name) = conn {
            text(ui, name, p.muted, 104.0, font()).tip(name);
            text(ui, "/", p.muted, 8.0, font());
        }
    }
    if width >= 340.0 {
        if let Some(name) = db {
            text(ui, name, p.muted, 92.0, font()).tip(name);
            text(ui, "›", p.muted, 8.0, font());
        }
    }
    let reserve = if ui.available_width() >= 150.0 {
        102.0
    } else {
        0.0
    };
    let name_width = (ui.available_width() - reserve).min(215.0);
    let table = text(ui, &tab.table, p.text, name_width, font());
    if table.hovered() {
        let path = [conn, db, Some(&tab.table)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" › ");
        let mut details = format!("{path}\n{total} · {cols}");
        if let Some(ms) = &time {
            details.push_str(&format!(" · {ms}"));
        }
        if !tab.load_sql.is_empty() {
            details.push('\n');
            details.push_str(&tab.load_sql);
        }
        table.tip(details);
    }
    if ui.available_width() > 76.0 {
        theme::vsep(ui);
        text(ui, &total, p.text2, 140.0, font()).tip(&total);
    }
    if ui.available_width() > 68.0 {
        text(ui, &cols, p.text2, 68.0, font()).tip(&cols);
    }
    if let Some(time) = time.filter(|_| ui.available_width() > 80.0) {
        theme::vsep(ui);
        text(ui, &time, p.text2, 84.0, font()).tip(&time);
    }
    if !tab.load_sql.is_empty() && ui.available_width() > 130.0 {
        theme::vsep(ui);
        text(
            ui,
            &tab.load_sql,
            p.muted,
            ui.available_width(),
            theme::mono(11.0),
        )
        .tip(&tab.load_sql);
    }
}

fn status(ui: &mut Ui, tab: &TableTab) -> bool {
    let p = theme::c();
    let selection = if let Some(range) = tab.sel_range {
        let ((r1, c1), (r2, c2)) = norm_range(range);
        (r2 > r1 || c2 > c1).then(|| {
            (
                ui_kit::tf!("Selected {}×{}", "已选 {}×{}", r2 - r1 + 1, c2 - c1 + 1),
                ui_kit::t!(
                    "Type and press Enter to fill · ⌘C copy · ⌘V paste · Delete for NULL",
                    "输入值回车填充 · ⌘C 复制 · ⌘V 粘贴 · Delete 置 NULL"
                ),
            )
        })
    } else {
        (tab.multi_sel.len() > 1).then(|| {
            (
                ui_kit::tf!("Selected {} rows", "已选 {} 行", tab.multi_sel.len()),
                ui_kit::t!(
                    "⌘C copy · right-click a row for batch delete",
                    "⌘C 复制 · 行右键批量删除"
                ),
            )
        })
    };
    if let Some((msg, tip)) = selection {
        let width = (ui.available_width() * 0.26).min(138.0);
        let resp = text(ui, &msg, p.accent, width, font());
        if resp.hovered() {
            resp.tip(format!("{msg}\n{tip}"));
        }
    }
    if !tab.changes.is_empty() {
        if ui.available_width() > 200.0 {
            theme::vsep(ui);
        }
        let msg = ui_kit::tf!("{} unsaved", "{} 处未保存", tab.changes.len());
        text(
            ui,
            &msg,
            p.green,
            (ui.available_width() * 0.32).min(138.0),
            font(),
        )
        .tip(&msg);
    }
    let Some(filter) = &tab.active_filter else {
        return false;
    };
    let label = ui_kit::t!("Clear Filter", "清除筛选");
    let max = (ui.available_width() - 176.0).clamp(22.0, 164.0);
    let g = icons::text_galley(ui.painter(), icons::clip(filter, 80), font(), p.accent, max);
    let width = g.size().x + 43.0;
    ui.add_space(4.0);
    let (r, resp) = ui.allocate_exact_size(egui::vec2(width, 21.0), Sense::hover());
    ui.painter().rect_filled(r, 5.0, p.active_row);
    icons::funnel_glyph(
        ui.painter(),
        egui::pos2(r.left() + 11.0, r.center().y),
        p.accent,
    );
    ui.painter().galley(
        egui::pos2(r.left() + 21.0, r.center().y - g.size().y * 0.5),
        g,
        p.accent,
    );
    let x = egui::pos2(r.right() - 10.0, r.center().y);
    let close = ui.interact(
        egui::Rect::from_center_size(x, egui::Vec2::splat(20.0)),
        resp.id.with("clear"),
        Sense::click(),
    );
    close.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    icons::paint_close(
        ui.painter(),
        x,
        3.2,
        if close.hovered() { p.text } else { p.accent },
    );
    if !close.hovered() {
        resp.tip(filter);
    }
    ui.add_space(4.0);
    close.tip(label).clicked()
}

fn pager(ui: &mut Ui, tab_id: &str, tab: &TableTab, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    let total_pages = tab
        .total
        .map(|t| (t.div_ceil(tab.page_size as u64) as usize).max(1));
    let at_first = tab.page <= 1;
    let at_last = match total_pages {
        Some(n) => tab.page >= n,
        None => tab.rows.len() < tab.page_size,
    };
    let next = icons::chevron(ui, false, if at_last { p.muted } else { p.text2 });
    next.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            !at_last,
            ui_kit::t!("Next page", "下一页"),
        )
    });
    if !at_last && next.clicked() {
        actions.push(TabAction::SetPage {
            tab_id: tab_id.into(),
            page: tab.page + 1,
        });
    }
    // 页码可编辑:大表几百页,只有前后翻页不够用(点入/回车跳到第 N 页)
    let page_edit_id = egui::Id::new(("page-jump", tab_id));
    let mut editing_page = ui
        .memory(|m| m.data.get_temp::<(bool, String)>(page_edit_id))
        .unwrap_or((false, String::new()));
    let (editing, page_draft) = (&mut editing_page.0, &mut editing_page.1);
    let label = match total_pages {
        Some(n) => format!("{} / {n}", tab.page),
        None => format!("{}", tab.page),
    };
    if *editing {
        // 带边框的输入框夹在箭头按钮的 4px 节奏里视觉贴死:前后各垫 4px
        ui.add_space(4.0);
        let resp = ui.add_sized(
            egui::vec2(56.0, 20.0),
            egui::TextEdit::singleline(page_draft).font(theme::mono(11.5)),
        );
        ui.add_space(4.0);
        resp.request_focus();
        let commit = resp.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter));
        let cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if commit || cancel {
            if !cancel && commit && !page_draft.trim().is_empty() {
                if let Ok(n) = page_draft.trim().parse::<usize>() {
                    if n >= 1 {
                        let target = match total_pages {
                            Some(total) => n.min(total),
                            None => n,
                        };
                        if target != tab.page {
                            actions.push(TabAction::SetPage {
                                tab_id: tab_id.into(),
                                page: target,
                            });
                        }
                    }
                }
            }
            *editing = false;
            page_draft.clear();
        }
    } else {
        let (lrect, lresp) = ui.allocate_exact_size(egui::vec2(64.0, 20.0), egui::Sense::click());
        ui.painter().rect_filled(
            lrect,
            egui::CornerRadius::same(theme::radius_small() as u8),
            if lresp.hovered() {
                p.input_bg
            } else {
                egui::Color32::TRANSPARENT
            },
        );
        let g = icons::text_galley(
            ui.painter(),
            &label,
            FontId::proportional(theme::fs_px(12.0)),
            if lresp.hovered() { p.text } else { p.text2 },
            lrect.width(),
        );
        ui.painter()
            .galley(lrect.center() - g.size() * 0.5, g, p.text2);
        lresp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, total_pages.is_some(), &label)
        });
        if total_pages.is_some() && lresp.hovered() {
            lresp
                .clone()
                .on_hover_cursor(egui::CursorIcon::Text)
                .tip(ui_kit::tf!(
                    "{label} · Click to jump to a page",
                    "{label} · 点击输入页码跳转"
                ));
        }
        if lresp.clicked() && total_pages.is_some() {
            *editing = true;
            page_draft.clear();
        }
    }
    ui.memory_mut(|m| m.data.insert_temp(page_edit_id, editing_page));
    let prev = icons::chevron(ui, true, if at_first { p.muted } else { p.text2 });
    prev.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            !at_first,
            ui_kit::t!("Previous page", "上一页"),
        )
    });
    if !at_first && prev.clicked() {
        actions.push(TabAction::SetPage {
            tab_id: tab_id.into(),
            page: tab.page.saturating_sub(1),
        });
    }
    // 每页行数(DBX 式"100 行/页 ▾")
    theme::vsep(ui);
    let size_opts = [50usize, 100, 200, 500];
    let size_label = ui_kit::tf!("{} rows / page", "{} 行/页", tab.page_size);
    let _ = theme::tool_menu(ui, None, &size_label, "", |ui| {
        ui.set_min_width(90.0);
        for n in size_opts {
            let label = ui_kit::tf!("{n} rows", "{n} 行");
            if theme::menu_item_ex(ui, &label, tab.page_size == n, false, true).clicked() {
                if tab.page_size != n {
                    actions.push(TabAction::SetPageSize {
                        tab_id: tab_id.into(),
                        size: n,
                    });
                }
                ui.close_menu();
            }
        }
    });
}
