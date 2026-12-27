use cpui::{App, Color, Options, Theme, Ui};
use shujing_ui_lab::*;

struct Desktop {
    lab: Lab,
    editor: String,
}
fn c(hex: u32) -> Color {
    Color::hex(hex)
}
fn line(ui: &mut Ui<'_>) {
    ui.row().w_fill().h(1).bg(c(LINE)).children(|_| {});
}

impl App for Desktop {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let mut action = None;
        let lab = &self.lab;
        let p = lab.page();
        let mut active = lab.active;
        let available = ui.window_size().0 - SIDEBAR - 1. - 66.;
        let widths = widths(available, lab.visible().len());
        ui.row().fill().bg(c(0xffffff)).children(|ui| {
            ui.column()
                .w(SIDEBAR)
                .h_fill()
                .bg(c(CANVAS))
                .children(|ui| {
                    ui.row().w_fill().h(58).px(18).gap(9).children(|ui| {
                        ui.text("数镜").text_size(20).font_bold().text_color(c(INK));
                        ui.text("CPUI")
                            .text_size(13)
                            .font_semibold()
                            .text_color(c(BLUE));
                    });
                    line(ui);
                    ui.column().w_fill().px(15).py(17).gap(6).children(|ui| {
                        ui.text("●   SQLite").font_semibold().text_color(c(GOOD));
                        ui.text(format!("main   /   {} 张表", lab.pages.len()))
                            .muted()
                            .text_size(12);
                    });
                    ui.list(lab.pages.len())
                        .fill()
                        .row_height(34)
                        .show(|ui, i| {
                            ui.row().fill().px(8).children(|ui| {
                                let selected = lab.active == i;
                                let (_, r) = ui
                                    .row()
                                    .fill()
                                    .rounded_md()
                                    .px(10)
                                    .gap(10)
                                    .bg(c(if selected { ACTIVE } else { CANVAS }))
                                    .hover(|s| s.bg(c(0xeaf0f9)))
                                    .children_with_response(|ui| {
                                        ui.text("▦")
                                            .text_color(c(if selected { BLUE } else { MUTED }))
                                            .text_size(16);
                                        ui.text(&lab.pages[i].name)
                                            .w_fill()
                                            .truncate()
                                            .font_medium()
                                            .text_color(c(if selected { BLUE } else { INK }));
                                    });
                                if r.clicked() {
                                    active = i;
                                }
                            });
                        });
                    line(ui);
                    ui.row().w_fill().px(16).h(44).children(|ui| {
                        ui.text("CPU 渲染   ·   验证版").muted().text_size(12);
                    });
                });
            ui.column().w(1).h_fill().bg(c(LINE)).children(|_| {});
            ui.column().fill().children(|ui| {
                ui.row().w_fill().h(58).px(18).gap(10).children(|ui| {
                    ui.text(&p.name).text_size(17).font_semibold().truncate();
                    ui.text("只读").muted().text_size(12);
                    ui.spacer();
                    if ui.button("恢复表格").outline().clicked() {
                        action = Some(Action::Reset);
                    }
                    if ui.button("万行测试").outline().clicked() {
                        action = Some(Action::Stress);
                    }
                });
                line(ui);
                ui.row().w_fill().h(57).px(16).gap(12).children(|ui| {
                    ui.text("SQL").text_color(c(BLUE)).font_semibold();
                    let enter = ui.key(lab.active, |ui| {
                        ui.text_input(&mut self.editor)
                            .w_fill()
                            .placeholder("SELECT …")
                            .submitted()
                    });
                    if ui.button("运行").primary().w(70).clicked() || enter {
                        action = Some(Action::Run);
                    }
                });
                line(ui);
                if let Some(e) = &p.error {
                    ui.row()
                        .w_fill()
                        .h(34)
                        .px(14)
                        .bg(c(0xffefef))
                        .children(|ui| {
                            ui.text(format!("查询失败，保留上次结果   ·   {e}"))
                                .text_color(c(0xb62535))
                                .w_fill()
                                .truncate();
                        });
                }
                ui.row().w_fill().bg(c(CANVAS)).h(35).children(|ui| {
                    ui.text("#").w(46).text_align(cpui::Align::End).muted();
                    for (i, w) in lab.visible().zip(&widths) {
                        let (_, r) = ui
                            .row()
                            .w(*w)
                            .h_fill()
                            .px(14)
                            .hover(|s| s.bg(c(ACTIVE)))
                            .children_with_response(|ui| {
                                ui.text(p.heading(i))
                                    .text_color(c(INK))
                                    .font_semibold()
                                    .w_fill()
                                    .truncate();
                            });
                        if r.clicked() {
                            action = Some(Action::Sort(i));
                        }
                    }
                });
                line(ui);
                if p.rows.is_empty() {
                    ui.row().fill().px(20).children(|ui| {
                        ui.text("没有匹配的行").muted();
                    });
                } else {
                    ui.key(lab.revision, |ui| {
                        let _grid = ui
                            .list(p.rows.len())
                            .row_height(ROW_H)
                            .fill()
                            .show(|ui, r| {
                                #[cfg(feature = "profile-ui")]
                                profile::observe(r);
                                if r == 0 {
                                    lab.report_visible();
                                }
                                let bg = if p.selected == Some(r) {
                                    ACTIVE
                                } else if r % 2 == 1 {
                                    0xf9fafd
                                } else {
                                    0xffffff
                                };
                                let (_, resp) = ui
                                    .row()
                                    .fill()
                                    .bg(c(bg))
                                    .hover(|s| {
                                        s.bg(c(if p.selected == Some(r) {
                                            ACTIVE
                                        } else {
                                            0xeff5ff
                                        }))
                                    })
                                    .children_with_response(|ui| {
                                        ui.text(r + 1 + p.offset.unwrap_or(0))
                                            .w(46)
                                            .text_size(12)
                                            .text_color(c(MUTED))
                                            .text_align(cpui::Align::End);
                                        for (i, w) in lab.visible().zip(&widths) {
                                            let v = p.preview(r, i);
                                            ui.row().w(*w).h_fill().px(14).children(|ui| {
                                                ui.text(&v)
                                                    .text_color(c(cell_color(&v)))
                                                    .w_fill()
                                                    .truncate();
                                            });
                                        }
                                    });
                                if resp.clicked() {
                                    action = Some(Action::Select(r));
                                }
                            });
                        #[cfg(feature = "profile-ui")]
                        if let Some(top) =
                            profile::scheduled_row(ui.elapsed(), ui.scale_factor(), |delay| {
                                ui.request_repaint_after(delay)
                            })
                        {
                            ui.set_top_row(&_grid, top, 0.);
                            ui.request_repaint();
                        }
                    });
                }
                line(ui);
                ui.row().w_fill().h(43).px(15).gap(12).children(|ui| {
                    ui.text(p.detail())
                        .text_size(12)
                        .text_color(c(MUTED))
                        .w_fill()
                        .truncate();
                    if !lab.message.is_empty() {
                        ui.text(&lab.message).text_color(c(GOOD)).text_size(12);
                    }
                    if ui.button("复制行").small().outline().clicked() {
                        action = Some(Action::Copy);
                    }
                });
                line(ui);
                ui.row()
                    .w_fill()
                    .h(44)
                    .px(15)
                    .gap(8)
                    .bg(c(CANVAS))
                    .children(|ui| {
                        ui.text(p.stats()).text_size(12).muted();
                        ui.spacer();
                        if p.columns.len() > 6 {
                            if ui.button("前 6 列").small().clicked() {
                                action = Some(Action::Columns(false));
                            }
                            if ui.button("后 6 列").small().clicked() {
                                action = Some(Action::Columns(true));
                            }
                        }
                        ui.row()
                            .disabled(!p.offset.is_some_and(|n| n > 0))
                            .children(|ui| {
                                if ui.button("上一页").small().outline().clicked() {
                                    action = Some(Action::Prev);
                                }
                            });
                        ui.row()
                            .disabled(!(p.offset.is_some() && p.more))
                            .children(|ui| {
                                if ui.button("下一页").small().outline().clicked() {
                                    action = Some(Action::Next);
                                }
                            });
                    });
            });
        });
        if active != lab.active {
            action = Some(Action::Table(active));
        }
        if let Some(a) = action {
            if let Some(s) = self.lab.act(a, &self.editor) {
                ui.copy_text(s);
            }
            self.editor.clone_from(&self.lab.page().draft);
            ui.request_repaint();
        }
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let lab = Lab::start()?;
    let editor = lab.page().draft.clone();
    cpui::run(
        Options::new("数镜 · CPUI 验证版")
            .size(WIDTH as i32, HEIGHT as i32)
            .min_size(950, 580)
            .centered()
            .theme(theme()),
        Desktop { lab, editor },
    )?;
    Ok(())
}

fn theme() -> Theme {
    Theme {
        foreground: c(INK),
        muted_foreground: c(MUTED),
        border: c(LINE),
        ..Theme::light().with_accent(c(BLUE)).with_font_size(14.)
    }
}

#[cfg(test)]
#[test]
fn renders_virtual_table_offscreen() {
    let lab = Lab::open().unwrap();
    let editor = lab.page().draft.clone();
    let mut app = Desktop { lab, editor };
    for (w, h) in [(950, 580), (1360, 860)] {
        let mut target = cpui::Offscreen::new(w as f32, h as f32, 1.).unwrap();
        let mut ctx = cpui::Context::new(theme());
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        let frame = target.snapshot();
        // Body contains painted text, in addition to empty space and zebra stripes.
        let dark = frame
            .pixels
            .chunks(w)
            .skip(175)
            .take(h - 280)
            .flat_map(|row| &row[240..])
            .filter(|p| **p & 0xffffff < 0x555555)
            .count();
        assert!(dark > 500, "empty table at {w}x{h}");
        preview(&target, &format!("lab-{w}"));
    }
}

#[cfg(test)]
fn preview(target: &cpui::Offscreen, name: &str) {
    let frame = target.snapshot();
    let (w, h) = (frame.width, frame.height);
    if let Some(dir) = std::env::var_os("SHUJING_LAB_PREVIEW") {
        let mut data = vec![0u8; 18];
        data[2] = 2;
        data[12..14].copy_from_slice(&(w as u16).to_le_bytes());
        data[14..16].copy_from_slice(&(h as u16).to_le_bytes());
        data[16] = 24;
        data[17] = 32;
        for p in &frame.pixels {
            data.extend_from_slice(&p.to_le_bytes()[..3]);
        }
        std::fs::write(
            std::path::PathBuf::from(dir).join(format!("{name}.tga")),
            data,
        )
        .unwrap();
    }
}

#[cfg(test)]
#[path = "cpui/validation.rs"]
mod validation;
