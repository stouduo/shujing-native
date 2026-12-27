//! 当前记录的只读详情。列的高亮随重排和隐藏变化，复制和导出保留原始列序。
use super::{TabAction, TableTab};
use crate::{grid, icons, theme};
use egui::{vec2, Align, Layout, RichText, Ui};

fn row_json(columns: &[String], rows: &dyn grid::RowAccess, row: usize) -> String {
    // 网格可能含大整数、前导零和精确小数，不能按显示文本推断浮点类型。
    // 按数据库列序直接写入缓冲区，不为每一行再建立排序映射。
    use serde::ser::{SerializeMap, Serializer};
    let mut bytes = Vec::new();
    let mut json = serde_json::Serializer::pretty(&mut bytes);
    let mut map = json
        .serialize_map(Some(columns.len()))
        .expect("writing to Vec");
    for (i, key) in columns.iter().enumerate() {
        map.serialize_entry(key, &rows.cell_str(row, i))
            .expect("string or null");
    }
    map.end().expect("writing to Vec");
    String::from_utf8(bytes).expect("JSON is UTF-8")
}

pub(super) fn draw(
    ui: &mut Ui,
    id: &str,
    tab: &mut TableTab,
    actions: &mut Vec<TabAction>,
) -> bool {
    let p = theme::c();

    let (row, col) = tab.selected.unwrap();
    let mut close = false;
    let mut next = row;
    let key = egui::Id::new(("detail-json", id));
    let mut json = ui.data(|d| d.get_temp::<bool>(key).unwrap_or(false));
    let w = ui.available_width();
    ui.spacing_mut().item_spacing.y = 0.;
    ui.allocate_ui_with_layout(
        vec2(w, theme::data_header_h()),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 3.;
            ui.label(theme::strong(ui_kit::t!("Row details", "行详情"), 13.5).color(p.text));
            ui.label(
                RichText::new(format!("#{}", row + 1))
                    .size(theme::fs_px(11.5))
                    .color(p.muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.;
                close = icons::icon_button(ui, &icons::X, ui_kit::t!("Close", "关闭")).clicked();
                if theme::tool_button_on(
                    ui,
                    Some(&icons::CHEVRON_DOWN),
                    "",
                    ui_kit::t!("Next row", "下一行"),
                    row + 1 < tab.rows.len() && tab.editing.is_none(),
                ) {
                    next += 1;
                }
                if theme::tool_button_on(
                    ui,
                    Some(&icons::CHEVRON_UP),
                    "",
                    ui_kit::t!("Previous row", "上一行"),
                    row > 0 && tab.editing.is_none(),
                ) {
                    next -= 1;
                }
            });
        },
    );
    theme::hairline_at_cursor(ui);
    ui.allocate_ui_with_layout(vec2(w, 41.), Layout::left_to_right(Align::Center), |ui| {
        for (mode, label) in [(false, ui_kit::t!("Fields", "字段")), (true, "JSON")] {
            let active = mode == json;
            let resp = ui.add(
                egui::Label::new(
                    RichText::new(label)
                        .size(theme::fs_px(13.))
                        .color(if active { p.accent } else { p.text2 }),
                )
                .sense(egui::Sense::click()),
            );
            if active {
                ui.painter().hline(
                    resp.rect.x_range(),
                    ui.max_rect().bottom() - 1.,
                    egui::Stroke::new(2., p.accent),
                );
            }
            if resp.clicked() {
                json = mode;
                ui.data_mut(|d| d.insert_temp(key, mode));
            }
            ui.add_space(10.);
        }
    });
    theme::hairline_at_cursor(ui);
    let rows = tab.rows.view();
    let active = grid::ordered_columns(&tab.columns, &tab.col_order)
        .into_iter()
        .filter(|&i| !tab.hidden_cols.contains(&tab.columns[i]))
        .nth(col);
    egui::ScrollArea::vertical()
        .id_salt(("detail-scroll", id, json))
        .auto_shrink([false, false])
        .max_height((ui.available_height() - 57.).max(60.))
        .show(ui, |ui| {
            ui.add_space(15.);
            if json {
                ui.add(
                    egui::Label::new(
                        RichText::new(row_json(&tab.columns, rows, row))
                            .font(theme::mono(12.))
                            .color(p.text),
                    )
                    .wrap()
                    .selectable(true),
                );
            } else {
                for (i, name) in tab.columns.iter().enumerate() {
                    let value = rows.cell_str(row, i);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        let ty = tab.col_types.get(name).map(String::as_str).unwrap_or("");
                        let ty = icons::clip(ty, 13);
                        let avail = ui.available_width();
                        let width = (avail - theme::text_width(&ty) - 28.).max(55.);
                        let g = icons::text_galley(
                            ui.painter(),
                            name.clone(),
                            theme::bold(12.5),
                            p.text2,
                            width,
                        );
                        let (rect, r) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
                        ui.painter().galley(rect.min, g, p.text2);
                        r.on_hover_text(name);
                        if tab.pk_cols.contains(name) {
                            let (r, _) = ui
                                .allocate_exact_size(egui::Vec2::splat(12.), egui::Sense::hover());
                            theme::paint_key(ui.painter(), r.center(), p.orange);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(ty).font(theme::mono(10.5)).color(p.muted),
                                )
                                .truncate(),
                            );
                        });
                    });
                    ui.add_space(5.);
                    let field = egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(0, 2))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.;
                                let text = value.unwrap_or("NULL");
                                if let Some(color) = theme::status_dot(name, value) {
                                    let (rect, _) = ui
                                        .allocate_exact_size(vec2(12., 12.), egui::Sense::hover());
                                    ui.painter().circle_filled(rect.center(), 3., color);
                                }
                                let width = (ui.available_width() - 30.).max(40.);
                                ui.allocate_ui_with_layout(
                                    vec2(width, 27.),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.set_width(width);
                                        ui.add_space(5.);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(text).size(theme::fs_data()).color(
                                                    if value.is_none() {
                                                        p.null_text
                                                    } else {
                                                        p.cell_text
                                                    },
                                                ),
                                            )
                                            .wrap()
                                            .selectable(true),
                                        );
                                        ui.add_space(4.);
                                    },
                                );
                                if icons::icon_button(
                                    ui,
                                    &icons::COPY,
                                    ui_kit::t!("Copy field", "复制字段"),
                                )
                                .clicked()
                                {
                                    ui.ctx().copy_text(text.to_owned());
                                }
                            });
                        });
                    let rule = if active == Some(i) {
                        p.accent
                    } else {
                        p.row_line
                    };
                    let rect = field.response.rect;
                    ui.painter()
                        .hline(rect.x_range(), rect.bottom(), egui::Stroke::new(1., rule));
                    ui.add_space(if theme::density_idx() == 0 { 17. } else { 10. });
                }
            }
        });
    theme::hairline_at_cursor(ui);
    ui.allocate_ui_with_layout(vec2(w, 57.), Layout::left_to_right(Align::Center), |ui| {
        let copy = if json {
            ui_kit::t!("Copy JSON", "复制 JSON")
        } else {
            ui_kit::t!("Copy row", "复制整行")
        };
        if theme::button_ex(
            ui,
            copy,
            None,
            theme::BtnKind::Ghost,
            30.,
            Some((w - 8.) * 0.53),
        )
        .clicked()
        {
            let text = if json {
                row_json(&tab.columns, rows, row)
            } else {
                (0..tab.columns.len())
                    .map(|i| rows.cell_str(row, i).unwrap_or("NULL"))
                    .collect::<Vec<_>>()
                    .join("\t")
            };
            ui.ctx().copy_text(text);
        }
        if theme::button_ex(
            ui,
            ui_kit::t!("Export", "导出"),
            None,
            theme::BtnKind::Ghost,
            30.,
            Some((w - 8.) * 0.47),
        )
        .clicked()
        {
            actions.push(TabAction::ExportRow {
                tab_id: id.to_owned(),
                index: row,
            });
        }
    });
    if next != row {
        tab.selected = Some((next, col));
        tab.sel_range = None;
        ui.memory_mut(|m| {
            m.data
                .insert_temp(egui::Id::new(("grid-reveal", id)), (next, col, false))
        });
    }
    close
}
