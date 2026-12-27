//! 查询结果切换、选区操作与回写。多结果集的坐标及待保存改动只属于各自的结果集。
use crate::app::QueryTab;
use crate::table_view::TabAction;
use crate::{grid, icons, theme};
use egui::{Align, Layout, RichText, Ui};
use shujing_core::ConnInfo;
use ui_kit::theme::RespTip;

fn switcher(ui: &mut Ui, q: &QueryTab) -> Option<usize> {
    let count = q.results.len();
    if count <= 1 {
        return None;
    }
    let p = theme::c();
    let mut go = None;
    let dirty = (!q.q_changes.is_empty()).then_some(q.q_changes_set);
    let title = |i: usize| {
        let mut name = ui_kit::tf!("Result {}", "结果 {}", i + 1);
        if dirty == Some(i) {
            name.push_str(" •");
        }
        name
    };
    if count <= 4 && ui.available_width() >= 450.0 + count as f32 * 90.0 {
        for i in 0..count {
            let active = i == q.active_set;
            let color = if dirty == Some(i) {
                p.orange
            } else if active {
                p.accent
            } else {
                p.text2
            };
            let button = egui::Button::new(
                RichText::new(title(i))
                    .size(theme::fs_px(12.0))
                    .color(color),
            )
            .fill(if active {
                theme::tint(p.accent, 38)
            } else {
                egui::Color32::TRANSPARENT
            })
            .stroke(egui::Stroke::NONE)
            .corner_radius(egui::CornerRadius::same(theme::radius_ctrl() as u8))
            .min_size(egui::vec2(0.0, 24.0));
            if ui.add(button).clicked() {
                go = Some(i);
            }
        }
    } else {
        let label = format!("{} / {count}", title(q.active_set));
        theme::tool_menu(
            ui,
            None,
            &label,
            ui_kit::t!("Switch result set", "切换结果集"),
            |ui| {
                ui.set_min_width(160.0);
                egui::ScrollArea::vertical().max_height(280.0).show_rows(
                    ui,
                    26.0,
                    count,
                    |ui, range| {
                        for i in range {
                            if ui
                                .add_sized(
                                    [ui.available_width(), 26.0],
                                    egui::Button::new(title(i)).selected(i == q.active_set),
                                )
                                .clicked()
                            {
                                go = Some(i);
                                ui.close_menu();
                            }
                        }
                    },
                );
            },
        );
    }
    theme::vsep(ui);
    go.filter(|&i| i != q.active_set)
}

fn summary(ui: &mut Ui, id: &str, q: &QueryTab, editable: bool) {
    let p = theme::c();
    let r = &q.results[q.active_set];
    let label = |s: String, color| RichText::new(s).size(theme::fs_px(12.0)).color(color);
    if r.columns.is_empty() {
        ui.label(label(
            ui_kit::tf!("OK · {} rows affected", "执行成功 · 影响 {} 行", r.affected),
            p.green,
        ));
        return;
    }
    let count = icons::thousands(r.rows.len() as u64);
    ui.label(label(ui_kit::tf!("{count} rows", "{count} 行"), p.text));
    ui.label(label(
        ui_kit::tf!("{} cols", "{} 列", r.columns.len()),
        p.text2,
    ));
    if r.truncated {
        ui.label(label(ui_kit::t!("Truncated", "已截断").into(), p.orange))
            .tip(ui_kit::t!(
            "Only part of the result is loaded. Increase the row limit and run again to see more.",
            "只加载了部分结果。可调高行数上限后重新运行。"
        ));
    }
    theme::vsep(ui);
    ui.label(label(format!("{} ms", r.elapsed_ms), p.text2));
    let selection = grid::selection(ui.ctx(), id, (r.rows.len(), r.columns.len()));
    let lineage = q.result_lineage.as_deref().filter(|cols| !cols.is_empty());
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        super::bars::selector(ui, id, r, editable && !q.q_changes.is_empty());
        if let Some(((r1, c1), (r2, c2))) = selection {
            if theme::tool_button(
                ui,
                Some(&icons::COPY),
                "",
                ui_kit::t!("Copy selected cells with headers", "复制所选内容和列名"),
            ) {
                grid::copy_with_headers(ui.ctx(), id, r, editable.then_some(&q.q_changes));
            }
            let picked = if r1 == r2 && c1 == c2 {
                let col = grid::natural_column(ui.ctx(), id, &r.columns, c1);
                format!("R{} · {}", r1 + 1, icons::clip(&r.columns[col], 64))
            } else {
                let (height, width) = (r2 - r1 + 1, c2 - c1 + 1);
                let n = icons::thousands(height.saturating_mul(width) as u64);
                ui_kit::tf!(
                    "{height} × {width} · {n} cells",
                    "{height} × {width} · {n} 格"
                )
            };
            ui.add(egui::Label::new(label(picked, p.accent)).truncate())
                .tip(ui_kit::t!(
                    "⌘C copies the selection without headers",
                    "⌘C 复制选区，不含列名"
                ));
        }
        if let Some(cols) = lineage {
            if ui.available_width() >= 94.0 {
                let title = ui_kit::tf!("Lineage · {}", "字段来源 · {}", cols.len());
                // 只在气泡打开时拼接详情，避免大结果集每帧遍历全部字段。
                ui.add(egui::Label::new(label(title, p.muted)).truncate())
                    .on_hover_ui(|ui| {
                        for col in cols {
                            ui.label(format!("{} ← {}", col.output, col.source));
                        }
                    });
            }
        }
    });
}

pub(super) fn draw(
    ui: &mut Ui,
    conns: &[ConnInfo],
    tab_id: &str,
    q: &mut QueryTab,
    actions: &mut Vec<TabAction>,
) {
    q.active_set = q.active_set.min(q.results.len() - 1);
    let active = q.active_set;
    let r = &q.results[active];
    let source = q.result_conn_id.as_deref().unwrap_or(&q.conn_id);
    let read_only = conns.iter().any(|c| c.id == source && c.read_only);
    let editable = !read_only
        && q.result_table.is_some()
        && q.pk_checked
        && !q.result_pk.is_empty()
        && q.result_pk.iter().all(|p| r.columns.contains(p))
        && (q.q_changes.is_empty() || q.q_changes_set == active);
    let grid_id = super::result_grid_id(tab_id, active);
    // 单行保留固定高度。选区出现和消失时，表头和鼠标下方的行不移动。
    let go = ui
        .allocate_ui_with_layout(
            egui::vec2(ui.available_width(), theme::TOOL_H),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_space(10.);
                if q.results.len() == 1 && ui.available_width() > 680. {
                    ui.label(
                        theme::strong(ui_kit::t!("Results", "查询结果"), 13.)
                            .color(theme::c().text),
                    );
                    theme::vsep(ui);
                }
                let go = switcher(ui, q);
                summary(ui, &grid_id, q, editable);
                go
            },
        )
        .inner;
    ui.add_space(4.0);
    if !r.columns.is_empty() {
        let focus = Some(super::editor_id(tab_id));
        if editable {
            if !q.q_changes.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(ui_kit::tf!(
                            "{} unsaved changes",
                            "{} 处修改未保存",
                            q.q_changes.len()
                        ))
                        .size(theme::fs_px(11.5))
                        .color(theme::c().orange),
                    );
                    if theme::button(
                        ui,
                        ui_kit::t!("Commit Changes ⌘S", "保存修改 ⌘S"),
                        theme::BtnKind::Primary,
                    )
                    .clicked()
                    {
                        actions.push(TabAction::SaveQueryChanges {
                            tab_id: tab_id.to_string(),
                        });
                    }
                    if theme::button(ui, ui_kit::t!("Discard", "放弃"), theme::BtnKind::Secondary)
                        .clicked()
                    {
                        q.q_changes.clear();
                        q.q_editing = None;
                    }
                });
                ui.add_space(4.0);
            }
            let (start, mut commits) = grid::result_rows_editable(
                ui,
                &grid_id,
                &r.columns,
                &r.column_types,
                &r.rows,
                &q.q_changes,
                &mut q.q_editing,
                &mut q.q_draft,
                &mut q.q_frozen,
                focus,
                Some(&q.col_comments),
            );
            if let Some((ri, ci, old)) = start {
                q.q_editing = Some((ri, ci));
                q.q_draft = old;
            }
            // 点击切换器时，TextEdit 可能仍持焦。只暂存当前输入格，不能带到下一结果集。
            if go.is_some() {
                if let Some((row, visible)) = q.q_editing.take() {
                    let col = grid::natural_column(ui.ctx(), &grid_id, &r.columns, visible);
                    commits.push((row, col, std::mem::take(&mut q.q_draft)));
                }
            }
            for (ri, ci, val) in commits {
                let Some(col) = r.columns.get(ci) else {
                    continue;
                };
                if ri < r.rows.len() && ci < r.rows.row_len(ri) {
                    q.q_changes.edit_query(
                        ri,
                        col,
                        r.rows.cell(ri, ci),
                        (!val.is_empty()).then_some(val),
                    );
                }
            }
            if !q.q_changes.is_empty() {
                q.q_changes_set = active;
            }
        } else {
            grid::result_rows(
                ui,
                &grid_id,
                &r.columns,
                &r.column_types,
                &r.rows,
                &mut q.q_frozen,
                focus,
                Some(&q.col_comments),
            );
        }
    }
    // 旧网格失焦可能在本帧提交草稿，先把改动记在原结果集，最后才切换。
    if let Some(next) = go {
        if q.q_editing.is_none() {
            q.active_set = next;
            if q.q_changes.is_empty() {
                q.q_changes_set = next;
            }
            ui.ctx().request_repaint();
        }
    }
}
