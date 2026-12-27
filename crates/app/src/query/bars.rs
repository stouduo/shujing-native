//! 查询结果的可选数据条。按自然列号保存选择，换结果或编辑后清除。
//! 只在选中列时求一次最大绝对值，绘制成本随可见单元格数量变化。
use crate::{grid, icons, theme};
use egui::{Id, Ui};
use shujing_core::{ExecResult, RowStore};
use std::sync::{Arc, Weak};

#[derive(Clone)]
struct Scale {
    source: Weak<RowStore>,
    column: usize,
    max_abs: f64,
}

fn number(value: &str) -> Option<f64> {
    value.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

fn scale(r: &ExecResult, col: usize) -> Scale {
    let max_abs = (0..r.rows.len())
        .filter_map(|i| number(r.rows.cell(i, col)?))
        .fold(0_f64, |max, n| max.max(n.abs()));
    Scale {
        source: Arc::downgrade(&r.rows),
        column: col,
        max_abs,
    }
}

fn key(id: &str) -> Id {
    Id::new(("bar-column", id))
}
pub(super) fn selector(ui: &mut Ui, id: &str, r: &ExecResult, dirty: bool) {
    let key = key(id);
    let state = ui.data(|d| d.get_temp::<Scale>(key));
    let mut selected = None;
    if let Some(s) = state {
        if dirty || !s.source.ptr_eq(&Arc::downgrade(&r.rows)) {
            ui.data_mut(|d| d.remove::<Scale>(key));
        } else {
            selected = Some(s.column);
        }
    }
    if dirty || r.rows.is_empty() || ui.available_width() < 176. {
        return;
    }
    let label = ui_kit::t!("Data bars", "数据条");
    let title = if ui.available_width() < 300. {
        ""
    } else {
        label
    };
    theme::tool_menu(ui, Some(&icons::ROWS), title, label, |ui| {
        ui.set_min_width(188.);
        if theme::menu_item_ex(
            ui,
            ui_kit::t!("Off", "关闭"),
            selected.is_none(),
            false,
            true,
        )
        .clicked()
        {
            ui.data_mut(|d| d.remove::<Scale>(key));
        }
        ui.separator();
        let numeric =
            theme::numeric_flags(&r.columns, &r.column_types, &grid::Cells(r.rows.as_ref()));
        if !numeric.iter().any(|v| *v) {
            ui.weak(ui_kit::t!("No numeric columns", "没有数值列"));
            return;
        }
        ui.weak(ui_kit::t!(
            "Absolute values · loaded rows",
            "按已加载行的绝对值比较"
        ));
        egui::ScrollArea::vertical()
            .max_height(220.)
            .show(ui, |ui| {
                for (col, name) in r.columns.iter().enumerate().filter(|(i, _)| numeric[*i]) {
                    if theme::menu_item_ex(
                        ui,
                        &icons::clip(name, 32),
                        selected == Some(col),
                        false,
                        true,
                    )
                    .clicked()
                    {
                        let new = scale(r, col);
                        ui.data_mut(|d| d.insert_temp(key, new));
                    }
                }
            });
    });
}

pub(crate) fn current(ui: &Ui, id: &str) -> Option<(usize, f64)> {
    ui.data(|d| d.get_temp::<Scale>(key(id)))
        .map(|s| (s.column, s.max_abs))
}
pub(crate) fn paint(
    painter: &egui::Painter,
    r: egui::Rect,
    bar: Option<(usize, f64)>,
    column: usize,
    v: Option<&str>,
) {
    let Some((col, max)) = bar else { return };
    if col != column || max <= 0. {
        return;
    }
    let Some((value, n)) = v.and_then(|v| number(v).map(|n| (v, n))) else {
        return;
    };
    let p = theme::c();
    let width = r.width() - 128.;
    if width > 28. && value.len() <= 12 {
        let mut track = egui::Rect::from_min_size(
            egui::pos2(r.left() + 12., r.center().y - 3.),
            egui::vec2(width, 6.),
        );
        painter.rect_filled(track, 3, p.row_line);
        track.set_width(width * (n.abs() / max).min(1.) as f32);
        painter.rect_filled(track, 3, theme::mix(p.accent, p.bg, 0.23));
    } else {
        // 窄列的条贴在底边，不遮挡数值。
        let mut track = r.shrink2(egui::vec2(8., 3.));
        track.set_top(track.bottom() - 2.);
        track.set_width(track.width() * (n.abs() / max).min(1.) as f32);
        painter.rect_filled(track, 1, p.accent);
    }
}
