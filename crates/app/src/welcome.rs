//! 没有标签时的工作台。快捷入口和键盘共用打开逻辑，不在这里发起连接或执行 SQL。

use crate::app::{ConnModal, PaletteState, QuickOpen, ShujingApp};
use crate::{icons, modals, theme};
use egui::{Align2, Sense, Stroke, StrokeKind, Ui};

impl ShujingApp {
    pub(crate) fn open_quick_open(&mut self) {
        self.quick_open = Some(QuickOpen {
            query: String::new(),
            sel: 0,
            last_query: String::new(),
            all: modals::quick_open_all(&self.trees, &self.conns),
            sig: modals::tree_signature(&self.trees),
        });
    }

    pub(crate) fn open_command_palette(&mut self) {
        self.palette = Some(PaletteState::default());
    }

    pub(crate) fn draw_welcome(&mut self, ui: &mut Ui) {
        let p = theme::c();
        let mut online = 0;
        let mut tables = 0;
        for tree in self.trees.values().filter(|t| t.online) {
            online += 1;
            tables += tree
                .tables_by_db
                .values()
                .map(|db| db.table_count())
                .sum::<usize>();
        }
        let title = if self.conns.is_empty() {
            ui_kit::t!("Welcome to Shujing", "欢迎使用数镜")
        } else {
            ui_kit::t!("Workspace", "数据工作台")
        };
        let hint = if self.conns.is_empty() {
            ui_kit::t!(
                "Add a connection to start browsing your data.",
                "添加第一个数据库连接，开始浏览数据。"
            )
            .to_owned()
        } else if online == 0 {
            ui_kit::t!(
                "Select a saved connection in the sidebar to connect.",
                "点击左侧已保存的连接即可连接数据库。"
            )
            .to_owned()
        } else if tables == 0 {
            ui_kit::t!(
                "Select a database or console in the sidebar.",
                "从左侧选择数据库或控制台。"
            )
            .to_owned()
        } else {
            ui_kit::tf!(
                "Online connections  {online}     ·     Loaded tables  {tables}",
                "{online} 个连接在线    ·    已加载 {tables} 张表"
            )
        };

        ui.add_space(((ui.available_height() - 260.0) * 0.40).max(0.0));
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.set_max_width(380.0_f32.min(ui.available_width()));
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(56.0), Sense::hover());
            ui.painter().rect_filled(rect, 14, p.active_row);
            icons::paint_icon(
                ui.painter(),
                &icons::DATABASE,
                rect.center(),
                27.0,
                p.accent,
            );
            ui.add_space(14.0);
            ui.label(theme::strong(title, 20.0).color(p.text));
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(hint)
                    .color(p.text2)
                    .size(theme::fs_px(13.0)),
            );
            ui.add_space(24.0);
            if tables > 0 {
                if shortcut_row(
                    ui,
                    &icons::SEARCH,
                    ui_kit::t!("Quick Open Table", "快速打开表"),
                    "P",
                    true,
                ) {
                    self.open_quick_open();
                }
            } else if shortcut_row(
                ui,
                &icons::PLUG,
                ui_kit::t!("Add Connection", "添加连接"),
                "N",
                true,
            ) {
                self.conn_modal = Some(ConnModal::new());
            }
            ui.add_space(6.0);
            if shortcut_row(
                ui,
                &icons::SQUARE_PEN,
                ui_kit::t!("New Query Tab", "新建查询标签"),
                "T",
                false,
            ) {
                self.open_query_tab(None);
            }
            ui.add_space(6.0);
            if shortcut_row(
                ui,
                &icons::BLOCKS,
                ui_kit::t!("Command Palette", "命令面板"),
                "K",
                false,
            ) {
                self.open_command_palette();
            }
        });
    }
}

fn shortcut_row(ui: &mut Ui, icon: &icons::Icon, label: &str, key: &str, primary: bool) -> bool {
    let p = theme::c();
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let hot = resp.hovered() || resp.has_focus();
    let painter = ui.painter();
    let bg = if primary { p.active_row } else { p.panel };
    let border = if hot {
        p.accent
    } else if primary {
        theme::mix(p.accent, p.bg, 0.4)
    } else {
        p.border
    };
    painter.rect_filled(
        rect,
        8,
        if hot {
            theme::mix(bg, p.accent, 0.12)
        } else {
            bg
        },
    );
    painter.rect_stroke(rect, 8, Stroke::new(1.0, border), StrokeKind::Inside);
    let left = rect.left_center();
    let fg = if primary || hot { p.accent } else { p.text2 };
    icons::paint_icon(painter, icon, left + egui::vec2(23.0, 0.0), 16.0, fg);
    painter.text(
        left + egui::vec2(44.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(theme::fs_px(13.0)),
        p.text,
    );
    let shortcut = if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    };
    painter.text(
        rect.right_center() - egui::vec2(16.0, 0.0),
        Align2::RIGHT_CENTER,
        shortcut,
        egui::FontId::proportional(theme::fs_px(12.0)),
        p.text2,
    );
    resp.clicked()
}
