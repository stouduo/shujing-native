//! 用编辑器实际排版定位逻辑行号。折行只在第一段标号，末尾换行保留空行。
use crate::theme;
use egui::{text_edit::TextEditOutput, Rect, Ui};
use std::sync::{Arc, Weak};

fn starts(galley: &egui::Galley) -> Vec<usize> {
    (0..galley.rows.len())
        .filter(|&i| i == 0 || galley.rows[i - 1].ends_with_newline)
        .collect()
}

pub(super) fn draw(ui: &Ui, area: Rect, editor: &TextEditOutput) {
    type LineMaps = egui::cache::FramePublisher<egui::Id, (Weak<egui::Galley>, Arc<Vec<usize>>)>;
    let galley = &editor.galley;
    let id = editor.response.id;
    let weak = Arc::downgrade(galley);
    let cached = ui.memory_mut(|m| m.caches.cache::<LineMaps>().get(&id).cloned());
    let lines = match cached {
        Some((old, lines)) if old.ptr_eq(&weak) => lines,
        _ => Arc::new(starts(galley)),
    };
    ui.memory_mut(|m| m.caches.cache::<LineMaps>().set(id, (weak, lines.clone())));

    let colors = theme::c();
    let gutter = Rect::from_min_max(
        egui::pos2(area.left() - 44.0, area.top()),
        egui::pos2(area.left(), area.bottom()),
    );
    let painter = ui.painter().with_clip_rect(gutter);
    let x = area.left() - 10.0;
    painter.line_segment(
        [egui::pos2(x, area.top()), egui::pos2(x, area.bottom())],
        egui::Stroke::new(1.0, colors.border),
    );
    let active = editor
        .cursor_range
        .as_ref()
        .filter(|_| editor.response.has_focus())
        .map(|range| range.primary.pcursor.paragraph);
    let top = editor.galley_pos.y;
    let first = lines.partition_point(|&row| top + galley.rows[row].rect.bottom() < area.top());
    for (index, &row) in lines.iter().enumerate().skip(first) {
        let rect = galley.rows[row].rect;
        if top + rect.top() > area.bottom() {
            break;
        }
        let current = active == Some(index);
        let y = top + rect.center().y;
        if current {
            painter.rect_filled(
                Rect::from_center_size(egui::pos2(x, y), egui::vec2(2.0, rect.height())),
                1.0,
                colors.accent,
            );
        }
        painter.text(
            egui::pos2(x - 9.0, y),
            egui::Align2::RIGHT_CENTER,
            (index + 1).to_string(),
            theme::mono(if index >= 9999 { 9.0 } else { 11.0 }),
            if current { colors.accent } else { colors.muted },
        );
    }
}

#[test]
fn gutter_wraps_and_trailing_newline() {
    let ctx = egui::Context::default();
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        let g = crate::sql_highlight::highlight_cached(
            ctx,
            "SELECT account_id, display_name FROM users\n\nWHERE id = 1\n",
            65.0,
        );
        let lines = starts(&g);
        assert_eq!(lines.len(), 4);
        assert!(lines[1] > 1);
        assert_eq!(lines[2], lines[1] + 1);
        assert_eq!(lines[3], g.rows.len() - 1);
        assert_eq!(
            starts(&crate::sql_highlight::highlight_cached(ctx, "", 65.0)),
            [0]
        );
    });
}
