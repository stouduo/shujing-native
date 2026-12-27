//! 工作台右上角的图标入口和下拉菜单。两份菜单共用图标、文字和勾选列。
use super::*;
use crate::toolbox::Tool;
use egui::{pos2, vec2, Align2, PopupCloseBehavior, Sense, Ui};

const WIDTH: f32 = 226.;

fn icon_menu(
    ui: &mut Ui,
    key: &str,
    icon: &icons::Icon,
    label: &str,
    close: PopupCloseBehavior,
    draw: impl FnOnce(&mut Ui),
) -> egui::Response {
    let id = ui.make_persistent_id(key);
    let button = icons::icon_button(ui, icon, label);
    if button.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    if ui.memory(|m| m.is_popup_open(id)) {
        let mut anchor = button.clone();
        let margin = egui::Frame::popup(ui.style()).total_margin().sum().x;
        let x = (button.rect.right() - WIDTH - margin).max(6.);
        anchor.rect = anchor.rect.translate(vec2(x - button.rect.left(), 4.));
        let available = (ui.ctx().screen_rect().bottom() - anchor.rect.bottom() - 18.).max(60.);
        egui::popup_below_widget(ui, id, &anchor, close, |ui| {
            ui.set_width(WIDTH);
            // 弹窗默认上限是 400pt。按窗口剩余空间排版，只有小窗口才滚动。
            ui.set_max_height(available);
            ui.spacing_mut().item_spacing.y = 1.;
            draw(ui);
        });
    }
    button
}

fn menu_row(ui: &mut Ui, icon: &icons::Icon, label: &str, checked: bool) -> egui::Response {
    let p = theme::c();
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 27.), Sense::click());
    let y = r.center().y;
    if response.hovered() {
        ui.painter()
            .rect_filled(r, 5, theme::mix(p.elevated, p.text, 0.09));
    }
    icons::paint_icon(ui.painter(), icon, pos2(r.left() + 16., y), 15., p.text2);
    ui.painter().text(
        pos2(r.left() + 33., y),
        Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(theme::fs_px(13.)),
        p.text,
    );
    if checked {
        icons::paint_icon(
            ui.painter(),
            &icons::CHECK,
            pos2(r.right() - 15., y),
            14.,
            p.accent,
        );
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    response
}

fn tool_icon(tool: Tool) -> &'static icons::Icon {
    match tool {
        Tool::Codec => &icons::ARROW_UP_DOWN,
        Tool::Timestamp => &icons::HISTORY,
        Tool::Uuid => &icons::HASH,
        Tool::Faker => &icons::DATABASE,
        Tool::Json => &icons::FILE_TEXT,
        Tool::Hash => &icons::HASH,
        Tool::Jwt => &icons::KEY,
        Tool::Cron => &icons::REFRESH,
        Tool::Regex => &icons::SEARCH,
        Tool::Sm4 | Tool::Rsa => &icons::KEY,
        Tool::Http => &icons::LINK,
        Tool::Ws => &icons::PLUG,
        Tool::Qr => &icons::BLOCKS,
        Tool::Img => &icons::FILE_DIFF,
    }
}

impl ShujingApp {
    pub(super) fn workbench_menus(&mut self, ui: &mut Ui) {
        // 标签栏从右向左排版。菜单内部统一为从上到下、图标在左。
        let settings = icon_menu(
            ui,
            "workbench-settings",
            &icons::SETTINGS,
            ui_kit::t!("Settings", "设置"),
            PopupCloseBehavior::CloseOnClick,
            |ui| {
                let (icon, label) = if theme::is_dark() {
                    (&icons::SUN, ui_kit::t!("Switch to light", "切换浅色模式"))
                } else {
                    (&icons::MOON, ui_kit::t!("Switch to dark", "切换深色模式"))
                };
                let toggle = menu_row(ui, icon, label, false);
                if toggle.clicked() {
                    self.theme_toggle_requested = true;
                }
                toggle.tip(ui_kit::t!("Toggle appearance (⌘⇧L)", "切换深浅外观 (⌘⇧L)"));
                let compact = theme::density_idx() == 1;
                if menu_row(
                    ui,
                    &icons::ROWS,
                    ui_kit::t!("Compact rows", "紧凑行高"),
                    compact,
                )
                .clicked()
                {
                    theme::set_density(usize::from(!compact));
                    theme::apply(ui.ctx());
                    self.save_theme_settings();
                }
                if menu_row(
                    ui,
                    &icons::CIRCLE_CHECK,
                    ui_kit::t!("Status dots", "状态色标"),
                    theme::status_dots(),
                )
                .clicked()
                {
                    theme::set_status_dots(!theme::status_dots());
                    self.save_theme_settings();
                }
                ui.separator();
                if menu_row(
                    ui,
                    &icons::SETTINGS,
                    ui_kit::t!("All settings…", "全部设置…"),
                    false,
                )
                .clicked()
                {
                    self.settings_open = true;
                }
                if let Some((tag, url)) = &self.update_available {
                    let label = format!("{} {tag}", ui_kit::t!("Update", "新版本"));
                    if menu_row(ui, &icons::DOWNLOAD, &label, false).clicked() {
                        ui.ctx()
                            .open_url(egui::output::OpenUrl::new_tab(url.clone()));
                    }
                } else {
                    let (r, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 24.), Sense::hover());
                    ui.painter().text(
                        pos2(r.left() + 33., r.center().y),
                        Align2::LEFT_CENTER,
                        concat!("v", env!("CARGO_PKG_VERSION")),
                        egui::FontId::proportional(theme::fs_px(11.5)),
                        theme::c().muted,
                    );
                }
            },
        );
        if self.update_available.is_some() {
            ui.painter().circle_filled(
                settings.rect.right_top() + vec2(-4., 4.),
                3.,
                theme::c().accent,
            );
        }

        // 让滚动条的点击保留弹层，仅在选择工具或点击弹层外时关闭。
        let mut picked = None;
        icon_menu(
            ui,
            "developer-tools",
            &icons::BLOCKS,
            ui_kit::t!("Toolbox", "工具箱"),
            PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                let current = self.tabs.get(self.active_tab).and_then(|t| match t.kind {
                    TabKind::Tool(tool) => Some(tool),
                    _ => None,
                });
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (_, label, tool) in crate::toolbox::tools() {
                        if matches!(tool, Tool::Hash | Tool::Http | Tool::Qr) {
                            ui.separator();
                        }
                        if menu_row(ui, tool_icon(tool), label, current == Some(tool)).clicked() {
                            picked = Some(tool);
                        }
                    }
                });
            },
        );
        if let Some(tool) = picked {
            ui.memory_mut(|m| m.close_popup());
            self.open_tool_tab(tool);
        }
    }
}
