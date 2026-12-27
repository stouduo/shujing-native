//! 连接类型列表。控件、弹层两侧对齐，各列的图标、名称、选中标记分别对齐。
use super::{db_type_label, DB_TYPE_OPTS};
use crate::{icons, sidebar::paint_db_type_mark, theme};
use egui::{pos2, vec2, AboveOrBelow, Color32, FontId, Rect, Sense, Ui};
use shujing_core::DbType;

pub(super) fn show(ui: &mut Ui, selected: DbType) -> Option<DbType> {
    let id = egui::Id::new("conn-dbtype").with("popup");
    let mut trigger = theme::select_trigger(
        ui,
        id,
        Some(db_type_label(selected)),
        ui.available_width(),
        Some(&|painter, center| paint_db_type_mark(painter, selected, center, 16., None)),
    );
    if !ui.memory(|m| m.is_popup_open(id)) {
        return None;
    }

    // egui 会在控件宽度内留出弹层边距，不能再把内容区设成控件全宽。
    let margin = egui::Frame::popup(ui.style()).total_margin().sum();
    let width = trigger.rect.width() - margin.x;
    // 两侧图标和间距共约 60pt，给最长的 PostgreSQL 留足空间。
    let col_min = 60. + theme::fs_px(80.);
    let cols = ((width / col_min) as usize).clamp(1, 3);
    let row_h = theme::field_h() + 6.;
    let height = DB_TYPE_OPTS.len().div_ceil(cols) as f32 * row_h;
    let screen = ui.ctx().screen_rect();
    let below = screen.bottom() - trigger.rect.bottom();
    let above = trigger.rect.top() - screen.top();
    let gap = 4.;
    let (side, space, dy) = if below >= height + margin.y + gap || below >= above {
        (AboveOrBelow::Below, below, gap)
    } else {
        (AboveOrBelow::Above, above, -gap)
    };
    trigger.rect = trigger.rect.translate(vec2(0., dy));
    egui::popup::popup_above_or_below_widget(
        ui,
        id,
        &trigger,
        side,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            egui::ScrollArea::vertical()
                .max_height((space - margin.y - 2. * gap).max(row_h))
                .auto_shrink([false, true])
                .show(ui, |ui| options(ui, selected, cols, row_h, height))
                .inner
        },
    )
    .flatten()
}

fn options(ui: &mut Ui, selected: DbType, cols: usize, row_h: f32, height: f32) -> Option<DbType> {
    let p = theme::c();
    let (grid, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let col_w = grid.width() / cols as f32;
    let mut picked = None;
    for (index, &(ty, label)) in DB_TYPE_OPTS.iter().enumerate() {
        let x = grid.left() + (index % cols) as f32 * col_w;
        let y = grid.top() + (index / cols) as f32 * row_h;
        let cell = Rect::from_min_size(pos2(x, y), vec2(col_w, row_h));
        let resp = ui.interact(cell, ui.id().with(label), Sense::click());
        resp.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                true,
                ty == selected,
                label,
            )
        });
        if resp.clicked() {
            picked = Some(ty);
            ui.memory_mut(|m| m.close_popup());
        }
        if !ui.is_rect_visible(cell) {
            continue;
        }
        let painter = ui.painter();
        if resp.hovered() || resp.has_focus() {
            painter.rect_filled(cell.shrink(1.), theme::radius_small() as u8, p.hover);
        }
        let cy = cell.center().y;
        paint_db_type_mark(painter, ty, pos2(x + 15., cy), 16., None);
        let text = icons::text_galley(
            painter,
            label,
            FontId::proportional(theme::fs_px(13.)),
            Color32::PLACEHOLDER,
            col_w - 59.,
        );
        painter.galley(pos2(x + 31., cy - text.size().y / 2.), text, p.text);
        if ty == selected {
            icons::paint_icon(
                painter,
                &icons::CHECK,
                pos2(cell.right() - 15., cy),
                15.,
                p.accent,
            );
        }
    }
    picked
}
