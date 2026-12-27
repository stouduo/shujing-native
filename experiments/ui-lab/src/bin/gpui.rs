#[path = "gpui/input.rs"]
mod input;
use gpui::{
    App, Application, Bounds, ClipboardItem, Context, Entity, KeyBinding, TitlebarOptions, Window,
    WindowBounds, WindowOptions, actions, div, prelude::*, px, rgb, size, uniform_list, white,
};
use input::TextInput;
use shujing_ui_lab::{Action as Cmd, *};
actions!(lab, [Quit]);

struct Desktop {
    lab: Lab,
    editor: Entity<TextInput>,
    #[cfg(feature = "profile-ui")]
    scroll: gpui::UniformListScrollHandle,
    #[cfg(feature = "profile-ui")]
    probe_start: std::time::Instant,
    #[cfg(feature = "profile-ui")]
    wake_pending: bool,
}
fn row(h: f32) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .w_full()
        .h(px(h))
        .flex_shrink_0()
}
fn divider() -> gpui::Div {
    div().w_full().h(px(1.)).flex_shrink_0().bg(rgb(LINE))
}
fn small(text: impl Into<gpui::SharedString>) -> gpui::Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(MUTED))
        .child(text.into())
}
fn tool(
    label: &'static str,
    action: Cmd,
    enabled: bool,
    cx: &mut Context<Desktop>,
) -> impl IntoElement {
    let primary = matches!(action, Cmd::Run);
    div()
        .id(label)
        .flex()
        .flex_shrink_0()
        .h(px(29.))
        .px(px(if primary { 21. } else { 12. }))
        .items_center()
        .justify_center()
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(if primary { BLUE } else { LINE }))
        .bg(if primary { rgb(BLUE) } else { rgb(0xffffff) })
        .text_color(if primary { rgb(0xffffff) } else { rgb(INK) })
        .when(enabled, |v| {
            v.cursor_pointer()
                .hover(move |s| s.bg(rgb(if primary { 0x174db8 } else { ACTIVE })))
                .on_click(cx.listener(move |s, _, _, cx| s.act(action, cx)))
        })
        .when(!enabled, |v| v.opacity(0.45))
        .child(label)
}
impl Desktop {
    fn act(&mut self, action: Cmd, cx: &mut Context<Self>) {
        let draft = self.editor.read(cx).content.clone();
        if let Some(text) = self.lab.act(action, &draft) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        if self.lab.page().draft.as_str() != draft.as_ref() || matches!(action, Cmd::Table(_)) {
            self.editor.update(cx, |e, cx| {
                e.reset(&self.lab.page().draft);
                cx.notify();
            });
        }
        cx.notify();
    }
}
impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.lab.page();
        let w = f32::from(window.viewport_size().width) - SIDEBAR - 1. - 66.;
        let sizes = widths(w, self.lab.visible().len());
        let sidebar = div()
            .w(px(SIDEBAR))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(CANVAS))
            .child(
                row(58.)
                    .px(px(18.))
                    .gap(px(9.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .child("数镜"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(BLUE))
                            .child("GPUI"),
                    ),
            )
            .child(divider())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .px(px(15.))
                    .py(px(17.))
                    .gap(px(6.))
                    .child(
                        div()
                            .text_color(rgb(GOOD))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("●   SQLite"),
                    )
                    .child(small(format!("main   /   {} 张表", self.lab.pages.len()))),
            )
            .child(
                uniform_list(
                    "tables",
                    self.lab.pages.len(),
                    cx.processor(|s, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|i| {
                                let sel = i == s.lab.active;
                                row(34.).px(px(8.)).child(
                                    row(32.)
                                        .id(("table", i))
                                        .px(px(10.))
                                        .gap(px(10.))
                                        .rounded(px(6.))
                                        .bg(rgb(if sel { ACTIVE } else { CANVAS }))
                                        .text_color(rgb(if sel { BLUE } else { INK }))
                                        .cursor_pointer()
                                        .hover(|e| e.bg(rgb(0xeaf0f9)))
                                        .on_click(
                                            cx.listener(move |s, _, _, cx| {
                                                s.act(Cmd::Table(i), cx)
                                            }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(16.))
                                                .text_color(rgb(if sel { BLUE } else { MUTED }))
                                                .child("▦"),
                                        )
                                        .child(div().truncate().child(s.lab.pages[i].name.clone())),
                                )
                            })
                            .collect()
                    }),
                )
                .flex_1()
                .min_h_0()
                .w_full(),
            )
            .child(divider())
            .child(row(44.).px(px(16.)).child(small("GPU 渲染   ·   验证版")));
        let title = row(58.)
            .px(px(18.))
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .truncate()
                    .child(p.name.clone()),
            )
            .child(small("只读"))
            .child(div().flex_1())
            .child(tool("恢复表格", Cmd::Reset, true, cx))
            .child(tool("万行测试", Cmd::Stress, true, cx));
        let sql = row(57.)
            .px(px(16.))
            .gap(px(12.))
            .child(
                div()
                    .text_color(rgb(BLUE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("SQL"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .rounded(px(6.))
                    .px(px(6.))
                    .border_1()
                    .border_color(rgb(LINE))
                    .on_action(cx.listener(|s, _: &input::Submit, _, cx| {
                        if !s.editor.read(cx).composing() {
                            s.act(Cmd::Run, cx);
                        }
                    }))
                    .child(self.editor.clone()),
            )
            .child(tool("运行", Cmd::Run, true, cx));
        let mut heading = row(35.)
            .bg(rgb(CANVAS))
            .child(small("#").w(px(46.)).text_right());
        for (i, width) in self.lab.visible().zip(&sizes) {
            heading = heading.child(
                div()
                    .id(("heading", i))
                    .w(px(*width))
                    .h_full()
                    .flex()
                    .items_center()
                    .px(px(14.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .hover(|v| v.bg(rgb(ACTIVE)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |s, _, _, cx| s.act(Cmd::Sort(i), cx)))
                    .child(div().truncate().child(p.heading(i))),
            );
        }
        #[cfg(feature = "profile-ui")]
        if let Some(top) =
            profile::scheduled_row(self.probe_start.elapsed(), window.scale_factor(), |delay| {
                // Only one timer may wake the view, even if GPUI repaints during a pause.
                if self.wake_pending {
                    return;
                }
                self.wake_pending = true;
                cx.spawn(async move |view, cx| {
                    gpui::Timer::after(delay).await;
                    let _ = view.update(cx, |state, cx| {
                        state.wake_pending = false;
                        cx.notify();
                    });
                })
                .detach();
            })
        {
            self.scroll
                .scroll_to_item_strict(top, gpui::ScrollStrategy::Top);
            window.request_animation_frame();
        }
        let table = uniform_list(
            ("data", self.lab.revision as usize),
            p.rows.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                let p = s.lab.page();
                if !range.is_empty() {
                    s.lab.report_visible();
                    #[cfg(feature = "profile-ui")]
                    shujing_ui_lab::profile::observe(range.end - 1);
                }
                range
                    .map(|r| {
                        let selected = p.selected == Some(r);
                        let bg = if selected {
                            ACTIVE
                        } else if r % 2 == 1 {
                            0xf9fafd
                        } else {
                            0xffffff
                        };
                        let mut line = row(ROW_H)
                            .id(("row", r))
                            .bg(rgb(bg))
                            .hover(move |v| v.bg(rgb(if selected { ACTIVE } else { 0xeff5ff })))
                            .on_click(cx.listener(move |s, _, _, cx| s.act(Cmd::Select(r), cx)))
                            .child(
                                small((r + p.offset.unwrap_or(0) + 1).to_string())
                                    .w(px(46.))
                                    .text_right(),
                            );
                        for (i, width) in s.lab.visible().zip(&sizes) {
                            let v = p.preview(r, i);
                            line = line.child(
                                div()
                                    .w(px(*width))
                                    .px(px(14.))
                                    .truncate()
                                    .text_color(rgb(cell_color(&v)))
                                    .child(v),
                            );
                        }
                        line
                    })
                    .collect()
            }),
        )
        .flex_1()
        .w_full()
        .min_h_0();
        #[cfg(feature = "profile-ui")]
        let table = table.track_scroll(self.scroll.clone());
        let detail = row(43.)
            .px(px(15.))
            .gap(px(12.))
            .child(small(p.detail()).flex_1().truncate())
            .child(small(self.lab.message.clone()).text_color(rgb(GOOD)))
            .child(tool("复制行", Cmd::Copy, true, cx));
        let footer = row(44.)
            .bg(rgb(CANVAS))
            .px(px(15.))
            .gap(px(8.))
            .child(small(p.stats()))
            .child(div().flex_1())
            .when(p.columns.len() > 6, |v| {
                v.child(tool(
                    "前 6 列",
                    Cmd::Columns(false),
                    self.lab.col_start > 0,
                    cx,
                ))
                .child(tool(
                    "后 6 列",
                    Cmd::Columns(true),
                    self.lab.visible().end < p.columns.len(),
                    cx,
                ))
            })
            .child(tool(
                "上一页",
                Cmd::Prev,
                p.offset.is_some_and(|n| n > 0),
                cx,
            ))
            .child(tool("下一页", Cmd::Next, p.offset.is_some() && p.more, cx));
        let mut main = div()
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .min_w_0()
            .child(title)
            .child(divider())
            .child(sql)
            .child(divider());
        if let Some(e) = &p.error {
            main = main.child(
                row(34.)
                    .px(px(14.))
                    .bg(rgb(0xffefef))
                    .text_color(rgb(0xb62535))
                    .child(
                        div()
                            .truncate()
                            .child(format!("查询失败，保留上次结果   ·   {e}")),
                    ),
            );
        }
        main = main.child(heading).child(divider());
        main = if p.rows.is_empty() {
            main.child(small("没有匹配的行").flex_1().p(px(20.)))
        } else {
            main.child(table)
        };
        div()
            .flex()
            .size_full()
            .text_size(px(14.))
            .bg(white())
            .text_color(rgb(INK))
            .child(sidebar)
            .child(div().w(px(1.)).bg(rgb(LINE)).h_full())
            .child(
                main.child(divider())
                    .child(detail)
                    .child(divider())
                    .child(footer),
            )
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let lab = Lab::start()?;
    Application::new().run(move |cx: &mut App| {
        input::bind(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", Quit, None),
        ]);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(WIDTH as f32), px(HEIGHT as f32)), cx);
        cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("数镜 · GPUI 验证版".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(950.), px(580.))),
                ..Default::default()
            },
            move |_, cx| {
                let editor = cx.new(|cx| TextInput::new(cx, &lab.page().draft));
                cx.new(|_| Desktop {
                    lab,
                    editor,
                    #[cfg(feature = "profile-ui")]
                    scroll: gpui::UniformListScrollHandle::new(),
                    #[cfg(feature = "profile-ui")]
                    probe_start: std::time::Instant::now(),
                    #[cfg(feature = "profile-ui")]
                    wake_pending: false,
                })
            },
        )
        .expect("open GPUI window");
        cx.activate(true);
    });
    Ok(())
}
