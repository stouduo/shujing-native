//! 工作台全局命令。右端常驻开发工具与设置入口。
mod menus;
use crate::app::{ShujingApp, TabKind};
use crate::{icons, theme};
use ui_kit::theme::RespTip;

pub(crate) fn sidebar_hidden(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(egui::Id::new("sidebar-hidden")).unwrap_or(false))
}

pub(crate) fn sidebar_toggle(ui: &mut egui::Ui) {
    let hidden = sidebar_hidden(ui.ctx());
    let label = if hidden {
        ui_kit::t!("Show sidebar", "显示侧栏")
    } else {
        ui_kit::t!("Hide sidebar", "收起侧栏")
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(27., 28.), egui::Sense::click());
    let p = theme::c();
    if resp.hovered() {
        ui.painter().rect_filled(rect, 5, p.hover);
    }
    let r = egui::Rect::from_center_size(rect.center(), egui::vec2(14., 12.));
    let stroke = egui::Stroke::new(1.3, p.text2);
    ui.painter()
        .rect_stroke(r, 2, stroke, egui::StrokeKind::Inside);
    ui.painter().vline(r.left() + 5., r.y_range(), stroke);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    if resp.clicked() {
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new("sidebar-hidden"), !hidden));
    }
    resp.tip(label);
}

impl ShujingApp {
    /// 标签栏右端。没有标签时仍可创建查询或管理连接。
    pub(crate) fn workbench_commands(&mut self, ui: &mut egui::Ui, small: bool) {
        self.workbench_menus(ui);
        theme::vsep(ui);
        let label = ui_kit::t!("New Query", "新建查询");
        let tip = ui_kit::t!("New Query (⌘T)", "新建查询 (⌘T)");
        let p = theme::c();
        let (rect, new) = ui.allocate_exact_size(
            egui::vec2(
                if small {
                    30.
                } else if ui_kit::i18n::is_english() {
                    118.
                } else {
                    102.
                },
                30.,
            ),
            egui::Sense::click(),
        );
        if new.hovered() {
            ui.painter().rect_filled(rect, 5, p.hover);
        }
        let fg = if new.hovered() { p.text } else { p.text2 };
        icons::paint_icon(
            ui.painter(),
            &icons::SQUARE_PEN,
            egui::pos2(rect.left() + if small { 15. } else { 20. }, rect.center().y),
            16.,
            fg,
        );
        if !small {
            ui.painter().text(
                egui::pos2(rect.left() + 34., rect.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(theme::fs_px(13.)),
                fg,
            );
        }
        new.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
        if new.clicked() {
            self.open_query_tab(None);
        }
        new.tip(tip);
        let manage = ui_kit::t!("Manage", "管理");
        theme::tool_menu(
            ui,
            if small { Some(&icons::ELLIPSIS) } else { None },
            if small { "" } else { manage },
            manage,
            |ui| {
                ui.set_min_width(248.);
                if sidebar_hidden(ui.ctx())
                    && theme::menu_item(ui, ui_kit::t!("New Connection", "新建连接")).clicked()
                {
                    self.conn_modal = Some(crate::app::ConnModal::new());
                }
                let context = self.toolbar_ctx();
                for (i, label) in [
                    ui_kit::t!("Data Transfer…", "数据传输…"),
                    ui_kit::t!("Compare Data…", "数据对比…"),
                    ui_kit::t!("Compare Structure…", "结构对比…"),
                ]
                .iter()
                .enumerate()
                {
                    let response = theme::menu_item_ex(ui, label, false, false, context.is_some());
                    if let Some((cid, db, table)) = &context {
                        if response.clicked() {
                            let db = Some(db.as_deref().unwrap_or_default());
                            match i {
                                0 => self.open_transfer(cid, db, table),
                                1 => self.open_data_diff(cid, db, table),
                                _ => self.open_schema_diff(cid, db, table),
                            }
                        }
                    } else {
                        response.on_disabled_hover_text(ui_kit::t!(
                            "Connect to a database first",
                            "请先连接数据库"
                        ));
                    }
                }
                ui.separator();
                if theme::menu_item(ui, ui_kit::t!("Plugins", "插件管理")).clicked() {
                    self.plugin_manager_open = true;
                }
                if theme::menu_item(
                    ui,
                    ui_kit::t!(
                        "Import Connections (DBeaver/Navicat)…",
                        "导入连接(DBeaver/Navicat)…"
                    ),
                )
                .clicked()
                {
                    self.import_connections_file();
                }
                if theme::menu_item(
                    ui,
                    ui_kit::t!(
                        "Import Connections (Encrypted Backup)…",
                        "导入连接(加密备份)…"
                    ),
                )
                .clicked()
                {
                    self.import_connections_encrypted();
                }
                if theme::menu_item(
                    ui,
                    ui_kit::t!(
                        "Export Connections (Encrypted Backup)…",
                        "导出连接(加密备份)…"
                    ),
                )
                .clicked()
                {
                    self.export_connections_encrypted();
                }
                ui.separator();
                if theme::menu_item(ui, ui_kit::t!("Keyboard Shortcuts…", "键盘快捷键…")).clicked()
                {
                    self.shortcuts_open = true;
                }
            },
        );
    }

    /// 全局动作的上下文:(连接, 库, 表)。当前标签优先(表页/结构页带表名),否则第一个
    /// 在线连接(带它展开的库,表名为空)
    pub(crate) fn toolbar_ctx(&self) -> Option<(String, Option<String>, String)> {
        let tab_ctx = self.tabs.get(self.active_tab).and_then(|t| match &t.kind {
            TabKind::Table(x) => Some((x.conn_id.clone(), x.database.clone(), x.table.clone())),
            TabKind::Query(q) => Some((q.conn_id.clone(), q.database.clone(), String::new())),
            TabKind::Structure(s) => Some((s.conn_id.clone(), s.database.clone(), s.table.clone())),
            _ => None,
        });
        tab_ctx.or_else(|| {
            self.conns
                .iter()
                .find(|c| self.trees.get(&c.id).map(|t| t.online).unwrap_or(false))
                .map(|c| {
                    (
                        c.id.clone(),
                        self.trees.get(&c.id).and_then(|t| t.expanded_db.clone()),
                        String::new(),
                    )
                })
        })
    }
}
