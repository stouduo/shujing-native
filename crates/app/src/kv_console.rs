//! 配置中心控制台(Nacos/Consul/Etcd 三类型共用):键列表(前缀过滤)/
//! 值查看编辑/保存/删除/新建。三类型经 backend_dispatch 共用同一后端。

use crate::app::KvTab;
use crate::table_view::TabAction;
use crate::{icons, theme};
use egui::RichText;

pub fn draw_kv_view(
    ctx: &egui::Context,
    tab_id: &str,
    k: &mut KvTab,
) -> Vec<TabAction> {
    let mut actions = Vec::new();
    let p = theme::c();

    theme::console_top_panel(ctx, tab_id, |ui| {
            ui.horizontal(|ui| {
                theme::search_box(
                    ui,
                    &format!("kv-filter-{tab_id}"),
                    &mut k.filter,
                    ui_kit::t!("Filter keys…", "过滤键…"),
                    220.0,
                );
                let refresh = theme::tool_button_on(
                    ui,
                    None,
                    ui_kit::t!("Refresh", "刷新"),
                    "",
                    !k.loading,
                );
                if refresh {
                    actions.push(TabAction::KvLoad {
                        tab_id: tab_id.to_string(),
                    });
                }
                if let Some(err) = &k.error {
                    ui.label(RichText::new(icons::clip(err, 80)).size(theme::fs_px(11.5)).color(p.red));
                }
            });
        });

    theme::console_body_panel(ctx, |ui| {
            if k.loading && k.entries.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.add_space(30.0);
                    ui.add(egui::Spinner::new().size(theme::fs_px(16.0)).color(p.muted));
                });
                return;
            }
            // 只收下标,不克隆条目本体:KvEntry 含完整 value(可达 MB 级),
            // 此前过滤为空也每帧克隆全部键值(500 键 × 50KB = 25MB/帧);
            // 列表态只读键名/大小/value.len,值本体根本不显示
            let shown: Vec<usize> = k
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| k.filter.is_empty() || e.key.contains(&k.filter))
                .map(|(i, _)| i)
                .collect();
            // 新建/编辑区
            if let Some(sel) = &k.selected.clone() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(ui_kit::t!("Key", "键"))
                            .size(theme::fs_px(11.0))
                            .color(p.muted),
                    );
                    ui.label(
                        RichText::new(icons::clip(sel, 60))
                            .font(theme::mono(12.0))
                            .color(p.text),
                    );
                });
                ui.add_space(4.0);
                // 二进制条目只读:编辑器里显示的只是 hex 预览,写回会毁数据
                let sel_is_binary = k
                    .entries
                    .iter()
                    .find(|e| e.key == *sel)
                    .map(|e| e.binary)
                    .unwrap_or(false);
                if sel_is_binary {
                    ui.label(
                        RichText::new(ui_kit::t!(
                            "Binary value — shown as hex preview, read-only here",
                            "二进制值——此处仅显示 hex 预览,只读"
                        ))
                        .size(theme::fs_px(11.0))
                        .color(theme::c().orange),
                    );
                }
                let mut value = k.edit_value.clone().unwrap_or_default();
                theme::form_field_multiline(
                    ui,
                    ui_kit::t!("Value (saved with Save)", "值(保存写入)"),
                    &format!("kv-value-{tab_id}"),
                    &mut value,
                    640.0,
                    8,
                );
                if !sel_is_binary {
                    k.edit_value = Some(value);
                }
                ui.horizontal(|ui| {
                    let save = theme::button(
                        ui,
                        if k.busy {
                            ui_kit::t!("Saving…", "保存中…")
                        } else {
                            ui_kit::t!("Save", "保存")
                        },
                        theme::BtnKind::Primary,
                    );
                    if sel_is_binary {
                        save.clone().on_disabled_hover_text(ui_kit::t!(
                            "Binary value is read-only (saving would overwrite the original bytes with this hex preview)",
                            "二进制值只读(保存会把原始字节覆盖成这份 hex 预览)"
                        ));
                    }
                    if save.clicked() && !k.busy && !sel_is_binary {
                        actions.push(TabAction::KvSave {
                            tab_id: tab_id.to_string(),
                            key: sel.clone(),
                            value: k.edit_value.clone().unwrap_or_default(),
                        });
                    }
                    let dlabel = if k.drop_arm {
                        ui_kit::t!("Click again to delete", "再点一次确认删除")
                    } else {
                        ui_kit::t!("Delete Key", "删除键")
                    };
                    // armed(再点一次确认)时红填充
                    let db2 = theme::button(
                        ui,
                        dlabel,
                        if k.drop_arm {
                            theme::BtnKind::Danger
                        } else {
                            theme::BtnKind::Secondary
                        },
                    );
                    if db2.clicked() && !k.busy {
                        if k.drop_arm {
                            actions.push(TabAction::KvDelete {
                                tab_id: tab_id.to_string(),
                                key: sel.clone(),
                            });
                            k.drop_arm = false;
                        } else {
                            k.drop_arm = true;
                        }
                    }
                    if !k.drop_arm {
                        db2.on_disabled_hover_text(ui_kit::t!(
                            "Destructive: removes this key from the config store",
                            "破坏性操作:从配置中心删除该键"
                        ));
                    }
                    ui.add_space(10.0);
                    if theme::button(ui, ui_kit::t!("Close", "收起"), theme::BtnKind::Secondary)
                        .clicked()
                    {
                        k.selected = None;
                        k.edit_value = None;
                        k.drop_arm = false;
                    }
                });
                ui.add_space(8.0);
                ui.separator();
            }
            // 新建键行
            theme::form_row(ui, ui_kit::t!("New key", "新建键"), |ui| {
                // form_row 的控件区是竖排布局:字段 + 按钮要自己包一层横向
                ui.horizontal(|ui| {
                    theme::field_hint(
                        ui,
                        &format!("kv-new-{tab_id}"),
                        &mut k.new_key,
                        280.0,
                        false,
                        ui_kit::t!("Key name", "键名"),
                    );
                    let cb = theme::button(
                    ui,
                    if k.busy {
                        ui_kit::t!("…", "…")
                    } else {
                        ui_kit::t!("Create", "创建")
                    },
                    theme::BtnKind::Secondary,
                );
                    if cb.clicked() && !k.busy && !k.new_key.trim().is_empty() {
                        actions.push(TabAction::KvSave {
                            tab_id: tab_id.to_string(),
                            key: k.new_key.trim().to_string(),
                            value: String::new(),
                        });
                        k.new_key.clear();
                    }
                });
            });
            ui.add_space(6.0);
            // 键列表
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    shown.len(),
                    ui_kit::t!("keys", "个键")
                ))
                .size(theme::fs_px(11.0))
                .color(p.muted),
            );
            ui.add_space(2.0);
            egui::ScrollArea::vertical()
                .id_salt(format!("kv-keys-{tab_id}"))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // 单行条目:键名 + hex/大小 内联(此前键名一行、大小悬空在下一行)。
                    // e 借的是 k.entries,与 k.selected/k.edit_value 字段不相交,可同帧写
                    for &i in shown.iter().take(500) {
                        let e = &k.entries[i];
                        let selected = k.selected.as_deref() == Some(e.key.as_str());
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(
                                    selected,
                                    RichText::new(&e.key).font(theme::mono(12.0)).color(p.text),
                                )
                                .clicked()
                            {
                                k.selected = Some(e.key.clone());
                                // 二进制条目的 value 是 hex 预览(前 24 字节),不是原文:
                                // 编辑器不预填,保存按钮也禁用——否则一次误点就把
                                // 原始二进制永久覆盖成 48 字符的 hex 文本
                                k.edit_value = (!e.binary).then(|| e.value.clone());
                                k.drop_arm = false;
                            }
                            if e.binary {
                                icons::chip(ui, "hex", theme::c().orange);
                            } else {
                                ui.label(
                                    RichText::new(format!("{} B", e.value.len()))
                                        .size(theme::fs_px(10.5))
                                        .color(p.muted),
                                );
                            }
                        });
                    }
                });
        });
    actions
}

