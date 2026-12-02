//! 开发工具箱标签:左侧工具导航 + 右侧工具页。工具都是"纯函数"型
//! (输入即输出,无网络/无后台任务),用 ui-kit 表单组件直接堆页面。

use crate::app::ToolboxTab;
use crate::table_view::TabAction;
use crate::theme;
use chrono::Datelike;
use egui::{Color32, Rect, RichText};
use shujing_core::hashing::Algo;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 工具条目:(分类, 名称)。分类只用于导航分组。文案随界面语言走,所以是函数不是 const
fn tools() -> [(&'static str, &'static str, Tool); 15] {
    [
        (ui_kit::t!("Encoding", "编解码"), "Base64 / URL / Hex", Tool::Codec),
        (
            ui_kit::t!("Time", "时间"),
            ui_kit::t!("Timestamp ⇄ Date", "时间戳 ⇄ 日期"),
            Tool::Timestamp,
        ),
        (ui_kit::t!("Generators", "生成器"), "UUID", Tool::Uuid),
        (ui_kit::t!("Generators", "生成器"), ui_kit::t!("Test Data", "测试数据"), Tool::Faker),
        (ui_kit::t!("Formatting", "格式化"), "JSON", Tool::Json),
        (ui_kit::t!("Digest", "摘要"), ui_kit::t!("Hash / HMAC", "哈希 / HMAC"), Tool::Hash),
        (ui_kit::t!("Tokens", "令牌"), "JWT", Tool::Jwt),
        (ui_kit::t!("Scheduling", "定时"), ui_kit::t!("Cron Expression", "Cron 表达式"), Tool::Cron),
        (ui_kit::t!("Text", "文本"), ui_kit::t!("Regex Tester", "正则测试"), Tool::Regex),
        (ui_kit::t!("Crypto", "加密"), ui_kit::t!("SM4", "SM4 国密"), Tool::Sm4),
        (ui_kit::t!("Crypto", "加密"), "RSA", Tool::Rsa),
        (ui_kit::t!("Network", "网络"), ui_kit::t!("HTTP Client", "HTTP 客户端"), Tool::Http),
        (ui_kit::t!("Network", "网络"), "WebSocket / TCP", Tool::Ws),
        (ui_kit::t!("Images", "图像"), ui_kit::t!("QR Code", "二维码"), Tool::Qr),
        (ui_kit::t!("Images", "图像"), ui_kit::t!("Image Converter", "图片转换"), Tool::Img),
    ]
}

/// 工具页头:工具名(13.5 粗体)+ 一句话说明(muted)。全工具统一开头节奏,
/// 不再是孤零零一行大标题顶到标签条
fn tool_header(ui: &mut egui::Ui, name: &str, desc: &str) {
    let p = theme::c();
    ui.add_space(2.0);
    ui.label(RichText::new(name.to_owned()).size(theme::fs_px(13.5)).strong().color(p.text));
    ui.add_space(2.0);
    ui.label(RichText::new(desc.to_owned()).size(theme::fs_px(11.0)).color(p.muted));
    ui.add_space(10.0);
}

/// 工具页段落:小节标题(11.5 粗)+ 内容。段与段之间的层级感靠它,不再
/// 靠字段 label 硬凑(此前「时间戳 → 日期」这种段标题和字段名长得一模一样)
fn tool_section<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let p = theme::c();
    ui.add_space(4.0);
    ui.label(RichText::new(title.to_owned()).size(theme::fs_px(11.5)).strong().color(p.text2));
    ui.add_space(6.0);
    add(ui)
}

/// 多行输入框(标签在上、框占满行宽;与表单的"标签在左"是两种语言——
/// 工具页字段少而宽,左标签列会把页面拉出大片空白)。hint=空态占位
fn tool_field_ml(
    ui: &mut egui::Ui,
    label: &str,
    id_salt: &str,
    text: &mut String,
    wide: f32,
    rows: usize,
    hint: &str,
) -> egui::Response {
    let p = theme::c();
    ui.label(RichText::new(label.to_owned()).size(theme::fs_px(11.5)).color(p.muted));
    ui.add_space(4.0);
    theme::multiline_box_hinted(ui, id_salt, text, wide.min(ui.available_width()), rows, hint)
}

/// 模式页签(工具页专用):选中段 accent 下划线 + 文字高亮,未选中 muted。
/// 与激活标签同一强调色纪律(批次83);比全局 form_tabs 的"灰底块"更像页签
fn tool_tabs(ui: &mut egui::Ui, tabs: &[&str], selected: &mut usize) -> usize {
    let p = theme::c();
    let avail = ui.available_rect_before_wrap();
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(
                avail.min,
                egui::vec2(avail.width(), theme::ctrl_h()),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (i, t) in tabs.iter().enumerate() {
                let on = i == *selected;
                let color = if on { p.text } else { p.muted };
                let g = ui
                    .painter()
                    .layout_no_wrap((*t).to_owned(), egui::FontId::proportional(theme::fs_px(12.5)), color);
                let (rect, r) = ui.allocate_exact_size(
                    egui::vec2(g.size().x + 16.0, theme::ctrl_h()),
                    egui::Sense::click(),
                );
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, t));
                // 选中:文字上方 2px accent 短下划线(贴字底),悬停整段垫淡底
                if r.hovered() && !on {
                    ui.painter().rect_filled(
                        rect,
                        egui::CornerRadius::same(theme::radius_ctrl() as u8),
                        theme::tint(p.text, 8),
                    );
                }
                ui.painter().galley(
                    egui::pos2(rect.left() + 8.0, rect.center().y - g.size().y / 2.0),
                    g,
                    color,
                );
                if on {
                    let y = rect.bottom() - 2.0;
                    ui.painter().line_segment(
                        [egui::pos2(rect.left() + 6.0, y), egui::pos2(rect.right() - 6.0, y)],
                        egui::Stroke::new(2.0, p.accent),
                    );
                }
                if r.clicked() && !on {
                    *selected = i;
                }
            }
        },
    )
    .inner;
    *selected
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Codec,
    Timestamp,
    Uuid,
    Faker,
    Json,
    Hash,
    Jwt,
    Cron,
    Regex,
    Sm4,
    Http,
    Rsa,
    Ws,
    Qr,
    Img,
}

pub fn draw_toolbox_view(ctx: &egui::Context, tab_id: &str, tb: &mut ToolboxTab) -> Vec<TabAction> {
    let mut actions = Vec::new();
    theme::console_body_panel(ctx, |ui| {
        // 左侧工具导航:工具到 12 个后最小窗高(640)放不下,整列要能滚
        egui::SidePanel::left(format!("toolbox-nav-{tab_id}"))
            .resizable(false)
            .default_width(190.0)
            .frame(egui::Frame::new().inner_margin(egui::Margin::ZERO))
            .show_inside(ui, |ui| {
                // 面板宽度取自上一帧的内容矩形(egui 的 PanelState 反馈)。滚动区会把父 ui
                // 撑到整个可用宽度,面板就锁死在 default_width——所以先按菜单项的自然宽度
                // 把滚动区框死,保住"面板贴合内容"的旧行为(浮动滚动条不占宽度)
                let nav_w = theme::menu_items_width(ui, tools().iter().map(|(_, name, _)| *name));
                ui.set_max_width(nav_w);
                // auto_shrink 的顺序是 [横向, 纵向];宽度另有 max_width 钉死,这里只管纵向
                egui::ScrollArea::vertical()
                    .id_salt(format!("toolbox-nav-scroll-{tab_id}"))
                    .auto_shrink([false, true])
                    .max_width(nav_w)
                    .show(ui, |ui| {
                        ui.add_space(2.0);
                        let mut last_cat = "";
                        for (cat, name, tool) in tools() {
                            if cat != last_cat {
                                if !last_cat.is_empty() {
                                    ui.add_space(8.0);
                                    theme::hairline_top(ui);
                                    ui.add_space(4.0);
                                }
                                ui.label(
                                    RichText::new(cat)
                                        .size(theme::fs_px(10.5))
                                        .color(theme::c().muted),
                                );
                                ui.add_space(2.0);
                                last_cat = cat;
                            }
                            let selected = tb.tool == tool;
                            let resp = theme::menu_item_ex(ui, name, selected, false, true);
                            // 视口底缘的项只露半行(clip 外的部分点击被 egui 静默吞掉,
                            // 真人的手感是"点了没反应"):只有悬停在"没完整进入视野"的
                            // 项上才滚入;完整可见的项不滚(指针穿过导航列不会乱跳)
                            if resp.hovered() && !ui.clip_rect().contains_rect(resp.rect) {
                                resp.scroll_to_me(Some(egui::Align::Center));
                            }
                            if resp.clicked() {
                                tb.tool = tool;
                            }
                        }
                    });
            });

        // 右侧工具页:页面可能比窗口高(如 RSA 验签),整页要能滚——
        // console_body_panel 只是 CentralPanel,本身不滚
        ui.add_space(6.0);
        let wide = (ui.available_width() - 16.0).clamp(420.0, 760.0);
        egui::ScrollArea::vertical()
            .id_salt(format!("toolbox-page-scroll-{tab_id}"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                draw_tool_page(ui, tab_id, tb, wide, &mut actions);
            });
    });
    actions
}

/// 当前工具页(在整页滚动区里画)
fn draw_tool_page(ui: &mut egui::Ui, tab_id: &str, tb: &mut ToolboxTab, wide: f32, actions: &mut Vec<TabAction>) {
    match tb.tool {
        Tool::Codec => draw_codec(ui, &mut tb.codec, wide),
        Tool::Timestamp => draw_timestamp(ui, &mut tb.ts),
        Tool::Uuid => draw_uuid(ui, &mut tb.uuid, wide),
        Tool::Faker => draw_faker(ui, &mut tb.faker, wide, actions),
        Tool::Json => draw_json(ui, &mut tb.json, wide),
        Tool::Hash => draw_hash(ui, tab_id, &mut tb.hash, wide, actions),
        Tool::Jwt => draw_jwt(ui, &mut tb.jwt, wide, actions),
        Tool::Cron => draw_cron(ui, &mut tb.cron, wide, actions),
        Tool::Regex => draw_regex(ui, &mut tb.regex, wide, actions),
        Tool::Sm4 => draw_sm4(ui, &mut tb.sm4, wide, actions),
        Tool::Http => draw_http(ui, tab_id, &mut tb.http, wide, actions),
        Tool::Rsa => draw_rsa(ui, tab_id, &mut tb.rsa, wide, actions),
        Tool::Ws => draw_ws(ui, tab_id, &mut tb.ws, actions),
        Tool::Qr => draw_qr(ui, tab_id, &mut tb.qr, wide, actions),
        Tool::Img => draw_img(ui, tab_id, &mut tb.img, actions),
    }
}

// ---------------------------------------------------------------- 编解码

#[derive(Default, Clone)]
pub struct CodecTool {
    pub mode: usize,
    pub input: String,
    /// 上一次成功转换的输出(转换失败时保留,错误单独展示)
    pub output: String,
    pub error: Option<String>,
}

/// 模式页签(显示名随界面语言走;codec_convert 按下标分派,不依赖文案)
fn codec_modes() -> [&'static str; 6] {
    [
        ui_kit::t!("Base64 Encode", "Base64 编码"),
        ui_kit::t!("Base64 Decode", "Base64 解码"),
        ui_kit::t!("URL Encode", "URL 编码"),
        ui_kit::t!("URL Decode", "URL 解码"),
        ui_kit::t!("Hex Encode", "Hex 编码"),
        ui_kit::t!("Unicode Escape", "Unicode 转义"),
    ]
}

fn codec_convert(mode: usize, input: &str) -> Result<String, String> {
    use base64::Engine as _;
    match mode {
        0 => Ok(base64::engine::general_purpose::STANDARD.encode(input.as_bytes())),
        1 => {
            let cleaned = input.replace(['\n', '\r', ' '], "");
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(cleaned.as_bytes())
                .map_err(|e| ui_kit::tf!("Base64 decode failed: {e}", "Base64 解码失败: {e}"))?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }
        2 => Ok(url_encode(input)),
        3 => Ok(url_decode(input)),
        4 => Ok(input
            .bytes()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join("")),
        5 => Ok(input
            .chars()
            .map(|c| {
                if (c as u32) < 0x80 {
                    c.to_string()
                } else {
                    format!("\\u{{{:x}}}", c as u32)
                }
            })
            .collect()),
        _ => Err(ui_kit::t!("Unknown mode", "未知模式").into()),
    }
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 输入即输出:每帧重算,失败保留上一次输出并把错误亮出来
fn draw_codec(ui: &mut egui::Ui, t: &mut CodecTool, wide: f32) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("Encoding", "编解码").to_string(),
        &ui_kit::t!("Base64 / URL / Hex / Unicode, converts as you type", "Base64 / URL / Hex / Unicode,输入即输出").to_string(),
    );
    tool_tabs(ui, &codec_modes(), &mut t.mode);
    ui.add_space(8.0);
    tool_field_ml(ui, &ui_kit::t!("Input", "输入").to_string(), "codec-input", &mut t.input, wide, 8, "");
    match codec_convert(t.mode, &t.input) {
        Ok(out) => {
            t.output = out;
            t.error = None;
        }
        Err(e) => t.error = Some(e),
    }
    let mut shown = t.output.clone();
    ui.add_space(10.0);
    tool_field_ml(
        ui,
        &ui_kit::t!("Output", "输出").to_string(),
        "codec-output",
        &mut shown,
        wide,
        8,
        &ui_kit::t!("Converted output appears here in real time", "转换结果会在这里实时显示").to_string(),
    );
    ui.add_space(8.0);
    button_row(ui, |ui| {
        let has = !t.output.is_empty();
        if theme::button(ui, ui_kit::t!("Copy output", "复制输出"), theme::BtnKind::Secondary).clicked()
            && has
        {
            ui.ctx().copy_text(t.output.clone());
        }
        if theme::button(ui, ui_kit::t!("Output → input", "输出变输入"), theme::BtnKind::Secondary).clicked()
            && has
        {
            t.input = t.output.clone();
        }
        ui.label(
            RichText::new(ui_kit::tf!("{} bytes", "{} 字节", t.output.len()))
                .size(theme::fs_px(11.0))
                .color(p.muted),
        );
        if let Some(e) = &t.error {
            ui.label(RichText::new(e).size(theme::fs_px(11.5)).color(p.red));
        }
    });
}

/// 页内按钮行:按钮是带边框盒子,相邻 12px(与表单基线一致)
fn button_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        add(ui)
    })
    .inner
}

// ---------------------------------------------------------------- 时间戳

#[derive(Default, Clone)]
pub struct TsTool {
    /// 时间戳 → 日期
    pub stamp_in: String,
    pub date_out: String,
    /// 日期 → 时间戳
    pub date_in: String,
    pub stamp_out: String,
    /// 上一帧输入(检测变化后才解析,避免每帧覆盖只读展示)
    last_stamp_in: String,
    last_date_in: String,
}

fn draw_timestamp(ui: &mut egui::Ui, t: &mut TsTool) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("Timestamp ⇄ Date", "时间戳 ⇄ 日期").to_string(),
        &ui_kit::t!("Second/millisecond timestamps and dates, converted both ways", "秒/毫秒时间戳与日期互转,本地时区").to_string(),
    );

    // 当前时间(实时):做成一行"状态条",mono 值+弱化的 ms,复制按钮在最右
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(ui_kit::t!("Now", "当前时间")).size(theme::fs_px(11.5)).color(p.muted));
        ui.add_space(4.0);
        ui.label(
            RichText::new(format_ts(now_ms))
                .font(theme::mono(13.0))
                .color(p.text),
        );
        ui.label(
            RichText::new(format!("{now_ms} ms"))
                .font(theme::mono(11.5))
                .color(p.muted),
        );
        ui.add_space(4.0);
        if theme::button(ui, ui_kit::t!("Copy", "复制"), theme::BtnKind::Secondary).clicked() {
            ui.ctx().copy_text(now_ms.to_string());
        }
    });
    ui.add_space(6.0);

    // 时间戳 → 日期(秒/毫秒自适应:>1e12 视为毫秒)
    tool_section(ui, &ui_kit::t!("Timestamp → Date", "时间戳 → 日期"), |ui| {
        theme::form_row(ui, ui_kit::t!("Timestamp", "时间戳"), |ui| {
            theme::field_hint(ui, "ts-in", &mut t.stamp_in, 280.0, false, ui_kit::t!("Seconds or milliseconds, auto-detected", "秒或毫秒,自动识别"));
        });
        if t.stamp_in.trim() != t.last_stamp_in {
            t.last_stamp_in = t.stamp_in.trim().to_string();
            t.date_out = t
                .stamp_in
                .trim()
                .parse::<i64>()
                .map(|v| format_ts(if v > 1_000_000_000_000 { v } else { v * 1000 }))
                .unwrap_or_else(|_| ui_kit::t!("Cannot parse (integer expected)", "无法解析(需为整数)").into());
        }
        theme::form_row(ui, ui_kit::t!("Date", "日期"), |ui| {
            ui.label(
                RichText::new(t.date_out.clone())
                    .font(theme::mono(13.0))
                    .color(p.text),
            );
        });
    });

    // 日期 → 时间戳(本地时区)
    tool_section(ui, &ui_kit::t!("Date → Timestamp", "日期 → 时间戳"), |ui| {
        theme::form_row(ui, ui_kit::t!("Date", "日期"), |ui| {
            theme::field_hint(
                ui,
                "date-in",
                &mut t.date_in,
                280.0,
                false,
                "2026-11-28 10:30:00",
            );
        });
        if t.date_in.trim() != t.last_date_in {
            t.last_date_in = t.date_in.trim().to_string();
            t.stamp_out = parse_date(&t.date_in)
                .map(|ms| {
                    let (s, ms_part) = (ms / 1000, ms % 1000);
                    if ms_part == 0 {
                        s.to_string()
                    } else {
                        format!("{s}.{ms_part:03}")
                    }
                })
                .unwrap_or_else(|_| ui_kit::t!("Cannot parse (date expected)", "无法解析(需为日期)").into());
        }
        theme::form_row(ui, ui_kit::t!("Timestamp", "时间戳"), |ui| {
            ui.label(
                RichText::new(t.stamp_out.clone())
                    .font(theme::mono(13.0))
                    .color(p.text),
            );
        });
    });
    let _ = p;
}

fn parse_date(s: &str) -> Result<i64, String> {
    let s = s.trim();
    for fmt in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%d"] {
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
            return Ok(dt.and_local_timezone(chrono::Local).single().map_or_else(
                || dt.and_utc().timestamp_millis(),
                |d| d.timestamp_millis(),
            ));
        }
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Ok(d
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_local_timezone(chrono::Local)
            .single()
            .map_or_else(
                || d.and_time(chrono::NaiveTime::MIN).and_utc().timestamp_millis(),
                |d| d.timestamp_millis(),
            ));
    }
    Err(ui_kit::t!("Cannot parse", "无法解析").into())
}

fn format_ts(ms: i64) -> String {
    use chrono::TimeZone as _;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S%.3f").to_string())
        .unwrap_or_else(|| format!("{ms} ms"))
}

// ---------------------------------------------------------------- UUID

#[derive(Default, Clone)]
pub struct UuidTool {
    pub count: String,
    pub output: String,
}

fn draw_uuid(ui: &mut egui::Ui, t: &mut UuidTool, wide: f32) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("UUID Generator", "UUID 生成").to_string(),
        &ui_kit::t!("Batch-generate v4 (1-500), click to copy", "批量生成 v4(1-500 个),一键复制").to_string(),
    );
    tool_section(ui, &ui_kit::t!("Generate", "生成"), |ui| {
        // form_row 的控件区是纵向布局:输入框和按钮并排要自己包 horizontal
        ui.horizontal(|ui| {
            theme::field_hint(ui, "uuid-count", &mut t.count, 120.0, false, "1-500");
            if theme::button(ui, ui_kit::t!("Generate v4", "生成 v4"), theme::BtnKind::Primary).clicked() {
                let n = t
                    .count
                    .trim()
                    .parse::<usize>()
                    .unwrap_or(1)
                    .clamp(1, 500);
                t.output = (0..n)
                    .map(|_| uuid::Uuid::new_v4().to_string())
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            if theme::button(ui, ui_kit::t!("Copy all", "复制全部"), theme::BtnKind::Secondary).clicked()
                && !t.output.is_empty()
            {
                ui.ctx().copy_text(t.output.clone());
            }
            if !t.output.is_empty() {
                ui.label(
                    RichText::new(ui_kit::tf!("{} items", "{} 个", t.output.lines().count()))
                        .size(theme::fs_px(11.0))
                        .color(p.muted),
                );
            }
        })
    });
    // 结果段:有结果才出现;行数随结果走(2~14 行)不空撑
    if !t.output.is_empty() {
        ui.add_space(4.0);
        tool_section(ui, &ui_kit::t!("Result", "结果"), |ui| {
            let mut shown = t.output.clone();
            let rows = t.output.lines().count().clamp(2, 14);
            theme::multiline_box_hinted(ui, "uuid-out", &mut shown, wide.min(ui.available_width()), rows, "");
        });
    }
}

// ---------------------------------------------------------------- JSON

#[derive(Default, Clone)]
pub struct JsonTool {
    pub input: String,
    pub output: String,
    pub error: Option<String>,
}

fn draw_json(ui: &mut egui::Ui, t: &mut JsonTool, wide: f32) {
    let p = theme::c();
    tool_header(
        ui,
        "JSON",
        &ui_kit::t!("Format / minify / validate, pretty-print with one click", "格式化 / 压缩 / 校验,一键美化").to_string(),
    );
    tool_section(ui, &ui_kit::t!("Input", "输入"), |ui| {
        theme::multiline_box_hinted(ui, "json-in", &mut t.input, wide.min(ui.available_width()), 7, r#"{"name": "数镜"}"#);
        ui.add_space(6.0);
        button_row(ui, |ui| {
        if theme::button(ui, ui_kit::t!("Format", "格式化"), theme::BtnKind::Primary).clicked() {
            match serde_json::from_str::<serde_json::Value>(&t.input) {
                Ok(v) => {
                    t.output = serde_json::to_string_pretty(&v).unwrap_or_default();
                    t.error = None;
                }
                Err(e) => t.error = Some(e.to_string()),
            }
        }
        if theme::button(ui, ui_kit::t!("Minify", "压缩"), theme::BtnKind::Secondary).clicked() {
            match serde_json::from_str::<serde_json::Value>(&t.input) {
                Ok(v) => {
                    t.output = serde_json::to_string(&v).unwrap_or_default();
                    t.error = None;
                }
                Err(e) => t.error = Some(e.to_string()),
            }
        }
        if theme::button(ui, ui_kit::t!("Validate", "校验"), theme::BtnKind::Secondary).clicked() {
            t.error = Some(match serde_json::from_str::<serde_json::Value>(&t.input) {
                Ok(_) => ui_kit::t!("Valid JSON ✓", "JSON 有效 ✓").to_string(),
                Err(e) => e.to_string(),
            });
        }
        if theme::button(ui, ui_kit::t!("Copy output", "复制输出"), theme::BtnKind::Secondary).clicked()
            && !t.output.is_empty()
        {
            ui.ctx().copy_text(t.output.clone());
        }
        if let Some(e) = &t.error {
            ui.label(
                RichText::new(crate::icons::clip(e, 70))
                    .size(theme::fs_px(11.5))
                    .color(p.red),
            );
        }
        })
    });
    ui.add_space(4.0);
    tool_section(ui, &ui_kit::t!("Output", "输出"), |ui| {
        theme::multiline_box_hinted(ui, "json-out", &mut t.output, wide.min(ui.available_width()), 9,
            &ui_kit::t!("Formatted JSON appears here", "格式化结果会显示在这里").to_string());
    });
    let _ = p;
}

// ---------------------------------------------------------------- 哈希 / HMAC

/// 哈希页模式页签(显示名;各处按下标分派)
fn hash_modes() -> [&'static str; 3] {
    [ui_kit::t!("Text Digest", "文本摘要"), "HMAC", ui_kit::t!("File", "文件")]
}
const HMAC_ALGOS: [&str; 4] = ["MD5", "SHA-1", "SHA-256", "SHA-512"];
/// HMAC 输出格式:(下拉值, 显示)
fn hmac_fmts() -> [(&'static str, &'static str); 3] {
    [
        ("hex", ui_kit::t!("Hex lowercase", "Hex 小写")),
        ("HEX", ui_kit::t!("Hex uppercase", "Hex 大写")),
        ("b64", "Base64"),
    ]
}
/// 复制成功的 toast
fn copied() -> &'static str {
    ui_kit::t!("Copied to clipboard", "已复制到剪贴板")
}

/// 文件摘要的状态。后台任务只写它,结果经 `BgEvent` 回填
#[derive(Clone)]
pub struct FileHash {
    pub path: String,
    pub name: String,
    pub total: u64,
    pub done: u64,
    pub digests: shujing_core::hashing::Digests,
    pub error: Option<String>,
    /// 用户取消(与读失败区分展示)
    pub cancelled: bool,
    /// 计算中的任务代次;None = 空闲
    pub running: Option<u64>,
}

#[derive(Clone)]
pub struct HashTool {
    /// 0 文本摘要 / 1 HMAC / 2 文件
    pub mode: usize,
    pub upper: bool,
    /// 文本摘要与 HMAC 共用
    pub input: String,
    pub text_out: shujing_core::hashing::Digests,
    last_input: String,
    pub hmac_algo: usize,
    pub hmac_key: String,
    pub hmac_fmt: usize,
    pub hmac_out: String,
    last_hmac: (usize, String, String, usize),
    pub file: Option<FileHash>,
    /// 在途任务的停止标志(与后台线程共享)
    cancel: Option<Arc<AtomicBool>>,
    /// 任务代次:每次启动 +1,迟到的进度/结果按它丢弃
    gen: u64,
}

impl Default for HashTool {
    fn default() -> Self {
        HashTool {
            mode: 0,
            upper: false,
            input: String::new(),
            text_out: Default::default(),
            last_input: String::new(),
            // 默认 SHA-256:HMAC-MD5/SHA-1 只在校验旧数据时才用
            hmac_algo: 2,
            hmac_key: String::new(),
            hmac_fmt: 0,
            hmac_out: String::new(),
            last_hmac: Default::default(),
            file: None,
            cancel: None,
            gen: 0,
        }
    }
}

impl HashTool {
    /// 登记一次新的文件任务:叫停旧任务、切到文件页,返回 (代次, 停止标志)。
    /// 调用方拿标志去后台算,结果带代次回来
    pub fn start_file(&mut self, path: &std::path::Path) -> (u64, Arc<AtomicBool>) {
        self.stop_running();
        self.gen += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.file = Some(FileHash {
            path: path.display().to_string(),
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            total: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
            done: 0,
            digests: Default::default(),
            error: None,
            cancelled: false,
            running: Some(self.gen),
        });
        self.mode = 2;
        (self.gen, cancel)
    }

    /// 取代次匹配的在途状态。任务已结束(或已被更新的任务取代)就拿不到——
    /// 迟到的进度/结果因此落不下来
    pub fn running_mut(&mut self, gen: u64) -> Option<&mut FileHash> {
        let f = self.file.as_mut()?;
        (f.running == Some(gen)).then_some(f)
    }

    /// 叫停在途任务(不动结果展示)。用户取消、重选文件、标签关闭共用
    pub fn stop_running(&mut self) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
        }
    }

    /// 用户取消:任务立即视为结束并标记已取消
    pub fn cancel(&mut self) {
        self.stop_running();
        if let Some(f) = self.file.as_mut() {
            f.running = None;
            f.cancelled = true;
        }
    }
}

fn draw_hash(
    ui: &mut egui::Ui,
    tab_id: &str,
    t: &mut HashTool,
    wide: f32,
    actions: &mut Vec<TabAction>,
) {
    tool_header(
        ui,
        &ui_kit::t!("Hash / HMAC", "哈希 / HMAC").to_string(),
        &ui_kit::t!("MD5 / SHA-1 / SHA-256 / SHA-512 computed as you type; files supported", "MD5 / SHA-1 / SHA-256 / SHA-512,输入即算,支持文件").to_string(),
    );
    let mode = tool_tabs(ui, &hash_modes(), &mut t.mode);
    ui.add_space(8.0);
    match mode {
        1 => draw_hash_hmac(ui, t, wide, actions),
        2 => draw_hash_file(ui, tab_id, t, wide, actions),
        _ => draw_hash_text(ui, t, wide, actions),
    }
}

fn cased(s: &str, upper: bool) -> String {
    if upper {
        s.to_uppercase()
    } else {
        s.to_string()
    }
}

/// 四种摘要拼成等宽文本块(算法名左对齐 8 字符,mono 字体下列对齐)。
/// `wrap` 给显示用:超 64 字符的摘要折成两行,续行缩进到摘要列——
/// 交给文本框自己折行的话续行会顶格,看着像多出来一行
fn digest_block(
    digests: &shujing_core::hashing::Digests,
    upper: bool,
    wrap: bool,
) -> String {
    Algo::ALL
        .iter()
        .zip(digests)
        .flat_map(|(a, d)| {
            let d = cased(d, upper);
            let head = format!("{:<8}{}", a.name(), &d[..d.len().min(64)]);
            if wrap && d.len() > 64 {
                vec![head, format!("        {}", &d[64..])]
            } else {
                vec![head]
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// HMAC 输出:0 Hex 小写 / 1 Hex 大写 / 2 Base64
fn hmac_out(algo: usize, key: &str, data: &str, fmt: usize) -> String {
    use base64::Engine as _;
    let a = Algo::ALL[algo.min(3)];
    let raw = shujing_core::hashing::hmac_bytes(a, key.as_bytes(), data.as_bytes());
    match fmt {
        1 => raw.iter().map(|b| format!("{b:02X}")).collect(),
        2 => base64::engine::general_purpose::STANDARD.encode(raw),
        _ => raw.iter().map(|b| format!("{b:02x}")).collect(),
    }
}

/// 摘要输出框:每帧用临时副本显示(框里可选中复制,改动不回写)
fn digest_box(ui: &mut egui::Ui, id: &str, text: &mut String, wide: f32, rows: usize) {
    tool_field_ml(ui, &ui_kit::t!("Digest", "摘要").to_string(), id, text, wide, rows, "");
}

/// 摘要下方的操作行:大写开关 + 每个算法一键复制 + 复制全部(窄窗口自动折行)。
/// `plain` 是"复制全部"给出的文本(不带显示用的续行缩进)
fn digest_actions(
    ui: &mut egui::Ui,
    digests: &shujing_core::hashing::Digests,
    upper: &mut bool,
    plain: &str,
    actions: &mut Vec<TabAction>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(12.0, 8.0);
        theme::checkbox(ui, upper, ui_kit::t!("Uppercase", "大写"));
        for (i, a) in Algo::ALL.into_iter().enumerate() {
            let clicked = theme::button(
                ui,
                &ui_kit::tf!("Copy {}", "复制 {}", a.name()),
                theme::BtnKind::Secondary,
            )
            .clicked();
            if clicked {
                actions.push(TabAction::CopyToClipboard {
                    text: cased(&digests[i], *upper),
                    toast: copied().into(),
                });
            }
        }
        if theme::button(ui, ui_kit::t!("Copy all", "复制全部"), theme::BtnKind::Secondary).clicked() {
            actions.push(TabAction::CopyToClipboard {
                text: plain.to_string(),
                toast: copied().into(),
            });
        }
    });
}

/// 文本摘要:输入即算。输入变了才重算(大文本哈希有成本,不逐帧算)
fn draw_hash_text(ui: &mut egui::Ui, t: &mut HashTool, wide: f32, actions: &mut Vec<TabAction>) {
    tool_field_ml(ui, &ui_kit::t!("Input", "输入").to_string(), "hash-in", &mut t.input, wide, 6,
        &ui_kit::t!("Digests are computed in real time as you type", "输入内容,摘要实时计算").to_string());
    if t.last_input != t.input {
        t.text_out = shujing_core::hashing::digest_bytes(t.input.as_bytes());
        t.last_input = t.input.clone();
    }
    let mut shown = digest_block(&t.text_out, t.upper, true);
    digest_box(ui, "hash-out", &mut shown, wide, 5);
    let plain = digest_block(&t.text_out, t.upper, false);
    digest_actions(ui, &t.text_out, &mut t.upper, &plain, actions);
}

/// HMAC:算法 / 输出格式 / 密钥 / 输入,四者任一变化才重算
fn draw_hash_hmac(ui: &mut egui::Ui, t: &mut HashTool, wide: f32, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    let algos: Vec<(String, String)> = HMAC_ALGOS.iter().map(|n| (n.to_string(), n.to_string())).collect();
    let fmts: Vec<(String, String)> = hmac_fmts()
        .iter()
        .map(|(v, d)| (v.to_string(), d.to_string()))
        .collect();
    theme::form_row(ui, ui_kit::t!("Algorithm", "算法"), |ui| {
        // form_row 的控件区是纵向布局:两个下拉并排要自己包 horizontal
        ui.horizontal(|ui| {
            let sel = HMAC_ALGOS[t.hmac_algo.min(3)].to_string();
            if let Some(v) = theme::select(ui, "hash-hmac-algo", &sel, &algos, 170.0) {
                if let Some(i) = HMAC_ALGOS.iter().position(|n| *n == v) {
                    t.hmac_algo = i;
                }
            }
            ui.label(RichText::new(ui_kit::t!("Output", "输出")).size(theme::fs_px(11.5)).color(p.muted));
            let sel_f = hmac_fmts()[t.hmac_fmt.min(2)].0.to_string();
            if let Some(v) = theme::select(ui, "hash-hmac-fmt", &sel_f, &fmts, 150.0) {
                if let Some(i) = hmac_fmts().iter().position(|(val, _)| *val == v) {
                    t.hmac_fmt = i;
                }
            }
        })
    });
    theme::form_row(ui, ui_kit::t!("Key", "密钥"), |ui| {
        theme::field_hint(ui, "hash-hmac-key", &mut t.hmac_key, 320.0, false, ui_kit::t!("Any length", "任意长度"));
    });
    theme::form_field_multiline(ui, ui_kit::t!("Input", "输入"), "hash-hmac-in", &mut t.input, wide, 6);
    let key = (t.hmac_algo, t.hmac_key.clone(), t.input.clone(), t.hmac_fmt);
    if key != t.last_hmac {
        t.hmac_out = hmac_out(t.hmac_algo, &t.hmac_key, &t.input, t.hmac_fmt);
        t.last_hmac = key;
    }
    let mut shown = t.hmac_out.clone();
    digest_box(ui, "hash-hmac-out", &mut shown, wide, 2);
    button_row(ui, |ui| {
        let clicked = theme::button(ui, ui_kit::t!("Copy digest", "复制摘要"), theme::BtnKind::Secondary).clicked();
        if clicked {
            actions.push(TabAction::CopyToClipboard {
                text: t.hmac_out.clone(),
                toast: copied().into(),
            });
        }
    });
}

/// 文件摘要:拖放区 + 后台进度 + 结果。拖入的新文件随时取代旧任务
fn draw_hash_file(
    ui: &mut egui::Ui,
    tab_id: &str,
    t: &mut HashTool,
    wide: f32,
    actions: &mut Vec<TabAction>,
) {
    let p = theme::c();
    let tab_id = tab_id.to_string();

    // 拖放区:还没有文件或在算时是大块;已有结果就收成一条细带,把结果提上来
    let compact = t
        .file
        .as_ref()
        .is_some_and(|f| f.running.is_none());
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(wide, if compact { 48.0 } else { 108.0 }),
        egui::Sense::hover(),
    );
    // 拖放判定不用 resp.hovered():区内子控件(图标/按钮)会在 egui hit-test 里
    // 抢走 hover;拖拽会话本身也会干扰 hit-test。直接看指针坐标是否落在区内
    let pointer_in_zone = ui.input(|i| {
        i.pointer
            .interact_pos()
            .is_some_and(|pt| rect.contains(pt))
    });
    let over = pointer_in_zone && ui.input(|i| !i.raw.hovered_files.is_empty());
    let radius = egui::CornerRadius::same(theme::radius_ctrl() as u8);
    ui.painter().rect_filled(
        rect,
        radius,
        if over {
            theme::tint(p.accent, 20)
        } else {
            p.input_bg
        },
    );
    theme::dashed_frame(
        ui.painter(),
        rect.shrink(0.5),
        if over { p.accent } else { p.border },
    );
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            true,
            ui_kit::t!("Drop a file here to hash", "把文件拖到这里计算摘要"),
        )
    });
    let mut pick = false;
    let inner_layout = if compact {
        egui::Layout::left_to_right(egui::Align::Center).with_main_align(egui::Align::Center)
    } else {
        egui::Layout::top_down(egui::Align::Center)
    };
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(rect.shrink(10.0))
            .layout(inner_layout),
        |ui| {
            if compact {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(ui_kit::t!("Drop another file here, or", "把其他文件拖到这里,或"))
                        .size(theme::fs_px(12.5))
                        .color(p.text2),
                );
                pick = theme::button(ui, ui_kit::t!("Choose file", "选择文件"), theme::BtnKind::Secondary).clicked();
            } else {
                let (ir, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
                crate::icons::paint_icon(
                    ui.painter(),
                    &crate::icons::UPLOAD,
                    ir.center(),
                    18.0,
                    if over { p.accent } else { p.muted },
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(ui_kit::t!("Drop a file here to hash", "把文件拖到这里计算摘要"))
                        .size(theme::fs_px(12.5))
                        .color(p.text2),
                );
                ui.add_space(8.0);
                pick = theme::button(ui, ui_kit::t!("Choose file", "选择文件"), theme::BtnKind::Primary).clicked();
            }
        },
    );
    // 指针落在本区且有文件放下:第一个带路径的文件
    let dropped: Option<std::path::PathBuf> =
        ui.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
    if let Some(path) = dropped.filter(|_| pointer_in_zone) {
        actions.push(TabAction::HashFile {
            tab_id: tab_id.clone(),
            path,
        });
    }
    if pick {
        actions.push(TabAction::HashPickFile { tab_id: tab_id.clone() });
    }

    let Some(f) = t.file.as_mut() else {
        return;
    };
    let path: std::path::PathBuf = f.path.clone().into();
    ui.add_space(6.0);
    let (cancel, redo, clear) = draw_file_state(ui, f, &mut t.upper, wide, actions);
    if cancel {
        t.cancel();
    }
    if clear {
        t.file = None;
    }
    if redo {
        actions.push(TabAction::HashFile { tab_id, path });
    }
}

/// 文件状态区:头部(文件名/大小/操作)+ 进度或结果。返回 (取消, 重新计算, 清除)
fn draw_file_state(
    ui: &mut egui::Ui,
    f: &FileHash,
    upper: &mut bool,
    wide: f32,
    actions: &mut Vec<TabAction>,
) -> (bool, bool, bool) {
    let p = theme::c();
    let running = f.running.is_some();
    let mut clicked = [false; 3];
    // 头部:文件名 + 大小在左,操作在右(计算中=取消;其余=重新计算 + 清除)
    ui.horizontal(|ui| {
        ui.label(RichText::new(&f.name).size(theme::fs_px(13.0)).color(p.text));
        ui.label(
            RichText::new(crate::app::fmt_bytes(f.total.max(f.done)))
                .size(theme::fs_px(11.5))
                .color(p.muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            if running {
                clicked[0] = theme::button(ui, ui_kit::t!("Cancel", "取消"), theme::BtnKind::Secondary).clicked();
            } else {
                clicked[2] = theme::button(ui, ui_kit::t!("Clear", "清除"), theme::BtnKind::Secondary).clicked();
                clicked[1] = theme::button(ui, ui_kit::t!("Recompute", "重新计算"), theme::BtnKind::Secondary).clicked();
            }
        });
    });
    ui.add_space(4.0);
    ui.label(RichText::new(&f.path).size(theme::fs_px(11.0)).color(p.muted));

    if running {
        ui.horizontal(|ui| {
            theme::progress_bar(ui, f.done, f.total, 260.0);
            ui.label(
                RichText::new(progress_text(f.done, f.total))
                    .size(theme::fs_px(11.5))
                    .color(p.muted),
            );
        });
    } else if let Some(e) = &f.error {
        ui.label(
            RichText::new(ui_kit::tf!("Read failed: {e}", "读取失败:{e}"))
                .size(theme::fs_px(12.0))
                .color(p.red),
        );
    } else if f.cancelled {
        ui.label(RichText::new(ui_kit::t!("Cancelled", "已取消")).size(theme::fs_px(12.0)).color(p.muted));
    } else {
        let mut shown = digest_block(&f.digests, *upper, true);
        digest_box(ui, "hash-file-out", &mut shown, wide, 5);
        let plain = digest_block(&f.digests, *upper, false);
        digest_actions(ui, &f.digests, upper, &plain, actions);
    }
    (clicked[0], clicked[1], clicked[2])
}

fn progress_text(done: u64, total: u64) -> String {
    if total > 0 {
        format!(
            "{:.0}%  ·  {} / {}",
            done as f32 / total as f32 * 100.0,
            crate::app::fmt_bytes(done),
            crate::app::fmt_bytes(total)
        )
    } else {
        format!("{}…", crate::app::fmt_bytes(done))
    }
}

// ---------------------------------------------------------------- JWT

/// JWT 解码与验签的页面状态。解码/验签结果按输入缓存,输入变了才重算
#[derive(Default, Clone)]
pub struct JwtTool {
    pub token: String,
    /// HS 系列填共享密钥,RS/PS/ES/EdDSA 填 PEM 公钥;为空 = 不验签
    pub key: String,
    last_token: String,
    last_key: String,
    decoded: Option<shujing_core::jwt::DecodedJwt>,
    decode_error: Option<String>,
    /// None = 没验(密钥为空,或令牌解不开)
    verify: Option<Result<shujing_core::jwt::VerifyResult, String>>,
}

impl JwtTool {
    /// 输入变了才重新解码、重新验签
    fn refresh(&mut self) {
        let (tok, key) = (self.token.trim().to_string(), self.key.trim().to_string());
        if tok == self.last_token && key == self.last_key {
            return;
        }
        (self.last_token, self.last_key) = (tok.clone(), key.clone());
        self.decoded = None;
        self.decode_error = None;
        if !tok.is_empty() {
            match shujing_core::jwt::decode(&tok) {
                Ok(j) => self.decoded = Some(j),
                Err(e) => self.decode_error = Some(e),
            }
        }
        // 密钥为空就是没验:不给任何"签名有效/无效"的结论
        self.verify = match (&self.decoded, key.is_empty()) {
            (Some(j), false) => Some(shujing_core::jwt::verify(j, &key)),
            _ => None,
        };
    }
}

/// 毫秒 → 人话时长(天 / 小时分 / 分秒 / 秒)
fn human_duration(ms: i64) -> String {
    let s = ms / 1000;
    if s >= 86_400 {
        ui_kit::tf!("{}d", "{} 天", s / 86_400)
    } else if s >= 3600 {
        ui_kit::tf!("{}h {}m", "{} 小时 {} 分", s / 3600, s % 3600 / 60)
    } else if s >= 60 {
        ui_kit::tf!("{}m {}s", "{} 分 {} 秒", s / 60, s % 60)
    } else {
        ui_kit::tf!("{}s", "{} 秒", s)
    }
}

/// 图标 + 文字的状态标记。不用 ● ✓ 之类字符:字体回退会把行高撑乱(批次90 踩过)
fn status(
    ui: &mut egui::Ui,
    icon: &crate::icons::Icon,
    color: egui::Color32,
    text: impl Into<String>,
) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
    crate::icons::paint_icon(ui.painter(), icon, r.center(), 14.0, color);
    ui.label(RichText::new(text).size(theme::fs_px(12.0)).color(color));
}

/// 一段内容的展示块:标题行(名称 + 备注 + 右侧"复制")+ 等宽框
#[allow(clippy::too_many_arguments)]
fn jwt_part(
    ui: &mut egui::Ui,
    title: &str,
    note: &str,
    id: &str,
    text: &mut String,
    width: f32,
    rows: usize,
    actions: &mut Vec<TabAction>,
) {
    let p = theme::c();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            RichText::new(title)
                .size(theme::fs_px(11.0))
                .strong()
                .color(p.muted),
        );
        if !note.is_empty() {
            ui.label(RichText::new(note).size(theme::fs_px(11.0)).color(p.muted));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::mini_text_button(ui, ui_kit::t!("Copy", "复制"), p.text2).0 {
                actions.push(TabAction::CopyToClipboard {
                    text: text.clone(),
                    toast: copied().into(),
                });
            }
        });
    });
    ui.add_space(2.0);
    theme::code_box(
        ui,
        id,
        text,
        theme::fit_width(width, ui.available_width()),
        rows,
        "",
    );
}

/// payload 里的时间声明,一声明一行(本地时间;悬停看原始秒数)
fn jwt_time_claims(ui: &mut egui::Ui, claims: &[shujing_core::jwt::TimeClaim]) {
    let p = theme::c();
    if claims.is_empty() {
        return;
    }
    ui.add_space(12.0);
    ui.label(
        RichText::new(ui_kit::t!("Time claims", "时间声明"))
            .size(theme::fs_px(11.0))
            .strong()
            .color(p.muted),
    );
    ui.add_space(4.0);
    for c in claims {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new(c.name).font(theme::mono(12.0)).color(p.text2));
            ui.add(
                egui::Label::new(
                    RichText::new(&c.local)
                        .font(theme::mono(11.5))
                        .color(p.text),
                )
                .sense(egui::Sense::hover()),
            )
            .on_hover_text(ui_kit::tf!("{} (s)", "{} (秒)", c.ts));
        });
    }
}

/// JWT 解码与验签。解码 ≠ 可信:没验签时状态行明说"内容可被伪造"
fn draw_jwt(ui: &mut egui::Ui, t: &mut JwtTool, wide: f32, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    tool_header(
        ui,
        "JWT",
        &ui_kit::t!("Decode header/payload, verify signature (HS/RS/PS/ES/EdDSA)", "解码 header / payload,验签(HS / RS / PS / ES / EdDSA)").to_string(),
    );
    ui.add_space(8.0);
    theme::form_field_multiline(ui, ui_kit::t!("Token", "令牌"), "jwt-token", &mut t.token, wide, 3);
    t.refresh();

    let Some(jwt) = &t.decoded else {
        ui.add_space(6.0);
        let text = t.decode_error.as_deref().unwrap_or(
            ui_kit::t!(
                "Paste a JWT (three dot-separated parts starting with eyJ) to split header, payload and signature",
                "粘贴 JWT(eyJ 开头的三段式)后自动拆开 header、payload 与签名",
            ),
        );
        let color = if t.decode_error.is_some() { p.red } else { p.muted };
        ui.label(RichText::new(text).size(theme::fs_px(12.0)).color(color));
        return;
    };

    // 摘要行:算法 + 验签状态 + 有效期
    let unsigned = jwt.alg == "none";
    let now_ms = chrono::Local::now().timestamp_millis();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(14.0, 6.0);
        ui.label(
            RichText::new(&jwt.alg)
                .font(theme::mono(12.5))
                .strong()
                .color(if unsigned { p.orange } else { p.text }),
        );
        match &t.verify {
            // 没验签就不给"可信"的暗示
            None if unsigned => status(
                ui,
                &crate::icons::TRIANGLE_ALERT,
                p.orange,
                ui_kit::t!("Unsigned: anyone can forge its contents", "未签名:任何人都能伪造其内容"),
            ),
            None => status(
                ui,
                &crate::icons::INFO,
                p.muted,
                ui_kit::t!("Signature not verified: the content below can be forged", "未验证签名:以下内容可被伪造"),
            ),
            Some(Ok(shujing_core::jwt::VerifyResult::Valid)) => {
                status(ui, &crate::icons::CIRCLE_CHECK, p.green, ui_kit::t!("Valid signature", "签名有效"))
            }
            Some(Ok(shujing_core::jwt::VerifyResult::Invalid)) => status(
                ui,
                &crate::icons::CIRCLE_X,
                p.red,
                ui_kit::t!("Invalid signature: wrong key, or the content was modified", "签名无效:密钥不对,或内容被改过"),
            ),
            Some(Ok(shujing_core::jwt::VerifyResult::Unsupported(m))) => {
                status(ui, &crate::icons::TRIANGLE_ALERT, p.orange, m.clone())
            }
            Some(Err(e)) => status(ui, &crate::icons::TRIANGLE_ALERT, p.orange, e.clone()),
        }
        match shujing_core::jwt::validity(&jwt.payload, now_ms) {
            shujing_core::jwt::Validity::NoExpiry => {
                status(ui, &crate::icons::INFO, p.muted, ui_kit::t!("No expiry set", "未设置过期时间"))
            }
            shujing_core::jwt::Validity::NotYetValid(ms) => status(
                ui,
                &crate::icons::TRIANGLE_ALERT,
                p.orange,
                ui_kit::tf!("valid in {}", "{}后生效", human_duration(ms)),
            ),
            shujing_core::jwt::Validity::Expired(ms) => status(
                ui,
                &crate::icons::CIRCLE_X,
                p.red,
                ui_kit::tf!("expired {} ago", "已过期 {}", human_duration(ms)),
            ),
            shujing_core::jwt::Validity::Valid(ms) => status(
                ui,
                &crate::icons::CIRCLE_CHECK,
                p.green,
                ui_kit::tf!("expires in {}", "{}后过期", human_duration(ms)),
            ),
        }
    });

    // header 在左、payload 在右(宽时并排,窄了上下排);时间声明跟在 header 下面
    let mut header_text = serde_json::to_string_pretty(&jwt.header).unwrap_or_default();
    let mut payload_text = if jwt.payload_is_json {
        serde_json::to_string_pretty(&jwt.payload).unwrap_or_default()
    } else {
        jwt.payload.as_str().unwrap_or_default().to_string()
    };
    let payload_note = if jwt.payload_is_json { "" } else { ui_kit::t!("Not JSON", "非 JSON 文本") };
    let claims = shujing_core::jwt::time_claims(&jwt.payload);
    let header_rows = header_text.lines().count().clamp(3, 10);
    let payload_rows = payload_text.lines().count().clamp(3, 12);
    ui.add_space(4.0);
    if ui.available_width() >= 640.0 {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let left = 236.0;
            let origin = ui.cursor().min;
            ui.allocate_new_ui(
                egui::UiBuilder::new()
                    .max_rect(egui::Rect::from_min_size(
                        origin,
                        egui::vec2(left, f32::INFINITY),
                    ))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    jwt_part(ui, "HEADER", "", "jwt-header", &mut header_text, left, header_rows, actions);
                    jwt_time_claims(ui, &claims);
                },
            );
            // 两列都要各自包一层纵向子区域:horizontal 本身沿 x 排,
            // 直接往里画"标题行 + 框"会被排成一行
            let right = ui.available_width();
            let origin = ui.cursor().min;
            ui.allocate_new_ui(
                egui::UiBuilder::new()
                    .max_rect(egui::Rect::from_min_size(
                        origin,
                        egui::vec2(right, f32::INFINITY),
                    ))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    jwt_part(ui, "PAYLOAD", payload_note, "jwt-payload", &mut payload_text, right, payload_rows, actions);
                },
            );
        });
    } else {
        let w = ui.available_width();
        jwt_part(ui, "HEADER", "", "jwt-header", &mut header_text, w, header_rows, actions);
        ui.add_space(6.0);
        jwt_part(ui, "PAYLOAD", payload_note, "jwt-payload", &mut payload_text, w, payload_rows, actions);
        jwt_time_claims(ui, &claims);
    }

    // 签名段原样展示
    ui.add_space(12.0);
    if jwt.signature_b64.is_empty() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new(ui_kit::t!("Signature", "签名")).size(theme::fs_px(11.0)).strong().color(p.muted));
            ui.label(RichText::new(ui_kit::t!("No signature part", "没有签名段")).size(theme::fs_px(11.0)).color(p.muted));
        });
    } else {
        let mut sig = jwt.signature_b64.clone();
        let note = ui_kit::tf!("base64url · {} bytes", "base64url · {} 字节", jwt.signature.len());
        let w = ui.available_width();
        // 签名是一整行长文本:按框内每行放得下的字符数估折行数(HS 一行,RS 要三四行)
        let per_line = ((w - 24.0) / 7.5).max(20.0);
        let rows = ((sig.len() as f32 / per_line).ceil() as usize).clamp(2, 8);
        jwt_part(ui, ui_kit::t!("Signature", "签名"), &note, "jwt-sig", &mut sig, w, rows, actions);
    }

    // 验签:填了密钥/公钥即自动验
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(RichText::new(ui_kit::t!("Verify", "验签")).size(theme::fs_px(11.0)).strong().color(p.muted));
        ui.label(
            RichText::new(ui_kit::t!(
                "HS: shared secret; RS / PS / ES / EdDSA: PEM public key. Signature is verified as you type",
                "HS 系列填共享密钥;RS / PS / ES / EdDSA 填 PEM 公钥。填入即自动验签",
            ))
                .size(theme::fs_px(11.0))
                .color(p.muted),
        );
    });
    ui.add_space(2.0);
    theme::form_field_multiline(ui, ui_kit::t!("Key / public key", "密钥 / 公钥"), "jwt-key", &mut t.key, wide, 3);
}

// ---------------------------------------------------------------- Cron

/// Cron 页状态:表达式输入,解析结果按输入缓存;触发列表每帧从当前时刻算
#[derive(Default, Clone)]
pub struct CronTool {
    pub expr: String,
    /// 常用表达式下拉的选中下标(仅 UI 态)
    pub preset: usize,
    last_expr: String,
    parsed: Option<Result<shujing_core::cron::Cron, String>>,
}

const CRON_PRESETS: [&str; 12] = [
    // 标准 5 段
    "*/5 * * * *",
    "0 * * * *",
    "30 2 * * *",
    "0 9 * * 1-5",
    "0 0 1 * *",
    "0 0 1 1 *",
    // Quartz 6/7 段(秒级;日/周一个受限一个 ?;周 1=SUN..7=SAT)
    "0/15 * * * * ?",
    "0 30 9 ? * MON-FRI",
    "0 0 9 ? * MON-FRI",
    "0 59 23 L * ?",
    "0 0 12 15W * ?",
    "0 0 17 ? * 6#3",
];

impl CronTool {
    /// 输入变了才重新解析(触发列表依赖时钟,每帧现算)
    fn refresh(&mut self) {
        let e = self.expr.trim().to_string();
        if e == self.last_expr {
            return;
        }
        self.last_expr = e.clone();
        self.parsed = Some(if e.is_empty() {
            Err(ui_kit::t!("Enter a cron expression (min hour day month weekday)", "输入 cron 表达式(分 时 日 月 周)").into())
        } else {
            shujing_core::cron::parse(&e).map_err(|err| err)
        });
    }
}

/// 毫秒 → 人话时长(与哈希页共用的口径)
fn human_duration_ms(ms: i64) -> String {
    let s = ms / 1000;
    if s >= 86_400 {
        ui_kit::tf!("{}d {}h", "{} 天 {} 小时", s / 86_400, s % 86_400 / 3600)
    } else if s >= 3600 {
        ui_kit::tf!("{}h {}m", "{} 小时 {} 分", s / 3600, s % 3600 / 60)
    } else if s >= 60 {
        ui_kit::tf!("{}m {}s", "{} 分 {} 秒", s / 60, s % 60)
    } else {
        ui_kit::tf!("{}s", "{} 秒", s)
    }
}

/// Cron 解析与下次触发预演
fn draw_cron(
    ui: &mut egui::Ui,
    t: &mut CronTool,
    _wide: f32,
    actions: &mut Vec<TabAction>,
) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("Cron Expression", "Cron 表达式").to_string(),
        &ui_kit::t!("5-field and Quartz 6/7-field, next triggers previewed", "5 段与 Quartz 6/7 段,触发时刻预演").to_string(),
    );
    ui.add_space(8.0);
    theme::form_row(ui, ui_kit::t!("Expression", "表达式"), |ui| {
        ui.horizontal(|ui| {
            theme::field_hint(ui, "cron-expr", &mut t.expr, 320.0, false, ui_kit::t!(
                "min hour dom month dow (5) or sec min hour dom month dow [year] (Quartz)",
                "5 段(分 时 日 月 周)或 Quartz 6/7 段(秒 分 时 日 月 周 [年])",
            ));
            // 常用表达式下拉:选中即填入输入框
            let sel = if t.expr.trim().is_empty() {
                ui_kit::t!("Common expressions", "常用表达式").to_string()
            } else {
                t.expr.trim().to_string()
            };
            let opts: Vec<(String, String)> = CRON_PRESETS
                .iter()
                .map(|e| (e.to_string(), e.to_string()))
                .chain(std::iter::once(("__none".into(), ui_kit::t!("Common expressions", "常用表达式").into())))
                .collect();
            if let Some(v) = theme::select(ui, "cron-preset", &sel, &opts, 150.0) {
                if v != "__none" {
                    t.expr = v;
                }
            }
        })
    });
    t.refresh();

    match &t.parsed {
        None => {}
        Some(Err(e)) => {
            ui.add_space(6.0);
            ui.label(RichText::new(e).size(theme::fs_px(12.0)).color(p.red));
        }
        Some(Ok(c)) => {
            // 人话描述
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(
                    RichText::new(c.describe())
                        .size(theme::fs_px(13.5))
                        .strong()
                        .color(p.text),
                );
                let d = c.describe();
                if theme::mini_text_button(ui, ui_kit::t!("Copy description", "复制描述"), p.text2).0 {
                    actions.push(TabAction::CopyToClipboard {
                        text: d,
                        toast: copied().into(),
                    });
                }
            });
            // 接下来几次触发(每次渲染按当前时刻现算)
            ui.add_space(12.0);
            ui.label(
                RichText::new(ui_kit::t!("Next 6 fires", "接下来 6 次触发"))
                    .size(theme::fs_px(11.0))
                    .strong()
                    .color(p.muted),
            );
            ui.add_space(4.0);
            let now_local = chrono::Local::now();
            let now = now_local.naive_local();
            let now_ms = now.and_utc().timestamp_millis();
            for fire in c.next_n(now, 6) {
                let fire_ms = fire.and_utc().timestamp_millis();
                let wd = [
                    ui_kit::t!("Sun", "周日"),
                    ui_kit::t!("Mon", "周一"),
                    ui_kit::t!("Tue", "周二"),
                    ui_kit::t!("Wed", "周三"),
                    ui_kit::t!("Thu", "周四"),
                    ui_kit::t!("Fri", "周五"),
                    ui_kit::t!("Sat", "周六"),
                ][fire.weekday().num_days_from_sunday() as usize];
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.label(
                        RichText::new(fire.format("%Y-%m-%d %H:%M").to_string())
                            .font(theme::mono(12.5))
                            .color(p.text),
                    );
                    ui.label(RichText::new(wd).size(theme::fs_px(11.5)).color(p.text2));
                    ui.label(
                        RichText::new(ui_kit::tf!("in {}", "{}后", human_duration_ms(fire_ms - now_ms)))
                            .size(theme::fs_px(11.5))
                            .color(p.muted),
                    );
                });
            }
            ui.add_space(8.0);
            ui.label(
                RichText::new(ui_kit::t!(
                    "Previewed in the local timezone; 5-field crontab (@macros) and 6/7-field Quartz (sec min hour dom month dow [year]; ? = no constraint; dow 1=SUN..7=SAT; L/W/# supported)",
                    "按本机时区预演;5 段 crontab(@宏)与 6/7 段 Quartz(秒 分 时 日 月 周 [年];? 表示不约束;周 1=周日..7=周六;支持 L/W/#)",
                ))
                    .size(theme::fs_px(11.0))
                    .color(p.muted),
            );
        }
    }
}

// ---------------------------------------------------------------- 正则

/// 常用正则:(显示名, 表达式)。下拉值是表达式本身,改名不影响选中
fn regex_presets() -> [(&'static str, &'static str); 6] {
    [
        (ui_kit::t!("Email", "邮箱"), r"[\w.+-]+@[\w-]+\.[\w.]+"),
        ("IPv4", r"\b(?:\d{1,3}\.){3}\d{1,3}\b"),
        ("URL", r"https?://[\w.-]+(?:/[^\s]*)?"),
        (ui_kit::t!("CN Mobile", "手机号"), r"\b1[3-9]\d{9}\b"),
        (ui_kit::t!("Date", "日期"), r"\d{4}-\d{2}-\d{2}"),
        (ui_kit::t!("HTML Tag", "HTML 标签"), r"</?[a-zA-Z][^>]*>"),
    ]
}

/// 正则页状态:表达式/flags/文本/替换串,结果按全部输入缓存
#[derive(Default, Clone)]
pub struct RegexTool {
    pub pattern: String,
    /// 大小写不敏感 / ^$ 匹配每行 / . 匹配换行
    pub flag_i: bool,
    pub flag_m: bool,
    pub flag_s: bool,
    pub text: String,
    pub replacement: String,
    /// 预设下拉的选中下标(仅 UI 态)
    pub preset: usize,
    last: (String, bool, bool, bool, String),
    result: Option<Result<shujing_core::regex_tool::RegexResult, String>>,
}

impl RegexTool {
    /// 任一输入变了才重跑
    fn refresh(&mut self) {
        let key = (
            self.pattern.clone(),
            self.flag_i,
            self.flag_m,
            self.flag_s,
            self.text.clone(),
        );
        if key == self.last {
            return;
        }
        self.last = key.clone();
        let flags = self.flag_i as u8 * shujing_core::regex_tool::FLAG_I
            | self.flag_m as u8 * shujing_core::regex_tool::FLAG_M
            | self.flag_s as u8 * shujing_core::regex_tool::FLAG_S;
        self.result = Some(if self.pattern.trim().is_empty() {
            Err(ui_kit::t!("Enter a regex", "输入正则表达式").into())
        } else {
            shujing_core::regex_tool::run(&self.pattern, flags, &self.text, &self.replacement)
        });
    }
}

/// 正则测试:匹配列表 + 替换预览。环视/回引这类语法 regex 引擎不支持,
/// 编译错误原样展示;替换语法是 $0/$1/${name}
fn draw_regex(
    ui: &mut egui::Ui,
    t: &mut RegexTool,
    wide: f32,
    actions: &mut Vec<TabAction>,
) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("Regex Tester", "正则测试").to_string(),
        &ui_kit::t!("Match list and replacement preview, flags i/m/s", "匹配列表与替换预览,支持 i/m/s 标志").to_string(),
    );
    ui.add_space(8.0);
    theme::form_row(ui, ui_kit::t!("Pattern", "表达式"), |ui| {
        ui.horizontal(|ui| {
            theme::field_hint(ui, "regex-pat", &mut t.pattern, 300.0, false, r"\d{4}-\d{2}");
            let sel = if t.pattern.trim().is_empty() {
                ui_kit::t!("Common patterns", "常用正则").to_string()
            } else {
                t.pattern.trim().to_string()
            };
            let opts: Vec<(String, String)> = regex_presets()
                .iter()
                .map(|(n, e)| (e.to_string(), format!("{n}  {e}")))
                .chain(std::iter::once(("__none".into(), ui_kit::t!("Common patterns", "常用正则").into())))
                .collect();
            if let Some(v) = theme::select(ui, "regex-preset", &sel, &opts, 190.0) {
                if v != "__none" {
                    if let Some((_, e)) = regex_presets().iter().find(|(_, e)| *e == v) {
                        t.pattern = e.to_string();
                    }
                }
            }
        })
    });
    theme::form_row(ui, ui_kit::t!("Options", "选项"), |ui| {
        ui.horizontal(|ui| {
            theme::checkbox(ui, &mut t.flag_i, ui_kit::t!("Ignore case", "忽略大小写"));
            theme::checkbox(ui, &mut t.flag_m, ui_kit::t!("^ $ match line boundaries", "^ $ 匹配每行"));
            theme::checkbox(ui, &mut t.flag_s, ui_kit::t!(". matches newline", ". 匹配换行"));
        })
    });
    theme::form_field_multiline(ui, ui_kit::t!("Test text", "测试文本"), "regex-text", &mut t.text, wide, 4);
    t.refresh();

    match &t.result {
        None => {}
        Some(Err(e)) => {
            ui.add_space(6.0);
            ui.label(RichText::new(e).size(theme::fs_px(12.0)).color(p.red));
        }
        Some(Ok(r)) => {
            ui.add_space(6.0);
            ui.label(
                RichText::new(ui_kit::tf!("{} matches", "{} 处匹配", r.matches.len()))
                    .size(theme::fs_px(12.5))
                    .strong()
                    .color(if r.matches.is_empty() { p.muted } else { p.accent }),
            );
            // 匹配列表:位置用字符偏移,与编辑器/向量口径一致;
            // 列表行距收紧(全局 6 对列表太松)
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            let show = r.matches.iter().take(50).enumerate();
            for (i, m) in show {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(
                        RichText::new(format!("#{}", i + 1))
                            .font(theme::mono(11.5))
                            .color(p.muted),
                    );
                    ui.label(
                        RichText::new(crate::icons::clip(&m.text, 48))
                            .font(theme::mono(12.0))
                            .color(p.text),
                    );
                    ui.label(
                        RichText::new(format!("[{}..{}]", m.start, m.end))
                            .font(theme::mono(11.0))
                            .color(p.muted),
                    );
                });
                for (gi, g) in m.groups.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add_space(28.0);
                        ui.label(
                            RichText::new(format!("${}", gi + 1))
                                .font(theme::mono(11.0))
                                .color(p.muted),
                        );
                        match g {
                            Some(g) => ui.label(
                                RichText::new(crate::icons::clip(g, 48))
                                    .font(theme::mono(11.5))
                                    .color(p.text2),
                            ),
                            None => ui.label(
                                RichText::new(ui_kit::t!("(excluded)", "(未参与)"))
                                    .size(theme::fs_px(11.0))
                                    .color(p.muted),
                            ),
                        };
                    });
                }
            }
            if r.matches.len() > 50 {
                ui.label(
                    RichText::new(ui_kit::tf!("… {} more not shown", "…其余 {} 处未列出", r.matches.len() - 50))
                        .size(theme::fs_px(11.0))
                        .color(p.muted),
                );
            }
            // 替换预览
            ui.add_space(12.0);
            theme::form_row(ui, ui_kit::t!("Replace with", "替换为"), |ui| {
                ui.horizontal(|ui| {
                    theme::field_hint(ui, "regex-repl", &mut t.replacement, 300.0, false, ui_kit::t!("$1 or ${name}", "$1 或 ${name}"));
                    if !t.replacement.is_empty() && !r.replaced.is_empty() {
                        if theme::mini_text_button(ui, ui_kit::t!("Copy result", "复制结果"), p.text2).0 {
                            actions.push(TabAction::CopyToClipboard {
                                text: r.replaced.clone(),
                                toast: copied().into(),
                            });
                        }
                    }
                })
            });
            if !t.replacement.is_empty() {
                let mut shown = r.replaced.clone();
                theme::form_row(ui, ui_kit::t!("Result", "结果"), |ui| {
                    theme::code_box(
                        ui,
                        "regex-replaced",
                        &mut shown,
                        theme::fit_width(wide, ui.available_width()),
                        4,
                        "",
                    )
                });
            }
            ui.add_space(8.0);
            ui.label(
                RichText::new(ui_kit::t!(
                    r"$0 whole match, $1..$9 groups, ${name} named group; lookaround/backrefs \1 unsupported",
                    r"替换引用:$0 全匹配、$1..$9 分组、${name} 命名组;环视/回引 \1 不受支持"
                ))
                    .size(theme::fs_px(11.0))
                    .color(p.muted),
            );
        }
    }
}

// ---------------------------------------------------------------- SM4

const SM4_MODES: [&str; 3] = ["ECB", "CBC", "CTR"];
const TEXT_FMTS: [&str; 3] = ["UTF-8", "Hex", "Base64"];

/// SM4 页状态。加密/解密、模式、密钥/IV(Hex)、输入输出格式;结果按全部输入缓存
#[derive(Clone)]
pub struct Sm4Tool {
    /// true=加密 false=解密
    pub encrypt: bool,
    /// 0 ECB / 1 CBC / 2 CTR
    pub mode: usize,
    /// 密钥与 IV,十六进制
    pub key: String,
    pub iv: String,
    pub input: String,
    /// 输入/输出格式:0 UTF-8 / 1 Hex / 2 Base64
    pub in_fmt: usize,
    pub out_fmt: usize,
    last: (bool, usize, String, String, String, usize, usize),
    result: Option<Result<String, String>>,
}

impl Default for Sm4Tool {
    fn default() -> Self {
        Sm4Tool {
            // 默认加密 + CBC(国密业务里最常见的组合),明文 UTF-8 进、密文 Hex 出
            encrypt: true,
            mode: 1,
            key: String::new(),
            iv: String::new(),
            input: String::new(),
            in_fmt: 0,
            out_fmt: 1,
            last: Default::default(),
            result: None,
        }
    }
}

impl Sm4Tool {
    fn text_fmt(i: usize) -> shujing_core::sm4_tool::TextFmt {
        match i {
            0 => shujing_core::sm4_tool::TextFmt::Utf8,
            1 => shujing_core::sm4_tool::TextFmt::Hex,
            _ => shujing_core::sm4_tool::TextFmt::Base64,
        }
    }

    fn mode_of(i: usize) -> shujing_core::sm4_tool::Mode {
        match i {
            0 => shujing_core::sm4_tool::Mode::Ecb,
            1 => shujing_core::sm4_tool::Mode::Cbc,
            _ => shujing_core::sm4_tool::Mode::Ctr,
        }
    }

    /// 任一输入变了才重算
    fn refresh(&mut self) {
        use shujing_core::sm4_tool as sm4;
        let key = (
            self.encrypt,
            self.mode,
            self.key.clone(),
            self.iv.clone(),
            self.input.clone(),
            self.in_fmt,
            self.out_fmt,
        );
        if key == self.last {
            return;
        }
        self.last = key;
        let mode = Self::mode_of(self.mode);
        let run = || -> Result<String, String> {
            let key = sm4::parse_hex16(&self.key, ui_kit::t!("Key", "密钥"))?;
            let iv_buf = if mode.needs_iv() {
                Some(sm4::parse_hex16(&self.iv, "IV")?)
            } else {
                None
            };
            let iv = iv_buf.as_ref();
            let bytes = sm4::decode_text(Self::text_fmt(self.in_fmt), &self.input)?;
            let out = if self.encrypt {
                sm4::encrypt(mode, &key, iv, &bytes)?
            } else {
                sm4::decrypt(mode, &key, iv, &bytes)?
            };
            sm4::encode_text(Self::text_fmt(self.out_fmt), &out)
        };
        self.result = Some(run());
    }
}

/// 下拉框:返回选中的下标(值就是下标的十进制字符串)
fn fmt_select(ui: &mut egui::Ui, id: &str, names: &[&str], selected: &mut usize) {
    let opts: Vec<(String, String)> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (i.to_string(), n.to_string()))
        .collect();
    if let Some(v) = theme::select(ui, id, &selected.to_string(), &opts, 110.0) {
        if let Ok(i) = v.parse() {
            *selected = i;
        }
    }
}

/// 国密 SM4 加解密:ECB/CBC(PKCS#7)与 CTR;输入即输出
fn draw_sm4(ui: &mut egui::Ui, t: &mut Sm4Tool, wide: f32, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("SM4", "SM4 国密").to_string(),
        &ui_kit::t!("ECB/CBC + PKCS7 padding, CTR stream mode", "ECB/CBC + PKCS7 填充,CTR 流模式").to_string(),
    );
    ui.add_space(8.0);
    let dirs = [ui_kit::t!("Encrypt", "加密"), ui_kit::t!("Decrypt", "解密")];
    let before = usize::from(!t.encrypt);
    let mut dir = before;
    tool_tabs(ui, &dirs, &mut dir);
    // 切换方向时把输入/输出格式换成顺手的默认(加密:文本→Hex;解密:Hex→文本)
    if dir != before {
        t.encrypt = dir == 0;
        t.in_fmt = if t.encrypt { 0 } else { 1 };
        t.out_fmt = if t.encrypt { 1 } else { 0 };
    }
    let mode = Sm4Tool::mode_of(t.mode);
    theme::form_row(ui, ui_kit::t!("Parameters", "参数"), |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(ui_kit::t!("Mode", "模式")).size(theme::fs_px(11.5)).color(p.muted));
            fmt_select(ui, "sm4-mode", &SM4_MODES, &mut t.mode);
            ui.label(RichText::new(ui_kit::t!("Input", "输入")).size(theme::fs_px(11.5)).color(p.muted));
            fmt_select(ui, "sm4-in", &TEXT_FMTS, &mut t.in_fmt);
            ui.label(RichText::new(ui_kit::t!("Output", "输出")).size(theme::fs_px(11.5)).color(p.muted));
            fmt_select(ui, "sm4-out", &TEXT_FMTS, &mut t.out_fmt);
        })
    });
    theme::form_row(ui, ui_kit::t!("Key", "密钥"), |ui| {
        ui.horizontal(|ui| {
            theme::field_hint(ui, "sm4-key", &mut t.key, 300.0, false, ui_kit::t!("16 bytes, 32 hex chars", "16 字节,32 个十六进制字符"));
            if theme::button(ui, ui_kit::t!("Random", "随机"), theme::BtnKind::Secondary).clicked() {
                t.key = shujing_core::sm4_tool::random_hex16();
            }
        })
    });
    if mode.needs_iv() {
        theme::form_row(ui, "IV", |ui| {
            ui.horizontal(|ui| {
                theme::field_hint(ui, "sm4-iv", &mut t.iv, 300.0, false, ui_kit::t!("16 bytes, 32 hex chars", "16 字节,32 个十六进制字符"));
                if theme::button(ui, ui_kit::t!("Random", "随机"), theme::BtnKind::Secondary).clicked() {
                    t.iv = shujing_core::sm4_tool::random_hex16();
                }
            })
        });
    }
    let in_label = if t.encrypt { ui_kit::t!("Plaintext", "明文") } else { ui_kit::t!("Ciphertext", "密文") };
    theme::form_field_multiline(ui, in_label, "sm4-in", &mut t.input, wide, 4);
    t.refresh();

    match &t.result {
        None => {}
        Some(Err(e)) => {
            ui.add_space(6.0);
            ui.label(RichText::new(e).size(theme::fs_px(12.0)).color(p.red));
        }
        Some(Ok(out)) => {
            let mut shown = out.clone();
            ui.add_space(6.0);
            theme::form_row(ui, if t.encrypt { ui_kit::t!("Ciphertext", "密文") } else { ui_kit::t!("Plaintext", "明文") }, |ui| {
                theme::code_box(
                    ui,
                    "sm4-out",
                    &mut shown,
                    theme::fit_width(wide, ui.available_width()),
                    4,
                    "",
                )
            });
            button_row(ui, |ui| {
                let plain = out.clone();
                if theme::button(ui, ui_kit::t!("Copy output", "复制输出"), theme::BtnKind::Secondary).clicked() {
                    actions.push(TabAction::CopyToClipboard {
                        text: plain.clone(),
                        toast: copied().into(),
                    });
                }
                if theme::button(ui, ui_kit::t!("Output → input", "输出变输入"), theme::BtnKind::Secondary).clicked()
                    && !plain.is_empty()
                {
                    t.input = plain;
                }
            });
        }
    }
    ui.add_space(6.0);
    ui.label(
        RichText::new(ui_kit::t!(
            "Chinese standard SM4 (GB/T 32907-2016). ECB/CBC use PKCS#7 padding; CTR is a stream mode with no padding. If the decrypted output is not valid UTF-8, switch the output format to Hex",
            "国密 SM4(GB/T 32907-2016)。ECB/CBC 用 PKCS#7 填充,CTR 为流式不填充;解密结果不是合法 UTF-8 时请把输出格式切到 Hex",
        ))
            .size(theme::fs_px(11.0))
            .color(p.muted),
    );
}


// ---------------------------------------------------------------- 测试数据造假器

const FK_FMTS: [&str; 3] = ["JSON", "CSV", "SQL(INSERT)"];

/// 字段表的一行:列名 + 类型(ALL_KINDS 下标)+ 唯一开关 + 参数文本。
/// 参数语义随类型:Int `0..100` / Decimal `0..100@2`(小数位,省略=2)/
/// Date·Timestamp `起..止`(YYYY-MM-DD)/ Enum 逗号分隔 / Fixed 原文;
/// 其余类型无参数(输入框禁用)
#[derive(Default, Clone, PartialEq)]
pub struct FkField {
    pub name: String,
    pub kind: usize,
    pub unique: bool,
    pub param: String,
}

/// 造假器页状态:行数/种子/表名/格式 + 字段表;结果按全部输入缓存,输入即算
#[derive(Clone)]
pub struct FakerTool {
    pub table: String,
    pub rows: String,
    pub seed: String,
    /// 0 JSON / 1 CSV / 2 SQL(INSERT)
    pub fmt: usize,
    pub fields: Vec<FkField>,
    /// 预设下拉的选中下标(0=自定义,仅 UI 态)
    pub preset: usize,
    last: (String, String, String, usize, Vec<FkField>),
    result: Option<Result<String, String>>,
}

impl Default for FakerTool {
    fn default() -> Self {
        let mk = |n: &str, k: usize, u: bool, p: &str| FkField {
            name: n.into(),
            kind: k,
            unique: u,
            param: p.into(),
        };
        FakerTool {
            table: "users".into(),
            rows: "20".into(),
            seed: "42".into(),
            fmt: 0,
            fields: vec![
                mk(ui_kit::t!("Name", "姓名"), 0, false, ""),
                mk(ui_kit::t!("Phone", "手机号"), 1, true, ""),
                mk(ui_kit::t!("Registered At", "注册时间"), 7, false, "2024-01-01..2026-12-31"),
            ],
            preset: 0,
            last: Default::default(),
            result: None,
        }
    }
}

/// 预设下拉的稳定值(不随语言变;显示名随语言走)。原来用显示名当值,
/// 英文模式下 position 按名字回查就对不上了——值与文案必须分开
const FK_PRESET_KEYS: [&str; 2] = ["__users", "__orders"];

fn fk_preset_name(i: usize) -> &'static str {
    match i {
        0 => ui_kit::t!("Users", "用户表"),
        _ => ui_kit::t!("Orders", "订单表"),
    }
}

/// 预设字段模板。字段名(= 生成的 schema)随界面语言走;枚举/固定文本是生成的
/// 数据内容,这个工具的定位就是中国区测试数据,保持中文
fn fk_preset_fields(preset: usize) -> Vec<FkField> {
    let mk = |n: &str, k: usize, u: bool, p: &str| FkField {
        name: n.into(),
        kind: k,
        unique: u,
        param: p.into(),
    };
    match preset {
        0 => vec![
            mk(ui_kit::t!("Name", "姓名"), 0, false, ""),
            mk(ui_kit::t!("Phone", "手机号"), 1, true, ""),
            mk(ui_kit::t!("ID Number", "身份证号"), 2, true, ""),
            mk(ui_kit::t!("Email", "邮箱"), 3, false, ""),
            mk(ui_kit::t!("Registered At", "注册时间"), 7, false, "2024-01-01..2026-12-31"),
            mk(ui_kit::t!("Balance", "余额"), 6, false, "0..100000@2"),
            mk(ui_kit::t!("Status", "状态"), 9, false, "活跃,冻结,注销"),
        ],
        _ => vec![
            mk(ui_kit::t!("Order No.", "订单号"), 4, true, ""),
            mk(ui_kit::t!("Amount", "金额"), 6, false, "1..9999@2"),
            mk(ui_kit::t!("Ordered At", "下单时间"), 8, false, "2026-01-01..2026-11-30"),
            mk(ui_kit::t!("Payment Method", "支付方式"), 9, false, "微信,支付宝,银行卡"),
            mk(ui_kit::t!("Source IP", "来源 IP"), 10, false, ""),
            mk(ui_kit::t!("Note", "备注"), 11, false, "正常订单"),
        ],
    }
}

/// 参数文本解析:两个数字 `a..b` 或单值 `a`(起止相同)
fn fk_parse_num_range(s: &str, what: &str) -> Result<(String, String), String> {
    match s.split_once("..") {
        Some((a, b)) => {
            a.trim().parse::<f64>().map_err(|_| ui_kit::tf!("{a} is not a number ({what})", "{a} 不是数字({what})"))?;
            b.trim().parse::<f64>().map_err(|_| ui_kit::tf!("{b} is not a number ({what})", "{b} 不是数字({what})"))?;
            Ok((a.trim().into(), b.trim().into()))
        }
        None => {
            s.trim().parse::<f64>().map_err(|_| ui_kit::tf!("{s} is not a number ({what})", "{s} 不是数字({what})"))?;
            Ok((s.trim().into(), s.trim().into()))
        }
    }
}

/// UI 字段行 → core Field。参数文本按类型解析;语法错误点名字段行号
fn fk_field_core(idx: usize, f: &FkField) -> Result<shujing_core::faker::Field, String> {
    use shujing_core::faker::Kind;
    let kind = shujing_core::faker::all_kinds()[f.kind].0;
    let mut cf = shujing_core::faker::Field {
        name: f.name.trim().to_string(),
        kind,
        unique: f.unique,
        ..Default::default()
    };
    let param = f.param.trim();
    let err = |msg: String| {
        ui_kit::tf!(
            "Field {}: '{}' - {}",
            "第 {} 个字段「{}」: {}",
            idx + 1,
            if f.name.trim().is_empty() { ui_kit::t!("(unnamed)", "(未命名)") } else { f.name.trim() },
            msg,
        )
    };
    match kind {
        Kind::Int => {
            let (a, b) = fk_parse_num_range(param, ui_kit::t!("integer", "整数"))
                .map_err(err)?;
            cf.int_range = (a.parse().map_err(|_| err(ui_kit::tf!("{a} is out of integer range", "{a} 超出整数范围")))?,
                            b.parse().map_err(|_| err(ui_kit::tf!("{b} is out of integer range", "{b} 超出整数范围")))?);
        }
        Kind::Decimal => {
            // 0..100@2:小数位写在 @ 后,省略=2
            let (body, dec) = match param.rsplit_once('@') {
                Some((b, d)) => (b.trim(), d.trim().parse::<u8>().map_err(|_| err(ui_kit::tf!(
                    "{d} is not a valid number of decimal places",
                    "{d} 不是小数位数",
                )))?),
                None => (param, 2),
            };
            let (a, b) = fk_parse_num_range(body, ui_kit::t!("decimal", "小数")).map_err(err)?;
            cf.dec_range = (
                a.parse().map_err(|_| err(ui_kit::tf!("{a} is out of decimal range", "{a} 超出小数范围")))?,
                b.parse().map_err(|_| err(ui_kit::tf!("{b} is out of decimal range", "{b} 超出小数范围")))?,
            );
            cf.decimals = dec.min(15);
        }
        Kind::Date | Kind::Timestamp => {
            let (a, b) = param.split_once("..").ok_or_else(|| err(ui_kit::t!(
                "Expected start..end, e.g. 2024-01-01..2024-12-31",
                "应为 起..止,如 2024-01-01..2024-12-31",
            ).into()))?;
            cf.date_from = a.trim().into();
            cf.date_to = b.trim().into();
        }
        Kind::Enum => {
            cf.choices = param
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
        Kind::Fixed => cf.fixed = f.param.clone(),
        _ => {}
    }
    Ok(cf)
}

impl FakerTool {
    /// 任一输入变了才重算
    fn refresh(&mut self) {
        let key = (
            self.table.clone(),
            self.rows.clone(),
            self.seed.clone(),
            self.fmt,
            self.fields.clone(),
        );
        if key == self.last {
            return;
        }
        self.last = key;
        self.result = Some(self.run());
    }

    fn run(&self) -> Result<String, String> {
        use shujing_core::faker as fk;
        let rows: usize = self
            .rows
            .trim()
            .parse()
            .map_err(|_| ui_kit::t!("Row count must be a non-negative integer", "行数应是非负整数").to_string())?;
        if rows == 0 {
            return Err(ui_kit::t!("Generate at least 1 row", "至少生成 1 行").into());
        }
        // 预览每帧渲染,行数给上限防卡顿
        if rows > 1000 {
            return Err(ui_kit::t!("Row limit is 1000; for more, insert first and extend in the database", "行数上限 1000,要更多请生成后落库再扩").into());
        }
        let seed: u64 = self
            .seed
            .trim()
            .parse()
            .map_err(|_| ui_kit::t!("Seed must be a non-negative integer", "种子应是非负整数").to_string())?;
        let fields = self
            .fields
            .iter()
            .enumerate()
            .map(|(i, f)| fk_field_core(i, f))
            .collect::<Result<Vec<_>, _>>()?;
        let table = fk::generate(&fields, rows, seed)?;
        match self.fmt {
            0 => Ok(fk::table_to_json(&table)),
            1 => Ok(fk::table_to_csv(&table)),
            _ => {
                let name = self.table.trim();
                if name.is_empty() {
                    return Err(ui_kit::t!("SQL output needs a table name", "SQL 输出需要表名").into());
                }
                Ok(fk::table_to_sql(&table, name))
            }
        }
    }
}

/// 参数框的占位提示(随语言走,所以返回 String)
fn fk_param_hint(kind: usize) -> String {
    match kind {
        5 => "0..100",
        6 => "0..100@2",
        7 | 8 => "2024-01-01..2024-12-31",
        9 => ui_kit::t!("Option A,Option B,Option C", "选项一,选项二,选项三"),
        11 => ui_kit::t!("Fixed text", "固定文本"),
        _ => ui_kit::t!("No parameter", "无参数"),
    }
    .to_string()
}

/// 测试数据造假器:字段表 + 行数/种子 + JSON/CSV/SQL 三种输出。输入即算,
/// 同种子输出逐字节一致
fn draw_faker(
    ui: &mut egui::Ui,
    t: &mut FakerTool,
    wide: f32,
    actions: &mut Vec<TabAction>,
) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("Test Data", "测试数据").to_string(),
        &ui_kit::t!("Seeded fake data: reproducible, valid formats", "种子可控的造假数据:可复现、格式合法").to_string(),
    );
    ui.add_space(8.0);
    theme::form_row(ui, ui_kit::t!("Output", "输出"), |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(ui_kit::t!("Rows", "行数")).size(theme::fs_px(11.5)).color(p.muted));
            theme::field_hint(ui, "fk-rows", &mut t.rows, 64.0, false, "20");
            ui.label(RichText::new(ui_kit::t!("Seed", "种子")).size(theme::fs_px(11.5)).color(p.muted));
            theme::field_hint(ui, "fk-seed", &mut t.seed, 90.0, false, "42");
            ui.label(RichText::new(ui_kit::t!("Format", "格式")).size(theme::fs_px(11.5)).color(p.muted));
            fmt_select(ui, "fk-fmt", &FK_FMTS, &mut t.fmt);
            if t.fmt == 2 {
                ui.label(RichText::new(ui_kit::t!("Table", "表名")).size(theme::fs_px(11.5)).color(p.muted));
                theme::field_hint(ui, "fk-table", &mut t.table, 120.0, false, "users");
            }
        })
    });
    theme::form_row(ui, ui_kit::t!("Preset", "预设"), |ui| {
        ui.horizontal(|ui| {
            let sel = if t.preset == 0 {
                ui_kit::t!("Custom", "自定义").to_string()
            } else {
                fk_preset_name(t.preset - 1).to_string()
            };
            let opts: Vec<(String, String)> = std::iter::once(("__none".to_string(), ui_kit::t!("Custom", "自定义").to_string()))
                .chain(
                    FK_PRESET_KEYS
                        .iter()
                        .enumerate()
                        .map(|(i, k)| (k.to_string(), fk_preset_name(i).to_string())),
                )
                .collect();
            if let Some(v) = theme::select(ui, "fk-preset", &sel, &opts, 150.0) {
                if v == "__none" {
                    t.preset = 0;
                } else if let Some(i) = FK_PRESET_KEYS.iter().position(|k| *k == v) {
                    t.preset = i + 1;
                    t.fields = fk_preset_fields(i);
                }
            }
        })
    });

    // 字段表:列头 + 每行(列名/类型/参数/唯一/删除);删除收集到行尾统一应用
    ui.add_space(6.0);
    let avail = ui.available_width();
    let (w_name, w_kind, w_del) = (110.0, 110.0, 28.0);
    let w_rest = avail - w_name - w_kind - w_del - 8.0 * 5.0;
    let w_param = (w_rest - 58.0).max(110.0);
    let head = |ui: &mut egui::Ui, w: f32, label: &str| {
        // 与数据行同一套宽度序列逐列 allocate,天然对齐
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 14.0), egui::Sense::hover());
        ui.painter().text(
            rect.left_top(),
            egui::Align2::LEFT_TOP,
            label,
            egui::FontId::proportional(theme::fs_px(10.5)),
            p.muted,
        );
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        head(ui, w_name, ui_kit::t!("Column", "列名"));
        head(ui, w_kind, ui_kit::t!("Type", "类型"));
        head(ui, w_param, ui_kit::t!("Parameter", "参数"));
        head(ui, 58.0, ui_kit::t!("Unique", "唯一"));
    });
    ui.add_space(2.0);
    ui.spacing_mut().item_spacing.y = 4.0;
    let kind_names: Vec<&str> =
        shujing_core::faker::all_kinds().iter().map(|(_, n)| *n).collect();
    let mut remove: Option<usize> = None;
    for (i, f) in t.fields.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            theme::field_hint(ui, &format!("fk-name-{i}"), &mut f.name, w_name, false, ui_kit::t!("Column", "列名"));
            fmt_select(ui, &format!("fk-kind-{i}"), &kind_names, &mut f.kind);
            let has_param = matches!(f.kind, 5..=9 | 11);
            theme::field_hint_en(
                ui,
                &format!("fk-param-{i}"),
                &mut f.param,
                w_param,
                false,
                &fk_param_hint(f.kind),
                has_param,
            );
            theme::checkbox(ui, &mut f.unique, "");
            if theme::button(ui, "✕", theme::BtnKind::Secondary).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        // 至少留一个字段(空表在 core 校验里报错,但 UI 上删光无从下手恢复)
        if t.fields.len() > 1 {
            t.fields.remove(i);
        }
    }
    if theme::button(ui, ui_kit::t!("+ Add field", "+ 添加字段"), theme::BtnKind::Secondary).clicked() {
        t.fields.push(FkField::default());
    }
    t.refresh();

    match &t.result {
        None => {}
        Some(Err(e)) => {
            ui.add_space(6.0);
            ui.label(RichText::new(e).size(theme::fs_px(12.0)).color(p.red));
        }
        Some(Ok(out)) => {
            let mut shown = out.clone();
            ui.add_space(6.0);
            theme::form_row(ui, ui_kit::t!("Preview", "预览"), |ui| {
                theme::code_box(
                    ui,
                    "fk-out",
                    &mut shown,
                    theme::fit_width(wide, ui.available_width()),
                    8,
                    "",
                )
            });
            button_row(ui, |ui| {
                let text = out.clone();
                if theme::button(ui, ui_kit::t!("Copy output", "复制输出"), theme::BtnKind::Secondary).clicked() {
                    actions.push(TabAction::CopyToClipboard { text, toast: copied().into() });
                }
            });
        }
    }
    ui.add_space(6.0);
    ui.label(
        RichText::new(ui_kit::t!(
            "Same seed gives byte-identical, reproducible output. All data is random and fictitious but format-valid, for dev/test filling only (ID numbers pass the GB 11643 checksum)",
            "种子固定则输出逐字节一致,可复现;数据均为随机虚构、格式合法,仅供开发测试填充(身份证校验码符合 GB 11643)",
        ))
            .size(theme::fs_px(11.0))
            .color(p.muted),
    );
}

/// 行为测试入口:驱动一次刷新并返回输出(渲染层每帧算,这里给断言用)
#[cfg(test)]
pub fn toolbox_faker_run_for_test(t: &mut FakerTool) -> String {
    t.refresh();
    match t.result.clone() {
        Some(Ok(s)) => s,
        Some(Err(e)) => format!("ERR: {e}"),
        None => String::new(),
    }
}

/// 行为测试入口:单个字段行的参数解析
#[cfg(test)]
pub fn toolbox_faker_field_for_test(
    name: &str,
    kind: usize,
    param: &str,
    unique: bool,
) -> Result<shujing_core::faker::Field, String> {
    fk_field_core(
        0,
        &FkField {
            name: name.into(),
            kind,
            unique,
            param: param.into(),
        },
    )
}

// ---------------------------------------------------------------- HTTP 客户端

const HTTP_METHODS: [&str; 7] = ["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];
/// 请求体模式(显示名;各处按下标分派)
fn http_body_modes() -> [&'static str; 4] {
    [
        ui_kit::t!("None", "无"),
        "JSON",
        ui_kit::t!("Form", "表单"),
        ui_kit::t!("Raw", "原文"),
    ]
}

/// HTTP 客户端页状态:请求(方法/URL/头/体)+ 选项。发送走后台任务,
/// 结果按代次回填(重复发送/关标签后的迟到消息丢弃)
#[derive(Clone)]
pub struct HttpTool {
    pub method: usize,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// 0 无 / 1 JSON / 2 表单 / 3 原文
    pub body_mode: usize,
    pub body: String,
    pub follow: bool,
    pub timeout_s: String,
    /// 发送代次:每次发送 +1
    gen: u64,
    pub running: bool,
    pub result: Option<Result<shujing_core::http_tool::HttpResponse, String>>,
}

impl Default for HttpTool {
    fn default() -> Self {
        HttpTool {
            method: 0,
            url: String::new(),
            headers: Vec::new(),
            body_mode: 0,
            body: String::new(),
            follow: true,
            timeout_s: "30".into(),
            gen: 0,
            running: false,
            result: None,
        }
    }
}

impl HttpTool {
    /// 页面当前输入 → 请求(体模式决定 content_type;用户写了 Content-Type 头
    /// 时 core 侧以头为准)
    pub fn build_request(&self) -> shujing_core::http_tool::HttpRequest {
        let body = match self.body_mode {
            0 => None,
            1 => Some(shujing_core::http_tool::RequestBody {
                content_type: "application/json".into(),
                text: self.body.clone(),
            }),
            2 => Some(shujing_core::http_tool::RequestBody {
                content_type: "application/x-www-form-urlencoded".into(),
                text: self.body.clone(),
            }),
            _ => Some(shujing_core::http_tool::RequestBody {
                content_type: "text/plain".into(),
                text: self.body.clone(),
            }),
        };
        shujing_core::http_tool::HttpRequest {
            method: HTTP_METHODS[self.method].into(),
            url: self.url.clone(),
            headers: self.headers.clone(),
            body,
        }
    }

    /// 开始一次发送:标记 running 并返回要发的请求(running 中不发)
    pub fn start_send(&mut self) -> Option<shujing_core::http_tool::HttpRequest> {
        if self.running {
            return None;
        }
        self.gen += 1;
        self.running = true;
        Some(self.build_request())
    }

    /// 当前发送代次(事件回填用)
    pub fn gen(&self) -> u64 {
        self.gen
    }

    /// 事件回填:代次不匹配 = 已重新发送/关标签后的迟到消息,丢弃
    pub fn finish(
        &mut self,
        gen: u64,
        result: Result<shujing_core::http_tool::HttpResponse, String>,
    ) {
        if gen != self.gen {
            return;
        }
        self.running = false;
        self.result = Some(result);
    }
}

/// 字节数的人话显示(B/KB/MB)
fn fmt_bytes(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.2} MB", n as f64 / (1024.0 * 1024.0))
    }
}

/// HTTP 客户端:方法/URL/头/体 + 发送(后台);响应状态/头/体/耗时
fn draw_http(
    ui: &mut egui::Ui,
    tab_id: &str,
    t: &mut HttpTool,
    wide: f32,
    actions: &mut Vec<TabAction>,
) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("HTTP Client", "HTTP 客户端").to_string(),
        &ui_kit::t!("Method/URL/headers/body, cURL preview", "方法 / URL / 请求头 / 请求体,可预览 cURL").to_string(),
    );
    ui.add_space(8.0);
    let avail = ui.available_width();
    let (w_method, w_send) = (96.0, 72.0);
    let w_url = (avail - w_method - w_send - 16.0).max(180.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        fmt_select(ui, "http-method", &HTTP_METHODS, &mut t.method);
        theme::field_hint(ui, "http-url", &mut t.url, w_url, false, "https://api.example.com/v1/…");
        let btn = if t.running {
            theme::button(ui, ui_kit::t!("Sending…", "发送中…"), theme::BtnKind::Secondary)
        } else {
            theme::button(ui, ui_kit::t!("Send", "发送"), theme::BtnKind::Primary)
        };
        if btn.clicked() {
            actions.push(TabAction::HttpSend { tab_id: tab_id.to_string() });
        }
    });
    ui.add_space(4.0);
    theme::form_row(ui, ui_kit::t!("Options", "选项"), |ui| {
        ui.horizontal(|ui| {
            theme::checkbox(ui, &mut t.follow, ui_kit::t!("Follow redirects", "跟随重定向"));
            ui.label(RichText::new(ui_kit::t!("Timeout", "超时")).size(theme::fs_px(11.5)).color(p.muted));
            theme::field_hint(ui, "http-timeout", &mut t.timeout_s, 56.0, false, "30");
            ui.label(RichText::new(ui_kit::t!("s", "秒")).size(theme::fs_px(11.5)).color(p.muted));
        })
    });

    // 请求头:名/值/删;删除收集到行尾统一应用(避免同帧 id 复用)
    ui.add_space(6.0);
    ui.label(
        RichText::new(ui_kit::t!("Request headers", "请求头"))
            .size(theme::fs_px(12.0))
            .strong()
            .color(p.text),
    );
    ui.add_space(2.0);
    let w_hk = 160.0;
    let w_hv = (avail - w_hk - w_send - 16.0).max(120.0);
    let mut remove: Option<usize> = None;
    ui.spacing_mut().item_spacing.y = 4.0;
    for (i, (k, v)) in t.headers.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            theme::field_hint(ui, &format!("http-hk-{i}"), k, w_hk, false, ui_kit::t!("Name", "名称"));
            theme::field_hint(ui, &format!("http-hv-{i}"), v, w_hv, false, ui_kit::t!("Value", "值"));
            if theme::button(ui, "✕", theme::BtnKind::Secondary).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        t.headers.remove(i);
    }
    if theme::button(ui, ui_kit::t!("+ Add header", "+ 添加头"), theme::BtnKind::Secondary).clicked() {
        t.headers.push((String::new(), String::new()));
    }

    // 请求体
    ui.add_space(6.0);
    tool_tabs(ui, &http_body_modes(), &mut t.body_mode);
    if t.body_mode > 0 {
        theme::form_field_multiline(ui, ui_kit::t!("Body", "内容"), "http-body", &mut t.body, wide, 3);
        let ct = match t.body_mode {
            1 => "application/json",
            2 => "application/x-www-form-urlencoded",
            _ => "text/plain",
        };
        ui.label(
            RichText::new(ui_kit::tf!(
                "Content-Type: {ct} is sent automatically (the header table wins if it sets one)",
                "发送时自动带 Content-Type: {ct}(头表里写了则以头表为准)",
            ))
                .size(theme::fs_px(11.0))
                .color(p.muted),
        );
    }

    // 响应区
    ui.add_space(10.0);
    if t.running {
        ui.label(
            RichText::new(ui_kit::t!("Sending…", "发送中…"))
                .size(theme::fs_px(12.5))
                .color(p.accent),
        );
    }
    match &t.result {
        None => {}
        Some(Err(e)) => {
            ui.label(RichText::new(e).size(theme::fs_px(12.0)).color(p.red));
        }
        Some(Ok(r)) => {
            let st_color = if r.status < 400 {
                p.green
            } else {
                p.red
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{} {}", r.status, r.reason))
                        .size(theme::fs_px(13.5))
                        .strong()
                        .color(st_color),
                );
                ui.label(
                    RichText::new(format!("· {} · {}", r.duration_ms, fmt_bytes(r.body_bytes)))
                        .size(theme::fs_px(12.0))
                        .color(p.muted),
                );
            });
            if r.redirected {
                ui.label(
                    RichText::new(ui_kit::tf!("Redirected to {}", "已重定向 → {}", r.final_url))
                        .size(theme::fs_px(11.5))
                        .color(p.muted),
                );
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(ui_kit::tf!("Headers ({})", "响应头({})", r.headers.len()))
                    .size(theme::fs_px(12.0))
                    .strong()
                    .color(p.text),
            );
            ui.spacing_mut().item_spacing.y = 1.0;
            for (k, v) in &r.headers {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(k.clone()).font(theme::mono(11.5)).color(p.muted));
                    ui.label(RichText::new(v.clone()).font(theme::mono(11.5)).color(p.text));
                });
            }
            ui.add_space(4.0);
            let mut shown = r.body.clone();
            theme::form_row(ui, ui_kit::t!("Response body", "响应体"), |ui| {
                theme::code_box(
                    ui,
                    "http-body-out",
                    &mut shown,
                    theme::fit_width(wide, ui.available_width()),
                    8,
                    "",
                )
            });
            if r.body_truncated {
                ui.label(
                    RichText::new(ui_kit::tf!(
                        "Preview truncated, {} bytes in total. Use Copy response body for the full content", "预览截断,共 {} 字节;完整内容请用「复制响应体」",
                        fmt_bytes(r.body_bytes)
                    ))
                    .size(theme::fs_px(11.0))
                    .color(p.muted),
                );
            }
            button_row(ui, |ui| {
                let body_text = r.body.clone();
                if theme::button(ui, ui_kit::t!("Copy response body", "复制响应体"), theme::BtnKind::Secondary).clicked() {
                    actions.push(TabAction::CopyToClipboard { text: body_text, toast: copied().into() });
                }
                let curl = shujing_core::http_tool::to_curl(&t.build_request());
                if theme::button(ui, ui_kit::t!("Copy cURL", "复制 cURL"), theme::BtnKind::Secondary).clicked() {
                    actions.push(TabAction::CopyToClipboard { text: curl, toast: copied().into() });
                }
            });
        }
    }
    ui.add_space(6.0);
    ui.label(
        RichText::new(ui_kit::t!(
            "Requests are sent from a background thread; timeouts and connection failures are reported as-is. Response bodies over 1 MB are previewed up to the first 1 MB, with the original size reported",
            "请求由后台线程发出,超时/连接失败如实报告;响应体超过 1 MB 只预览前 1 MB,原始大小如实报",
        ))
            .size(theme::fs_px(11.0))
            .color(p.muted),
    );
}

// ---------------------------------------------------------------- RSA

/// RSA 操作页签(显示名;各处按下标分派)
fn rsa_ops() -> [&'static str; 4] {
    [
        ui_kit::t!("Encrypt", "加密"),
        ui_kit::t!("Decrypt", "解密"),
        ui_kit::t!("Sign", "签名"),
        ui_kit::t!("Verify", "验签"),
    ]
}
const RSA_ENC_SCHEMES: [&str; 2] = ["PKCS#1 v1.5", "OAEP"];
const RSA_SIG_SCHEMES: [&str; 2] = ["PKCS#1 v1.5", "PSS"];
const RSA_HASH_NAMES: [&str; 4] = ["SHA-1", "SHA-256", "SHA-384", "SHA-512"];
fn rsa_mgf1s() -> [&'static str; 2] {
    [ui_kit::t!("Same as digest", "跟随摘要"), "SHA-1"]
}
const RSA_TEXT_FMTS: [&str; 3] = ["UTF-8", "Hex", "Base64"];
const RSA_DATA_FMTS: [&str; 2] = ["Base64", "Hex"];
/// 与 core 的 GEN_BITS 一一对应(测试锁住)
const RSA_GEN_BIT_NAMES: [&str; 4] = ["1024", "2048", "3072", "4096"];

/// RSA 页一次计算的结论:输出框文本(验签没有)、验签判定、错误
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct RsaOutcome {
    pub output: String,
    /// 仅验签:Some(true) 有效 / Some(false) 无效
    pub verdict: Option<bool>,
    pub error: Option<String>,
}

/// RSA 页状态:私钥/公钥文本 + 操作/方案/摘要/MGF1 + 格式;结果按全部输入缓存。
/// 密钥对生成走后台(4096 位要几秒),按代次回填。
/// 默认值用 OAEP / PSS + SHA-256(PKCS#1 v1.5 仅为兼容保留)
#[derive(Clone)]
pub struct RsaTool {
    /// 生成位数(位数字面值,默认 2048)
    pub bits: usize,
    pub private_key: String,
    pub public_key: String,
    /// 0 加密 / 1 解密 / 2 签名 / 3 验签
    pub op: usize,
    /// 加解密方案:0 PKCS#1 v1.5 / 1 OAEP
    pub enc_scheme: usize,
    /// 签名方案:0 PKCS#1 v1.5 / 1 PSS
    pub sig_scheme: usize,
    /// 摘要(RSA_HASH_NAMES 的下标),默认 SHA-256
    pub hash: usize,
    /// MGF1:0 跟随主摘要 / 1 固定 SHA-1
    pub mgf: usize,
    /// 明文/消息的格式(RSA_TEXT_FMTS 下标)
    pub text_fmt: usize,
    /// 密文/签名的格式(RSA_DATA_FMTS 下标)
    pub data_fmt: usize,
    /// 主输入:明文 / 密文 / 消息
    pub input: String,
    /// 验签用的签名
    pub sig_input: String,
    /// 生成代次:每次生成 +1
    gen: u64,
    pub generating: bool,
    pub gen_error: Option<String>,
    /// 解析后的密钥:随文本变化才重新解析(PEM 解析不便宜,别每帧做)
    priv_src: String,
    pub_src: String,
    priv_parsed: Result<shujing_core::rsa_tool::PrivateKey, String>,
    pub_parsed: Result<shujing_core::rsa_tool::PublicKey, String>,
    last: Option<RsaCache>,
    outcome: Option<RsaOutcome>,
}

/// 结果缓存的键:全部输入
type RsaCache =
    (String, String, usize, usize, usize, usize, usize, usize, usize, String, String);

impl Default for RsaTool {
    fn default() -> Self {
        RsaTool {
            bits: 2048,
            private_key: String::new(),
            public_key: String::new(),
            op: 0,
            enc_scheme: 1,
            sig_scheme: 1,
            hash: 1,
            mgf: 0,
            text_fmt: 0,
            data_fmt: 0,
            input: String::new(),
            sig_input: String::new(),
            gen: 0,
            generating: false,
            gen_error: None,
            priv_src: String::new(),
            pub_src: String::new(),
            priv_parsed: Err(String::new()),
            pub_parsed: Err(String::new()),
            last: None,
            outcome: None,
        }
    }
}

impl RsaTool {
    fn hash(&self) -> shujing_core::rsa_tool::Hash {
        shujing_core::rsa_tool::Hash::ALL[self.hash.min(3)]
    }

    fn mgf(&self) -> shujing_core::rsa_tool::Mgf1 {
        if self.mgf == 1 {
            shujing_core::rsa_tool::Mgf1::Sha1
        } else {
            shujing_core::rsa_tool::Mgf1::Same
        }
    }

    fn enc_scheme(&self) -> shujing_core::rsa_tool::EncScheme {
        if self.enc_scheme == 1 {
            shujing_core::rsa_tool::EncScheme::Oaep
        } else {
            shujing_core::rsa_tool::EncScheme::Pkcs1
        }
    }

    fn sig_scheme(&self) -> shujing_core::rsa_tool::SigScheme {
        if self.sig_scheme == 1 {
            shujing_core::rsa_tool::SigScheme::Pss
        } else {
            shujing_core::rsa_tool::SigScheme::Pkcs1
        }
    }

    /// 明文/消息的格式:0 UTF-8 / 1 Hex / 2 Base64(与 sm4 的 TextFmt 同序)
    fn text_fmt(i: usize) -> shujing_core::sm4_tool::TextFmt {
        match i {
            0 => shujing_core::sm4_tool::TextFmt::Utf8,
            1 => shujing_core::sm4_tool::TextFmt::Hex,
            _ => shujing_core::sm4_tool::TextFmt::Base64,
        }
    }

    /// 密文/签名的格式:0 Base64 / 1 Hex
    fn data_fmt(i: usize) -> shujing_core::sm4_tool::TextFmt {
        if i == 1 {
            shujing_core::sm4_tool::TextFmt::Hex
        } else {
            shujing_core::sm4_tool::TextFmt::Base64
        }
    }

    /// 已解析的私钥(文本变了才重新解析)。Err 里是空串 = 还没填
    fn private(&mut self) -> &Result<shujing_core::rsa_tool::PrivateKey, String> {
        if self.priv_src != self.private_key {
            self.priv_src = self.private_key.clone();
            self.priv_parsed = shujing_core::rsa_tool::parse_private(&self.private_key);
        }
        &self.priv_parsed
    }

    fn public(&mut self) -> &Result<shujing_core::rsa_tool::PublicKey, String> {
        if self.pub_src != self.public_key {
            self.pub_src = self.public_key.clone();
            self.pub_parsed = shujing_core::rsa_tool::parse_public(&self.public_key);
        }
        &self.pub_parsed
    }

    /// 密钥框下方的状态:没填(灰)/ 有效(绿;位数过低转橙并注明)/ 无效(红,点明原因)
    fn key_status(
        parsed: Result<shujing_core::rsa_tool::KeyInfo, &str>,
        missing: &str,
    ) -> (String, egui::Color32) {
        let p = theme::c();
        match parsed {
            Ok(i) if i.bits < 2048 => (
                ui_kit::tf!("RSA-{} · e={} · below 2048 bits, no longer secure", "RSA-{} · e={} · 低于 2048 位,已不安全", i.bits, i.exponent),
                p.orange,
            ),
            Ok(i) => (format!("RSA-{} · e={}", i.bits, i.exponent), p.green),
            Err(e) if !e.is_empty() => (e.to_string(), p.red),
            Err(_) => (missing.to_string(), p.muted),
        }
    }

    /// 任一输入变了才重算(RSA 运算不便宜,不逐帧做)
    fn refresh(&mut self) {
        // 先把两把密钥解析到最新,compute 只读
        let _ = self.private();
        let _ = self.public();
        let key: RsaCache = (
            self.private_key.clone(),
            self.public_key.clone(),
            self.op,
            self.enc_scheme,
            self.sig_scheme,
            self.hash,
            self.mgf,
            self.text_fmt,
            self.data_fmt,
            self.input.clone(),
            self.sig_input.clone(),
        );
        if self.last.as_ref() == Some(&key) {
            return;
        }
        self.last = Some(key);
        self.outcome = Some(self.compute());
    }

    fn compute(&self) -> RsaOutcome {
        use shujing_core::rsa_tool as rsa;
        use shujing_core::sm4_tool as sm4;
        let fail = |e: String| RsaOutcome {
            error: Some(e),
            ..Default::default()
        };
        // 没东西可算时不报错(刚打开页面不该满屏红字)
        if self.input.trim().is_empty() && (self.op != 3 || self.sig_input.trim().is_empty()) {
            return RsaOutcome::default();
        }
        let (hash, mgf) = (self.hash(), self.mgf());
        // 加密/验签只要公钥,解密/签名要私钥:缺哪把点哪把
        let needs_private = self.op == 1 || self.op == 2;
        let key_err = if needs_private {
            self.priv_parsed.as_ref().err()
        } else {
            self.pub_parsed.as_ref().err()
        };
        if let Some(e) = key_err {
            return fail(if e.is_empty() {
                if needs_private {
                    ui_kit::t!("This step needs a private key: fill in the private key first", "这一步需要私钥:请先填写私钥").to_string()
                } else {
                    ui_kit::t!("This step needs a public key: fill in the public key first", "这一步需要公钥:请先填写公钥").to_string()
                }
            } else {
                e.clone()
            });
        }
        let decode = |s: &str, fmt: shujing_core::sm4_tool::TextFmt, what: &str| {
            sm4::decode_text(fmt, s).map_err(|e| format!("{what}:{e}"))
        };
        // 密文/签名/明文的输出编码(Base64/Hex 不会失败;走 Result 是为了类型统一)
        let encode = |bytes: &[u8], fmt: shujing_core::sm4_tool::TextFmt| {
            sm4::encode_text(fmt, bytes).map_err(|e| ui_kit::tf!("Output encoding: {e}", "输出编码:{e}"))
        };
        let text_fmt = Self::text_fmt(self.text_fmt);
        let data_fmt = Self::data_fmt(self.data_fmt);
        let ok = |output: String| RsaOutcome {
            output,
            ..Default::default()
        };
        match self.op {
            0 => {
                let plain = match decode(&self.input, text_fmt, &ui_kit::t!("plaintext", "明文")) {
                    Ok(b) => b,
                    Err(e) => return fail(e),
                };
                let pub_key = self.pub_parsed.as_ref().expect("上面已排除密钥错误");
                match rsa::encrypt(pub_key, self.enc_scheme(), hash, mgf, &plain)
                    .and_then(|ct| encode(&ct, data_fmt))
                {
                    Ok(output) => ok(output),
                    Err(e) => fail(e),
                }
            }
            1 => {
                let ct = match decode(&self.input, data_fmt, &ui_kit::t!("ciphertext", "密文")) {
                    Ok(b) => b,
                    Err(e) => return fail(e),
                };
                let priv_key = self.priv_parsed.as_ref().expect("上面已排除密钥错误");
                // UTF-8 模式下解出来的不是文本:如实说,不丢字节
                let to_text = |plain: Vec<u8>| {
                    if self.text_fmt == 0 {
                        String::from_utf8(plain).map_err(|_| {
                            ui_kit::t!(
                                "Decrypted output is not valid UTF-8: switch the text format to Hex or Base64 to view it",
                                "解密结果不是合法 UTF-8:把文本格式切到 Hex 或 Base64 查看",
                            ).to_string()
                        })
                    } else {
                        encode(&plain, text_fmt)
                    }
                };
                match rsa::decrypt(priv_key, self.enc_scheme(), hash, mgf, &ct).and_then(to_text) {
                    Ok(output) => ok(output),
                    Err(e) => fail(e),
                }
            }
            2 => {
                let msg = match decode(&self.input, text_fmt, &ui_kit::t!("message", "消息")) {
                    Ok(b) => b,
                    Err(e) => return fail(e),
                };
                let priv_key = self.priv_parsed.as_ref().expect("上面已排除密钥错误");
                match rsa::sign(priv_key, self.sig_scheme(), hash, &msg)
                    .and_then(|sig| encode(&sig, data_fmt))
                {
                    Ok(output) => ok(output),
                    Err(e) => fail(e),
                }
            }
            _ => {
                let msg = match decode(&self.input, text_fmt, &ui_kit::t!("message", "消息")) {
                    Ok(b) => b,
                    Err(e) => return fail(e),
                };
                let sig = match decode(&self.sig_input, data_fmt, &ui_kit::t!("signature", "签名")) {
                    Ok(b) => b,
                    Err(e) => return fail(e),
                };
                let pub_key = self.pub_parsed.as_ref().expect("上面已排除密钥错误");
                match rsa::verify(pub_key, self.sig_scheme(), hash, &msg, &sig) {
                    Ok(v) => RsaOutcome {
                        verdict: Some(v),
                        ..Default::default()
                    },
                    Err(e) => fail(e),
                }
            }
        }
    }

    /// 开始一次后台生成:标记进行中并返回代次(进行中/位数非法不发)
    pub fn start_generate(&mut self, bits: usize) -> Option<u64> {
        if self.generating || !shujing_core::rsa_tool::GEN_BITS.contains(&bits) {
            return None;
        }
        self.gen += 1;
        self.generating = true;
        self.gen_error = None;
        Some(self.gen)
    }

    /// 生成结果回填:代次不匹配 = 迟到消息,丢弃
    pub fn finish_generate(
        &mut self,
        gen: u64,
        result: Result<(String, String), String>,
    ) -> bool {
        if gen != self.gen {
            return false;
        }
        self.generating = false;
        match result {
            Ok((private_key, public_key)) => {
                self.private_key = private_key;
                self.public_key = public_key;
            }
            Err(e) => self.gen_error = Some(e),
        }
        true
    }
}

/// RSA 加解密与签名:密钥对生成(后台)、私钥/公钥、加密/解密/签名/验签。
/// 验签之外的三个操作都能一键把输出拿去做反向操作(加→解 / 解→加 / 签→验)
fn draw_rsa(ui: &mut egui::Ui, tab_id: &str, t: &mut RsaTool, wide: f32, actions: &mut Vec<TabAction>) {
    use shujing_core::rsa_tool as rsa;
    let p = theme::c();
    tool_header(
        ui,
        "RSA",
        &ui_kit::t!("Generate key pairs, OAEP/PSS encrypt-decrypt and signing", "生成密钥对,OAEP / PSS 加解密与签名").to_string(),
    );
    ui.add_space(8.0);

    // 生成:位数下拉 + 按钮(后台跑,期间按钮变"生成中…")
    theme::form_row(ui, ui_kit::t!("Generate", "生成"), |ui| {
        ui.horizontal(|ui| {
            let mut idx = rsa::GEN_BITS.iter().position(|b| *b == t.bits).unwrap_or(1);
            fmt_select(ui, "rsa-bits", &RSA_GEN_BIT_NAMES, &mut idx);
            t.bits = rsa::GEN_BITS[idx.min(rsa::GEN_BITS.len() - 1)];
            let label = if t.generating { ui_kit::t!("Generating…", "生成中…") } else { ui_kit::t!("Generate key pair", "生成密钥对") };
            let kind = if t.generating {
                theme::BtnKind::Secondary
            } else {
                theme::BtnKind::Primary
            };
            if theme::button(ui, label, kind).clicked() && !t.generating {
                actions.push(TabAction::RsaGenerate {
                    tab_id: tab_id.to_string(),
                    bits: t.bits,
                });
            }
        })
    });
    if let Some(e) = &t.gen_error {
        ui.label(RichText::new(e.clone()).size(theme::fs_px(12.0)).color(p.red));
    }

    // 私钥
    let mut priv_shown = t.private_key.clone();
    theme::form_row(ui, ui_kit::t!("Private key", "私钥"), |ui| {
        theme::code_box(
            ui,
            "rsa-priv",
            &mut priv_shown,
            theme::fit_width(wide, ui.available_width()),
            // 密钥框各留 4 行(PEM 可滚):再高会把验签结论挤出首屏
            4,
            "-----BEGIN PRIVATE KEY-----",
        )
    });
    if priv_shown != t.private_key {
        t.private_key = priv_shown;
    }
    let (priv_status, priv_ok) = {
        let parsed = t.private();
        (
            RsaTool::key_status(
                parsed.as_ref().map(rsa::info_private).map_err(String::as_str),
                ui_kit::t!("No private key (needed for decrypt/sign)", "未填写私钥(解密/签名要用)"),
            ),
            parsed.is_ok(),
        )
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.label(RichText::new(priv_status.0).size(theme::fs_px(11.5)).color(priv_status.1));
        if priv_ok && theme::button(ui, ui_kit::t!("Copy private key", "复制私钥"), theme::BtnKind::Secondary).clicked() {
            actions.push(TabAction::CopyToClipboard {
                text: t.private_key.clone(),
                toast: copied().into(),
            });
        }
    });

    // 公钥
    let mut pub_shown = t.public_key.clone();
    theme::form_row(ui, ui_kit::t!("Public key", "公钥"), |ui| {
        theme::code_box(
            ui,
            "rsa-pub",
            &mut pub_shown,
            theme::fit_width(wide, ui.available_width()),
            4,
            "-----BEGIN PUBLIC KEY-----",
        )
    });
    if pub_shown != t.public_key {
        t.public_key = pub_shown;
    }
    let (pub_status, pub_ok) = {
        let parsed = t.public();
        (
            RsaTool::key_status(
                parsed.as_ref().map(rsa::info_public).map_err(String::as_str),
                ui_kit::t!("No public key (needed for encrypt/verify)", "未填写公钥(加密/验签要用)"),
            ),
            parsed.is_ok(),
        )
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.label(RichText::new(pub_status.0).size(theme::fs_px(11.5)).color(pub_status.1));
        if pub_ok && theme::button(ui, ui_kit::t!("Copy public key", "复制公钥"), theme::BtnKind::Secondary).clicked() {
            actions.push(TabAction::CopyToClipboard {
                text: t.public_key.clone(),
                toast: copied().into(),
            });
        }
        // 从私钥导出:公钥框被填成与私钥配套的 SPKI PEM
        let exported = t
            .private()
            .as_ref()
            .ok()
            .map(rsa::public_pem_from_private)
            .unwrap_or(Err(String::new()));
        if theme::button(ui, ui_kit::t!("Derive public key from private key", "从私钥导出公钥"), theme::BtnKind::Secondary).clicked()
            && exported.is_ok()
        {
            t.public_key = exported.unwrap_or_default();
        }
    });

    // 操作与参数
    ui.add_space(6.0);
    tool_tabs(ui, &rsa_ops(), &mut t.op);
    let enc_op = t.op <= 1;
    // PKCS#1 v1.5 加密不用摘要
    let uses_hash = !(enc_op && t.enc_scheme == 0);
    theme::form_row(ui, ui_kit::t!("Scheme", "方案"), |ui| {
        ui.horizontal(|ui| {
            if enc_op {
                fmt_select(ui, "rsa-enc-scheme", &RSA_ENC_SCHEMES, &mut t.enc_scheme);
            } else {
                fmt_select(ui, "rsa-sig-scheme", &RSA_SIG_SCHEMES, &mut t.sig_scheme);
            }
            if uses_hash {
                ui.label(RichText::new(ui_kit::t!("Digest", "摘要")).size(theme::fs_px(11.5)).color(p.muted));
                fmt_select(ui, "rsa-hash", &RSA_HASH_NAMES, &mut t.hash);
            }
            // 只有 OAEP 用 MGF1
            if enc_op && t.enc_scheme == 1 {
                ui.label(RichText::new("MGF1").size(theme::fs_px(11.5)).color(p.muted));
                fmt_select(ui, "rsa-mgf", &rsa_mgf1s(), &mut t.mgf);
            }
        })
    });
    theme::form_row(ui, ui_kit::t!("Format", "格式"), |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(ui_kit::t!("Text", "文本")).size(theme::fs_px(11.5)).color(p.muted));
            fmt_select(ui, "rsa-text-fmt", &RSA_TEXT_FMTS, &mut t.text_fmt);
            ui.label(RichText::new(ui_kit::t!("Ciphertext / signature", "密文/签名")).size(theme::fs_px(11.5)).color(p.muted));
            fmt_select(ui, "rsa-data-fmt", &RSA_DATA_FMTS, &mut t.data_fmt);
        })
    });

    // 输入
    let in_label = [
        ui_kit::t!("Plaintext", "明文"),
        ui_kit::t!("Ciphertext", "密文"),
        ui_kit::t!("Message", "消息"),
        ui_kit::t!("Message", "消息"),
    ][t.op.min(3)];
    theme::form_field_multiline(ui, in_label, "rsa-in", &mut t.input, wide, 3);
    if t.op == 3 {
        theme::form_field_multiline(ui, ui_kit::t!("Signature", "签名"), "rsa-sig", &mut t.sig_input, wide, 2);
    }
    t.refresh();
    let outcome = t.outcome.clone().unwrap_or_default();

    // 结果
    if let Some(e) = &outcome.error {
        ui.add_space(6.0);
        ui.label(RichText::new(e.clone()).size(theme::fs_px(12.0)).color(p.red));
    }
    match outcome.verdict {
        Some(valid) => {
            ui.add_space(6.0);
            let scheme = if t.sig_scheme == 1 { "PSS" } else { "PKCS#1 v1.5" };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if valid { ui_kit::t!("Valid signature", "签名有效") } else { ui_kit::t!("Invalid signature", "签名无效") })
                        .size(theme::fs_px(13.5))
                        .strong()
                        .color(if valid { p.green } else { p.red }),
                );
                ui.label(
                    RichText::new(format!("{scheme} · {}", RSA_HASH_NAMES[t.hash.min(3)]))
                        .size(theme::fs_px(12.0))
                        .color(p.muted),
                );
            });
        }
        None if !outcome.output.is_empty() => {
            let out_label = [
                ui_kit::t!("Ciphertext", "密文"),
                ui_kit::t!("Plaintext", "明文"),
                ui_kit::t!("Signature", "签名"),
            ][t.op.min(2)];
            let mut out_shown = outcome.output.clone();
            ui.add_space(6.0);
            theme::form_row(ui, out_label, |ui| {
                theme::code_box(
                    ui,
                    "rsa-out",
                    &mut out_shown,
                    theme::fit_width(wide, ui.available_width()),
                    5,
                    "",
                )
            });
            button_row(ui, |ui| {
                let text = outcome.output.clone();
                if theme::button(ui, ui_kit::t!("Copy output", "复制输出"), theme::BtnKind::Secondary).clicked() {
                    actions.push(TabAction::CopyToClipboard { text, toast: copied().into() });
                }
                // 一键反向:加→解 / 解→加 / 签→验(输出编码与下一步的输入编码一致)
                let next = match t.op {
                    0 => Some((1, ui_kit::t!("Use for decryption", "拿去解密"), false)),
                    1 => Some((0, ui_kit::t!("Use for encryption", "拿去加密"), false)),
                    2 => Some((3, ui_kit::t!("Use for verification", "拿去验签"), true)),
                    _ => None,
                };
                if let Some((op, label, to_sig)) = next {
                    if theme::button(ui, label, theme::BtnKind::Secondary).clicked() {
                        if to_sig {
                            t.sig_input = outcome.output.clone();
                        } else {
                            t.input = outcome.output.clone();
                        }
                        t.op = op;
                    }
                }
            });
        }
        _ => {}
    }

    // 如实告知的注意事项(只列与当前选项相关的)
    let pkcs1_enc = enc_op && t.enc_scheme == 0;
    let pkcs1_sig = !enc_op && t.sig_scheme == 0;
    if pkcs1_enc || pkcs1_sig {
        ui.add_space(6.0);
        ui.label(
            RichText::new(ui_kit::t!(
                "PKCS#1 v1.5 is kept for compatibility only: the rsa crate documents a remaining Marvin timing-attack surface (rustcrypto/RSA#626). Use OAEP / PSS for new systems",
                "PKCS#1 v1.5 仅为兼容保留:rsa 库自述仍有 Marvin 时序攻击面(rustcrypto/RSA#626),新系统请用 OAEP / PSS",
            ))
                .size(theme::fs_px(11.0))
                .color(p.orange),
        );
    }
    if pkcs1_enc && t.op == 1 {
        ui.label(
            RichText::new(ui_kit::t!(
                "PKCS#1 v1.5 decryption does not verify padding: with a wrong ciphertext or key it still outputs something, so check that it is the original text",
                "PKCS#1 v1.5 解密不校验填充:密文或密钥不对时也会输出一串结果,请核对是否为原文",
            ))
                .size(theme::fs_px(11.0))
                .color(p.orange),
        );
    }
    if uses_hash && t.hash == 0 {
        ui.label(
            RichText::new(ui_kit::t!("SHA-1 is no longer secure, kept for compatibility only", "SHA-1 已不安全,仅为兼容保留"))
                .size(theme::fs_px(11.0))
                .color(p.orange),
        );
    }
    ui.add_space(6.0);
    ui.label(
        RichText::new(ui_kit::t!(
            "RSA can only handle short data: plaintext limit = modulus bytes - scheme overhead (190 bytes for 2048-bit + OAEP-SHA-256). For larger data, encrypt with a symmetric cipher and wrap the key with RSA. Keys stay in local memory only, never written to disk or sent over the network",
            "RSA 只能处理很短的数据:明文上限 = 模长字节数 − 方案开销(2048 位 + OAEP-SHA-256 为 190 字节);大段数据请用对称加密后再用 RSA 封装密钥。密钥只在本地内存中使用,不写盘、不联网",
        ))
            .size(theme::fs_px(11.0))
            .color(p.muted),
    );
}

/// 行为测试入口:驱动一次刷新并返回结论(渲染层按输入缓存,这里给断言用)
#[cfg(test)]
pub fn toolbox_rsa_outcome_for_test(t: &mut RsaTool) -> RsaOutcome {
    t.refresh();
    t.outcome.clone().unwrap_or_default()
}

// ---------------------------------------------------------------- WebSocket / TCP

/// 时间线最多留这么多行(更早的丢弃)
const WS_MAX_ROWS: usize = 500;

/// 会话状态
pub const WS_IDLE: usize = 0;
pub const WS_CONNECTING: usize = 1;
pub const WS_CONNECTED: usize = 2;
/// 本地已发关闭,等对端确认
pub const WS_CLOSING: usize = 3;
/// 已结束(正常关闭 / 裸断 / 失败);可以重新连接
pub const WS_ENDED: usize = 4;

fn ws_send_kinds() -> [&'static str; 2] {
    [ui_kit::t!("Text", "文本"), ui_kit::t!("Binary (Hex)", "二进制(Hex)")]
}

/// 时间线的一行
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsRow {
    /// HH:MM:SS.mmm
    pub time: String,
    /// → 发出 / ← 收到 / ● 状态
    pub mark: &'static str,
    pub kind: String,
    /// "5 B"(状态行没有)
    pub size: String,
    pub text: String,
    /// 发出的行用强调色
    pub sent: bool,
    /// 失败/异常用红色
    pub error: bool,
}

/// WebSocket / TCP 页状态:地址、请求头、发送框、会话状态与时间线。
/// 会话在后台任务里跑;指令经通道发过去,事件经 BgEvent 回来(按代次丢弃迟到消息)
#[derive(Clone)]
pub struct WsTool {
    /// `ws://主机[:端口][/路径]`、`wss://…`,或 TCP 的 `主机:端口`
    pub address: String,
    /// 请求头(仅 WebSocket)
    pub headers: Vec<(String, String)>,
    pub timeout_s: String,
    /// 0 文本 / 1 二进制(Hex)
    pub send_kind: usize,
    pub input: String,
    pub state: usize,
    /// 当前状态的说明:连的是什么 / 为什么结束
    pub note: String,
    pub rows: Vec<WsRow>,
    tx: Option<tokio::sync::mpsc::UnboundedSender<shujing_core::ws_tool::Command>>,
    /// 会话代次:每次连接 +1
    gen: u64,
}

impl Default for WsTool {
    fn default() -> Self {
        WsTool {
            address: "ws://127.0.0.1:8765".into(),
            headers: Vec::new(),
            timeout_s: "10".into(),
            send_kind: 0,
            input: String::new(),
            state: WS_IDLE,
            note: ui_kit::t!("Not connected", "未连接").into(),
            rows: Vec::new(),
            tx: None,
            gen: 0,
        }
    }
}

impl WsTool {
    pub(crate) fn push(
        &mut self,
        mark: &'static str,
        kind: &str,
        size: String,
        text: String,
        sent: bool,
        error: bool,
    ) {
        if self.rows.len() >= WS_MAX_ROWS {
            self.rows.remove(0);
        }
        self.rows.push(WsRow {
            time: chrono::Local::now().format("%H:%M:%S%.3f").to_string(),
            mark,
            kind: kind.to_string(),
            size,
            text,
            sent,
            error,
        });
    }

    pub fn can_connect(&self) -> bool {
        matches!(self.state, WS_IDLE | WS_ENDED)
    }

    pub fn is_connected(&self) -> bool {
        self.state == WS_CONNECTED
    }

    /// 发起连接:清空时间线、建指令通道、标记连接中;返回会话代次
    pub(crate) fn on_connecting(
        &mut self,
        tx: tokio::sync::mpsc::UnboundedSender<shujing_core::ws_tool::Command>,
    ) -> u64 {
        self.rows.clear();
        self.gen += 1;
        self.tx = Some(tx);
        self.state = WS_CONNECTING;
        self.note = ui_kit::t!("Connecting…", "连接中…").into();
        self.gen
    }

    /// 地址本身不合法:不发起,直接进时间线
    pub(crate) fn on_bad_endpoint(&mut self, message: String) {
        self.tx = None;
        self.state = WS_ENDED;
        self.note = message.clone();
        self.rows.clear();
        self.push("●", ui_kit::t!("Failed", "失败"), String::new(), message, false, true);
    }

    /// 后台会话回报。代次不对 = 上一场会话的迟到消息,丢弃
    pub(crate) fn on_event(&mut self, gen: u64, event: shujing_core::ws_tool::NetEvent) {
        use shujing_core::ws_tool::{FrameKind, NetEvent};
        if gen != self.gen {
            return;
        }
        match event {
            NetEvent::Connected { summary } => {
                self.state = WS_CONNECTED;
                self.note = ui_kit::tf!("Connected · {summary}", "已连接 · {summary}");
                self.push("●", ui_kit::t!("Connected", "已连接"), String::new(), summary, false, false);
            }
            NetEvent::Frame { sent, kind, data, note } => {
                let mut text = shujing_core::ws_tool::preview(&data, 160);
                if !note.is_empty() {
                    text.push_str(&format!("  ({note})"));
                }
                let size = if kind == FrameKind::Close {
                    String::new()
                } else {
                    format!("{} B", data.len())
                };
                self.push(if sent { "→" } else { "←" }, kind.name(), size, text, sent, false);
            }
            NetEvent::Closed { code, reason, detail } => {
                self.tx = None;
                self.state = WS_ENDED;
                let how = match (code, reason.as_str()) {
                    (Some(c), "") => ui_kit::tf!("Close code {c}", "关闭码 {c}"),
                    (Some(c), r) => ui_kit::tf!("Close code {c} {r}", "关闭码 {c} {r}"),
                    (None, _) => ui_kit::t!("No close frame", "无关闭帧").to_string(),
                };
                self.note = ui_kit::tf!("Ended · {how} · {detail}", "已结束 · {how} · {detail}");
                self.push("●", ui_kit::t!("Closed", "已关闭"), String::new(), format!("{how} · {detail}"), false, false);
            }
            NetEvent::Failed { message } => {
                self.tx = None;
                self.state = WS_ENDED;
                self.note = ui_kit::tf!("Failed · {message}", "失败 · {message}");
                self.push("●", ui_kit::t!("Failed", "失败"), String::new(), message, false, true);
            }
        }
    }

    pub(crate) fn command(&self, cmd: shujing_core::ws_tool::Command) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
        }
    }

    /// 本地发起关闭
    pub(crate) fn close(&mut self) {
        if self.state == WS_CONNECTED {
            self.command(shujing_core::ws_tool::Command::Close);
            self.state = WS_CLOSING;
            self.note.push_str(ui_kit::t!(" · closing", " · 关闭中"));
        }
    }

    /// 把输入框内容发出去(文本原样;二进制按 Hex 解析)。Hex 不合法时进时间线
    pub(crate) fn send_input(&mut self) {
        if self.send_kind == 1 {
            match shujing_core::sm4_tool::decode_text(shujing_core::sm4_tool::TextFmt::Hex, &self.input) {
                Ok(bytes) => self.command(shujing_core::ws_tool::Command::SendBinary(bytes)),
                Err(e) => self.push("●", ui_kit::t!("Failed", "失败"), String::new(), ui_kit::tf!(
                    "Binary (Hex) parse failed: {e}",
                    "二进制(Hex)解析失败:{e}",
                ), false, true),
            }
        } else {
            self.command(shujing_core::ws_tool::Command::SendText(self.input.clone()));
        }
    }

    /// 时间线的纯文本(复制用)
    fn timeline_text(&self) -> String {
        self.rows
            .iter()
            .map(|r| {
                let mut line = format!("{}  {} {:<6}", r.time, r.mark, r.kind);
                if !r.size.is_empty() {
                    line.push_str(&format!(" {:>8}", r.size));
                }
                line.push_str("  ");
                line.push_str(&r.text);
                line
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// 地址的实时解读:协议、主机:端口、路径;不合法时给原因
fn ws_endpoint_note(address: &str) -> (String, bool) {
    match shujing_core::ws_tool::parse_endpoint(address) {
        Ok(ep) => (format!("{} · {}", ep.kind.name(), ep.url()), false),
        Err(e) => (e, true),
    }
}


/// WebSocket / TCP 调试:连接、收发、事件时间线
fn draw_ws(ui: &mut egui::Ui, tab_id: &str, t: &mut WsTool, actions: &mut Vec<TabAction>) {
    use shujing_core::ws_tool::EndpointKind;
    let p = theme::c();
    tool_header(
        ui,
        "WebSocket / TCP",
        &ui_kit::t!("Connect, send/receive, Ping/Close message log", "连接 / 收发 / Ping / 关闭,消息日志").to_string(),
    );
    ui.add_space(8.0);

    // 地址行不设"模式"下拉:地址本身就说明了协议(ws:// wss:// 是 WebSocket,
    // 主机:端口 是 TCP),解读实时显示在下面一行
    let is_ws = !matches!(
        shujing_core::ws_tool::parse_endpoint(&t.address),
        Ok(ep) if ep.kind == EndpointKind::Tcp
    );

    // 地址 + 超时 + 连接/断开
    theme::form_row(ui, ui_kit::t!("Address", "地址"), |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                // 地址框吃掉剩下的宽度:扣掉标签、间距与按钮
                let rest = 28.0 + 14.0 + 52.0 + 8.0 * 5.0 + 76.0;
                theme::field_hint(
                    ui,
                    "ws-addr",
                    &mut t.address,
                    (ui.available_width() - rest).max(200.0),
                    false,
                    ui_kit::t!("ws://127.0.0.1:8765/path or host:port (TCP)", "ws://127.0.0.1:8765/path 或 主机:端口(TCP)"),
                );
                ui.label(RichText::new(ui_kit::t!("Timeout", "超时")).size(theme::fs_px(11.5)).color(p.muted));
                theme::field_hint(ui, "ws-timeout", &mut t.timeout_s, 52.0, false, "10");
                ui.label(RichText::new(ui_kit::t!("s", "秒")).size(theme::fs_px(11.5)).color(p.muted));
                if t.can_connect() {
                    if theme::button(ui, ui_kit::t!("Connect", "连接"), theme::BtnKind::Primary).clicked() {
                        actions.push(TabAction::WsConnect { tab_id: tab_id.to_string() });
                    }
                } else if t.state == WS_CONNECTING {
                    // 可点但无事发生:连接结果由后台会话回报
                    theme::button(ui, ui_kit::t!("Connecting…", "连接中…"), theme::BtnKind::Secondary);
                } else if t.state == WS_CLOSING {
                    theme::button(ui, ui_kit::t!("Closing…", "关闭中…"), theme::BtnKind::Secondary);
                } else if theme::button(ui, ui_kit::t!("Disconnect", "断开"), theme::BtnKind::Secondary).clicked() {
                    actions.push(TabAction::WsDisconnect { tab_id: tab_id.to_string() });
                }
            });
            let (note, bad) = ws_endpoint_note(&t.address);
            ui.label(
                RichText::new(note)
                    .size(theme::fs_px(11.0))
                    .color(if bad { p.red } else { p.muted }),
            );
        })
    });

    // 请求头(只对 WebSocket 有意义)
    if is_ws {
        theme::form_row(ui, ui_kit::t!("Request headers", "请求头"), |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let mut remove: Option<usize> = None;
                let w_hk = 160.0;
                let w_hv = (ui.available_width() - w_hk - 40.0).max(140.0);
                for (i, (k, v)) in t.headers.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        theme::field_hint(ui, &format!("ws-hk-{i}"), k, w_hk, false, ui_kit::t!("Header name", "请求头名称"));
                        theme::field_hint(ui, &format!("ws-hv-{i}"), v, w_hv, false, ui_kit::t!("Value", "值"));
                        if theme::button(ui, "✕", theme::BtnKind::Secondary).clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    t.headers.remove(i);
                }
                if theme::button(ui, ui_kit::t!("+ Add header", "+ 添加请求头"), theme::BtnKind::Secondary).clicked() {
                    t.headers.push((String::new(), String::new()));
                }
            })
        });
    }

    // 状态行:会话到哪一步了
    ui.add_space(8.0);
    let (dot, color) = match t.state {
        WS_CONNECTED => ("●", p.green),
        WS_CONNECTING | WS_CLOSING => ("●", p.orange),
        WS_ENDED if t.rows.last().is_some_and(|r| r.error) => ("●", p.red),
        _ => ("●", p.muted),
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.label(RichText::new(dot).size(theme::fs_px(12.0)).color(color));
        ui.label(RichText::new(&t.note).size(theme::fs_px(12.0)).color(color));
        if t.is_connected() && is_ws {
            if theme::button(ui, "Ping", theme::BtnKind::Secondary).clicked() {
                actions.push(TabAction::WsPing { tab_id: tab_id.to_string() });
            }
        }
        if !t.rows.is_empty() {
            if theme::button(ui, ui_kit::t!("Clear timeline", "清空时间线"), theme::BtnKind::Secondary).clicked() {
                t.rows.clear();
            }
            let text = t.timeline_text();
            if theme::button(ui, ui_kit::t!("Copy timeline", "复制时间线"), theme::BtnKind::Secondary).clicked() {
                actions.push(TabAction::CopyToClipboard { text, toast: copied().into() });
            }
        }
    });

    // 时间线:与代码框同款底框,高度随内容收缩(最多 280),新行自动到底
    ui.add_space(4.0);
    // 不用 Frame 包:Frame::show 会吃满剩余高度(滚动区又把父 ui 撑满)。
    // 改成先在背景层放一个占位形状,滚动区画完后把底框替换进去(egui 给 Frame 画底色
    // 也是这个手法),框的高度就等于内容高度
    let bg = ui.painter().add(egui::Shape::Noop);
    let timeline = egui::ScrollArea::vertical()
        .id_salt("ws-timeline")
        .max_height(280.0)
        // auto_shrink 的顺序是 [横向, 纵向]:横向占满、纵向贴内容(最高 280)
        .auto_shrink([false, true])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(6.0);
            if t.rows.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(ui_kit::t!("No events yet: click Connect to start a session", "还没有事件:点「连接」开始一场会话"))
                            .size(theme::fs_px(12.0))
                            .color(p.muted),
                    );
                });
            }
            for row in &t.rows {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.add_space(10.0);
                    let main = if row.error {
                        p.red
                    } else if row.sent {
                        p.accent
                    } else {
                        p.text
                    };
                    ui.label(RichText::new(&row.time).font(theme::mono(11.0)).color(p.muted));
                    ui.label(RichText::new(row.mark).font(theme::mono(11.5)).color(main));
                    ui.add_sized(
                        [44.0, 16.0],
                        egui::Label::new(
                            RichText::new(&row.kind).font(theme::mono(11.5)).color(main).strong(),
                        ),
                    );
                    ui.add_sized(
                        [58.0, 16.0],
                        egui::Label::new(RichText::new(&row.size).font(theme::mono(11.0)).color(p.muted)),
                    );
                    ui.label(RichText::new(&row.text).font(theme::mono(11.5)).color(main));
                });
            }
            ui.add_space(6.0);
        });
    // 注意:输出里的 inner_rect 是收缩之前的可用矩形,不是实际占位。
    // 实际占位 = min(内容高, 可用高)(纵向 auto_shrink 的语义)
    let box_rect = egui::Rect::from_min_size(
        timeline.inner_rect.min,
        egui::vec2(
            timeline.inner_rect.width(),
            timeline.content_size.y.min(timeline.inner_rect.height()),
        ),
    );
    ui.painter().set(
        bg,
        egui::Shape::Rect(egui::epaint::RectShape::new(
            box_rect,
            egui::CornerRadius::same(theme::radius_ctrl() as u8),
            p.input_bg,
            egui::Stroke::new(1.0, p.border),
            egui::StrokeKind::Inside,
        )),
    );

    // 内容:多行代码框(多行 JSON 很常见);连接后才能发,⌘↵ 也能发
    let can_send = t.is_connected() && !t.input.trim().is_empty();
    ui.add_space(8.0);
    theme::form_row(ui, ui_kit::t!("Content", "内容"), |ui| {
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                fmt_select(ui, "ws-send-kind", &ws_send_kinds(), &mut t.send_kind);
                // 按钮只画一次:别把绘制写进 if 条件(条件为真且没点中时会再画一个)
                let send_kind = if can_send {
                    theme::BtnKind::Primary
                } else {
                    theme::BtnKind::Secondary
                };
                if can_send && theme::button(ui, ui_kit::t!("Send", "发送"), send_kind).clicked() {
                    actions.push(TabAction::WsSend { tab_id: tab_id.to_string() });
                }
                if t.state == WS_IDLE {
                    ui.label(RichText::new(ui_kit::t!("Connect to send", "连接后可发送")).size(theme::fs_px(11.0)).color(p.muted));
                } else if can_send {
                    ui.label(RichText::new(ui_kit::t!("⌘↵ Send", "⌘↵ 发送")).size(theme::fs_px(11.0)).color(p.muted));
                }
            });
            let hint = if t.send_kind == 1 {
                ui_kit::t!("48 65 6c 6c 6f (whitespace between bytes is optional)", "48 65 6c 6c 6f(字节间空白可有可无)")
            } else {
                ui_kit::t!("Text to send (JSON, message…)", "要发送的文本(JSON、消息…)")
            };
            let resp = theme::code_box(
                ui,
                "ws-input",
                &mut t.input,
                ui.available_width(),
                3,
                hint,
            );
            if can_send
                && resp.has_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.command)
            {
                actions.push(TabAction::WsSend { tab_id: tab_id.to_string() });
            }
        })
    });
    ui.add_space(6.0);
    ui.label(
        RichText::new(ui_kit::t!(
            "WebSocket sends and receives by frame (text/binary/Ping) and automatically replies to Ping with Pong; TCP is a raw byte stream, each chunk read is logged as a row. The session runs in the background; closing the tab disconnects",
            "WebSocket 按帧收发(文本/二进制/Ping),收到 Ping 会自动回 Pong;TCP 是原始字节流,每次读到的字节块记一行。会话在后台进行,关掉标签即断开",
        ))
            .size(theme::fs_px(11.0))
            .color(p.muted),
    );
}
// ---------------------------------------------------------------- 二维码

pub const QR_SCALES: [u32; 6] = [4, 6, 8, 10, 12, 16];
const QR_SCALE_NAMES: [&str; 6] = ["4 px", "6 px", "8 px", "10 px", "12 px", "16 px"];
const QR_QUIETS: [u32; 7] = [0, 1, 2, 3, 4, 6, 8];
const QR_QUIET_NAMES: [&str; 7] = ["0", "1", "2", "3", "4", "6", "8"];

#[derive(Clone)]
pub struct QrTool {
    pub input: String,
    /// shujing_core::qr_tool::ALL_ECC 的下标
    pub ecc: usize,
    /// QR_SCALES 的下标(导出每模块像素)
    pub scale_idx: usize,
    /// 边距模块数(QR_QUIETS 的下标)
    pub quiet_idx: usize,
    /// 当前编码结果(输入或纠错等级变化时重算)
    pub matrix: Option<shujing_core::qr_tool::QrMatrix>,
    /// 版本/尺寸/掩码一行说明
    pub info: String,
    pub error: String,
    /// 已编码缓存的输入与纠错等级
    shown_input: String,
    shown_ecc: usize,
}

impl Default for QrTool {
    fn default() -> Self {
        QrTool {
            input: String::new(),
            ecc: 1, // M
            scale_idx: 2, // 8 px
            quiet_idx: 4, // 4 模块
            matrix: None,
            info: String::new(),
            error: String::new(),
            shown_input: String::new(),
            shown_ecc: usize::MAX,
        }
    }
}

impl QrTool {
    pub(crate) fn refresh(&mut self) {
        if self.shown_input == self.input && self.shown_ecc == self.ecc {
            return;
        }
        self.shown_input = self.input.clone();
        self.shown_ecc = self.ecc;
        self.matrix = None;
        self.info.clear();
        self.error.clear();
        let input = self.input.trim();
        if input.is_empty() {
            return;
        }
        let ecc = shujing_core::qr_tool::ALL_ECC[self.ecc].1;
        match shujing_core::qr_tool::encode(input, ecc) {
            Ok(m) => {
                self.info = ui_kit::tf!(
                    "Version {} ({}×{} modules) · ECC {} · Mask {}", "版本 {}({}×{} 模块) · 纠错 {} · 掩码 {}",
                    m.version,
                    m.size,
                    m.size,
                    ecc.name(),
                    m.mask
                );
                self.matrix = Some(m);
            }
            Err(e) => self.error = e,
        }
    }

    /// 当前导出参数(每模块像素、边距模块数)
    pub(crate) fn export_scale(&self) -> u32 {
        QR_SCALES[self.scale_idx]
    }

    pub(crate) fn export_quiet(&self) -> u32 {
        QR_QUIETS[self.quiet_idx]
    }
}

/// 二维码:内容自动生成,预览所见即导出所得
fn draw_qr(ui: &mut egui::Ui, tab_id: &str, t: &mut QrTool, wide: f32, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("QR Code", "二维码").to_string(),
        &ui_kit::t!("Generate PNG/SVG, export with version and ECC", "生成 PNG / SVG,带版本与纠错等级导出").to_string(),
    );
    ui.add_space(8.0);

    theme::form_row(ui, ui_kit::t!("Error correction", "纠错"), |ui| {
        ui.horizontal(|ui| {
            let labels: Vec<&str> = shujing_core::qr_tool::ALL_ECC.iter().map(|(l, _)| *l).collect();
            fmt_select(ui, "qr-ecc", &labels, &mut t.ecc);
            ui.label(
                RichText::new(ui_kit::t!("Higher levels resist more damage; the same content gets denser", "等级越高抗污损能力越强,同内容码点越密"))
                    .size(theme::fs_px(11.0))
                    .color(p.muted),
            );
        })
    });
    theme::form_field_multiline(ui, ui_kit::t!("Content", "内容"), "qr-input", &mut t.input, wide, 4);
    t.refresh();

    if !t.error.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new(&t.error).size(theme::fs_px(12.0)).color(p.red));
    }
    if !t.info.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new(&t.info).size(theme::fs_px(11.5)).color(p.muted));
    }

    // 预览:白底黑模块,尺寸随内容收缩(所见即导出所得,按当前导出边距)
    ui.add_space(8.0);
    if let Some(m) = &t.matrix {
        let quiet = t.export_quiet();
        let total_mod = m.size as f32 + 2.0 * quiet as f32;
        let side_w = ui.available_width().min(340.0).max(80.0);
        let px = ((side_w / total_mod).floor() as usize).max(2) as f32;
        let side = px * total_mod;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(theme::radius_ctrl() as u8),
            Color32::WHITE,
        );
        // 暗模块按行合并 run,一次一个矩形
        for y in 0..m.size {
            let mut x = 0usize;
            while x < m.size {
                if m.module(x, y) {
                    let start = x;
                    while x < m.size && m.module(x, y) {
                        x += 1;
                    }
                    let ox = (start as f32 + quiet as f32) * px;
                    let oy = (y as f32 + quiet as f32) * px;
                    painter.rect_filled(
                        Rect::from_min_size(
                            rect.min + egui::vec2(ox, oy),
                            egui::vec2((x - start) as f32 * px, px),
                        ),
                        0,
                        Color32::BLACK,
                    );
                } else {
                    x += 1;
                }
            }
        }
        ui.add_space(4.0);
        let out_px = (m.size as f32 + 2.0 * quiet as f32) * t.export_scale() as f32;
        ui.label(
            RichText::new(ui_kit::tf!(
                "Preview {}×{} px (auto-fit to window; export {}×{} px, {} px per module, {} module quiet zone)", "预览 {}×{} px(窗口内自动缩放;导出 {}×{} px,每模块 {} px,边距 {} 模块)",
                side as i32,
                side as i32,
                out_px as i32,
                out_px as i32,
                t.export_scale(),
                quiet
            ))
            .size(theme::fs_px(11.0))
            .color(p.muted),
        );
    } else if t.error.is_empty() {
        ui.label(
            RichText::new(ui_kit::t!("The QR code is generated as you type", "输入内容后自动生成二维码"))
                .size(theme::fs_px(12.0))
                .color(p.muted),
        );
    }

    // 导出:PNG(位图)与 SVG(矢量),尺寸/边距即预览所用参数
    ui.add_space(8.0);
    theme::form_row(ui, ui_kit::t!("Export", "导出"), |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(ui_kit::t!("Per module", "每模块")).size(theme::fs_px(11.5)).color(p.muted));
            fmt_select(ui, "qr-scale", &QR_SCALE_NAMES, &mut t.scale_idx);
            ui.label(RichText::new(ui_kit::t!("Quiet zone", "边距")).size(theme::fs_px(11.5)).color(p.muted));
            fmt_select(ui, "qr-quiet", &QR_QUIET_NAMES, &mut t.quiet_idx);
            if theme::button(ui, ui_kit::t!("Save PNG…", "保存 PNG…"), theme::BtnKind::Primary).clicked() {
                actions.push(TabAction::QrSave { tab_id: tab_id.to_string(), fmt: 0 });
            }
            if theme::button(ui, ui_kit::t!("Save SVG…", "保存 SVG…"), theme::BtnKind::Secondary).clicked() {
                actions.push(TabAction::QrSave { tab_id: tab_id.to_string(), fmt: 1 });
            }
        })
    });
    ui.add_space(6.0);
    ui.label(
        RichText::new(ui_kit::t!(
            "The smallest version and best mask are chosen automatically. PNG is a pixel image, SVG is vector and scales losslessly. Changing the error-correction level or content recalculates the code",
            "二维码按内容自动选择最小版本与最优掩码;PNG 是像素图、SVG 是矢量可无损缩放。纠错等级或内容一改,码点即重算",
        ))
            .size(theme::fs_px(11.0))
            .color(p.muted),
    );
}
// ---------------------------------------------------------------- 图片转换

const IMG_QUALITY_DEFAULT: &str = "85";

#[derive(Clone)]
pub struct ImpTool {
    /// 当前源文件路径(展示用)
    pub path: String,
    pub bytes: Option<Vec<u8>>,
    pub info: Option<shujing_core::img_tool::ImgInfo>,
    /// 加载/解码错误
    pub error: String,
    /// shujing_core::img_tool::all_out_formats() 的下标
    pub out_fmt: usize,
    /// JPEG 质量(1-100 的十进制文本)
    pub quality: String,
    /// 缩放宽/高:空=原尺寸;一边空(或 0)=按另一边等比
    pub resize_w: String,
    pub resize_h: String,
    pub result: Option<shujing_core::img_tool::ImgOut>,
    pub result_error: String,
    /// 源图缩略(后台解码生成)
    pub preview: Option<egui::TextureHandle>,
    pub loading: bool,
    pub converting: bool,
    gen: u64,
}

impl Default for ImpTool {
    fn default() -> Self {
        ImpTool {
            path: String::new(),
            bytes: None,
            info: None,
            error: String::new(),
            out_fmt: 1, // JPEG
            quality: IMG_QUALITY_DEFAULT.into(),
            resize_w: String::new(),
            resize_h: String::new(),
            result: None,
            result_error: String::new(),
            preview: None,
            loading: false,
            converting: false,
            gen: 0,
        }
    }
}

impl ImpTool {
    pub(crate) fn bump_gen(&mut self) -> u64 {
        self.gen += 1;
        self.gen
    }

    /// 选了新文件:清掉上一张的一切,等后台解码回报
    pub fn set_bytes(&mut self, path: String, bytes: Vec<u8>) {
        self.path = path;
        self.bytes = Some(bytes);
        self.info = None;
        self.error.clear();
        self.result = None;
        self.result_error.clear();
        self.preview = None;
        self.loading = true;
        self.converting = false;
    }

    /// 后台解码回报(代次不匹配=迟到消息,丢弃)
    pub fn load_done(
        &mut self,
        ctx: &egui::Context,
        gen: u64,
        result: Result<
            (
                shujing_core::img_tool::ImgInfo,
                Option<egui::ColorImage>,
            ),
            String,
        >,
    ) {
        if gen != self.gen {
            return;
        }
        self.loading = false;
        match result {
            Ok((info, thumb)) => {
                self.info = Some(info);
                self.preview = thumb.map(|ci| {
                    ctx.load_texture(
                        "img-preview",
                        ci,
                        egui::TextureOptions::default(),
                    )
                });
            }
            Err(e) => {
                self.error = e;
                self.info = None;
                self.preview = None;
                self.bytes = None;
            }
        }
    }

    /// 解析转换参数:UI 文本 → (输出格式, 质量, 缩放)
    pub fn parse_params(
        &self,
    ) -> Result<(shujing_core::img_tool::ImgFormat, u8, Option<(u32, u32)>), String> {
        let fmt = shujing_core::img_tool::all_out_formats()[self.out_fmt].1;
        let quality: u8 = if self.quality.trim().is_empty() {
            IMG_QUALITY_DEFAULT.parse().unwrap()
        } else {
            self.quality
                .trim()
                .parse::<u8>()
                .map_err(|_| ui_kit::tf!(
                    "JPEG quality must be an integer from 1 to 100, currently '{}'",
                    "JPEG 质量应是 1-100 的整数,当前「{}」",
                    self.quality.trim(),
                ))?
        };
        if !(1..=100).contains(&quality) {
            return Err(ui_kit::tf!(
                "JPEG quality must be an integer from 1 to 100, currently {quality}",
                "JPEG 质量应是 1-100 的整数,当前 {quality}",
            ));
        }
        let parse_side = |s: &str, name: &str| -> Result<u32, String> {
            let t = s.trim();
            if t.is_empty() {
                return Ok(0);
            }
            t.parse::<u32>()
                .map_err(|_| ui_kit::tf!("Resize {name} must be a non-negative integer, currently '{t}'", "缩放{name}应是非负整数,当前「{t}」"))
        };
        let w = parse_side(&self.resize_w, ui_kit::t!("width", "宽"))?;
        let h = parse_side(&self.resize_h, ui_kit::t!("height", "高"))?;
        let resize = if w == 0 && h == 0 {
            None
        } else {
            Some((w, h))
        };
        Ok((fmt, quality, resize))
    }

    /// 后台转换回报(代次不匹配=迟到消息,丢弃)
    pub fn convert_done(
        &mut self,
        gen: u64,
        result: Result<shujing_core::img_tool::ImgOut, String>,
    ) {
        if gen != self.gen {
            return;
        }
        self.converting = false;
        match result {
            Ok(out) => {
                self.result = Some(out);
                self.result_error.clear();
            }
            Err(e) => {
                self.result_error = e;
                self.result = None;
            }
        }
    }

    /// 结果是否可保存
    pub fn has_result(&self) -> bool {
        self.result.is_some()
    }
}

/// 图片转换:选择文件即加载预览;格式/质量/缩放即时可改,转换在后台进行
fn draw_img(ui: &mut egui::Ui, tab_id: &str, t: &mut ImpTool, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("Image Converter", "图片转换").to_string(),
        &ui_kit::t!("Convert between JPEG/PNG/BMP/GIF/WebP/TGA, with scaling", "JPEG / PNG / BMP / GIF / WebP / TGA 互转,可缩放").to_string(),
    );
    ui.add_space(8.0);

    // 文件行:选择 + 路径 + 信息
    theme::form_row(ui, ui_kit::t!("File", "文件"), |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if theme::button(ui, ui_kit::t!("Choose image…", "选择图片…"), theme::BtnKind::Primary).clicked() {
                    actions.push(TabAction::ImgPickFile { tab_id: tab_id.to_string() });
                }
                if !t.path.is_empty() {
                    let name = t
                        .path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&t.path)
                        .to_string();
                    ui.label(RichText::new(name).size(theme::fs_px(12.0)).color(p.text));
                }
            });
            if let Some(info) = &t.info {
                ui.label(
                    RichText::new(format!(
                        "{} · {}×{} · {}",
                        info.format,
                        info.width,
                        info.height,
                        humans_bytes(info.file_bytes)
                    ))
                    .size(theme::fs_px(11.0))
                    .color(p.muted),
                );
            } else if !t.path.is_empty() && t.loading {
                ui.label(RichText::new(ui_kit::t!("Decoding…", "解码中…")).size(theme::fs_px(11.0)).color(p.muted));
            }
        })
    });
    if !t.error.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new(&t.error).size(theme::fs_px(12.0)).color(p.red));
    }

    // 预览:源图缩略,按可用高度收缩
    if let Some(tex) = &t.preview {
        ui.add_space(8.0);
        let size = tex.size_vec2();
        let avail = ui.available_width().min(340.0);
        let scale = (avail / size.x).min(1.0);
        let shown = size * scale;
        // add_sized 是下限:纹理会按自然尺寸撑爆页面,必须用 max_size 约束
        ui.add(
            egui::Image::new((tex.id(), size))
                .max_size(egui::vec2(shown.x, shown.y)),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(ui_kit::tf!("Preview {}×{} px", "预览 {}×{} px", size.x as i32, size.y as i32))
                .size(theme::fs_px(11.0))
                .color(p.muted),
        );
    }

    // 输出参数
    ui.add_space(8.0);
    let out_fmt = shujing_core::img_tool::all_out_formats()
        .get(t.out_fmt)
        .map(|(_, f)| *f);
    theme::form_row(ui, ui_kit::t!("Output", "输出"), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let names: Vec<&str> = shujing_core::img_tool::all_out_formats()
                .iter()
                .map(|(l, _)| *l)
                .collect();
            fmt_select(ui, "img-out", &names, &mut t.out_fmt);
            if out_fmt == Some(shujing_core::img_tool::ImgFormat::Jpeg) {
                ui.label(RichText::new(ui_kit::t!("Quality", "质量")).size(theme::fs_px(11.5)).color(p.muted));
                theme::field_hint(ui, "img-quality", &mut t.quality, 52.0, false, "85");
            }
            ui.label(RichText::new(ui_kit::t!("Width", "缩放宽")).size(theme::fs_px(11.5)).color(p.muted));
            theme::field_hint(ui, "img-w", &mut t.resize_w, 60.0, false, ui_kit::t!("Original", "原尺寸"));
            ui.label(RichText::new(ui_kit::t!("Height", "高")).size(theme::fs_px(11.5)).color(p.muted));
            theme::field_hint(ui, "img-h", &mut t.resize_h, 60.0, false, ui_kit::t!("Auto", "等比"));
            let can = t.bytes.is_some() && !t.loading && !t.converting;
            if theme::button(ui, ui_kit::t!("Convert", "转换"), theme::BtnKind::Primary).clicked() {
                actions.push(TabAction::ImgConvert { tab_id: tab_id.to_string() });
            }
            let _ = can;
        })
    });
    if t.converting {
        ui.add_space(4.0);
        ui.label(RichText::new(ui_kit::t!("Converting…", "转换中…")).size(theme::fs_px(11.5)).color(p.muted));
    }
    if !t.result_error.is_empty() {
        ui.add_space(6.0);
        ui.label(
            RichText::new(&t.result_error)
                .size(theme::fs_px(12.0))
                .color(p.red),
        );
    }

    // 结果:格式/尺寸/大小 + 保存
    if let Some(out) = &t.result {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(
                RichText::new(ui_kit::tf!(
                    "Converted: {} · {}×{} · {}", "已转换:{} · {}×{} · {}",
                    out.format.name(),
                    out.width,
                    out.height,
                    humans_bytes(out.bytes.len())
                ))
                .size(theme::fs_px(12.0))
                .color(p.green),
            );
            if theme::button(ui, ui_kit::t!("Save…", "保存…"), theme::BtnKind::Secondary).clicked() {
                actions.push(TabAction::ImgSave { tab_id: tab_id.to_string() });
            }
        });
    }

    ui.add_space(6.0);
    ui.label(
        RichText::new(ui_kit::t!(
            "Reads PNG / JPEG / BMP / GIF / WebP / TGA; outputs PNG / JPEG / BMP / GIF and WebP (lossless only). Leave resize empty for the original size; leave one side empty to scale proportionally. Transparent pixels are flattened onto white for JPEG",
            "支持 PNG / JPEG / BMP / GIF / WebP / TGA 读取;输出 PNG / JPEG / BMP / GIF 与 WebP(WebP 仅无损)。缩放留空=原尺寸,一边留空=按另一边等比;JPEG 的透明像素会合成到白底",
        ))
            .size(theme::fs_px(11.0))
            .color(p.muted),
    );
}

/// 字节数的人话表示(KB/MB)
fn humans_bytes(n: usize) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    } else if n >= 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{n} B")
    }
}



pub fn toolbox_jwt_sample_for_shot() -> String {
    use base64::Engine as _;
    let b64 = |b: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
    let h = b64(br#"{"alg":"HS256","typ":"JWT"}"#);
    let now = chrono::Local::now().timestamp();
    let p = b64(
        format!(r#"{{"sub":"demo","name":"数镜 样例","iat":{},"exp":{}}}"#, now - 300, now + 3600)
            .as_bytes(),
    );
    let sig = shujing_core::hashing::hmac_bytes(
        shujing_core::hashing::Algo::Sha256,
        b"k",
        format!("{h}.{p}").as_bytes(),
    );
    format!("{h}.{p}.{}", b64(&sig))
}

/// 测试入口:直接调用转换纯函数(渲染层每帧算,这里给行为测试用)
#[cfg(test)]
pub fn toolbox_codec_convert_for_test(mode: usize, input: &str) -> String {
    codec_convert(mode, input).unwrap_or_default()
}

#[cfg(test)]
pub fn toolbox_timestamp_for_test(v: i64) -> String {
    format_ts(if v > 1_000_000_000_000 { v } else { v * 1000 })
}

#[cfg(test)]
pub fn toolbox_hmac_for_test(algo: usize, key: &str, data: &str, fmt: usize) -> String {
    hmac_out(algo, key, data, fmt)
}

#[cfg(test)]
pub fn toolbox_digest_block_for_test(
    digests: &shujing_core::hashing::Digests,
    upper: bool,
) -> String {
    // 测试要的是可复制的原始文本(不带显示用的续行缩进)
    digest_block(digests, upper, false)
}

#[cfg(test)]
mod rsa_tests {
    /// 页面的下拉表与 core 的枚举一一对应(改了一边,另一边要跟着改)
    #[test]
    fn tables_match_core() {
        use shujing_core::rsa_tool as rsa;
        assert_eq!(super::RSA_HASH_NAMES.len(), rsa::Hash::ALL.len());
        for (i, name) in super::RSA_HASH_NAMES.iter().enumerate() {
            assert_eq!(rsa::Hash::ALL[i].name(), *name);
        }
        assert_eq!(super::RSA_GEN_BIT_NAMES.len(), rsa::GEN_BITS.len());
        for (i, name) in super::RSA_GEN_BIT_NAMES.iter().enumerate() {
            assert_eq!(rsa::GEN_BITS[i].to_string(), *name);
        }
        // 文本/密文格式的下标语义(与 sm4 的 TextFmt 同序)
        assert_eq!(super::RSA_TEXT_FMTS, ["UTF-8", "Hex", "Base64"]);
        assert_eq!(super::RSA_DATA_FMTS, ["Base64", "Hex"]);
    }

    /// 生成的代次纪律:进行中不重复发起;迟到的结果(代次不对)丢弃;
    /// 对得上代次的结果才回填
    #[test]
    fn generate_generation_discards_stale_results() {
        let mut t = super::RsaTool::default();
        let g1 = t.start_generate(2048).unwrap();
        assert!(t.generating);
        assert!(t.start_generate(4096).is_none(), "进行中不应再发起");
        assert!(t.start_generate(1234).is_none(), "非法位数不应发起");
        // 迟到消息:不是当前代次,状态原样不动
        assert!(!t.finish_generate(g1 + 1, Ok(("stale-priv".into(), "stale-pub".into()))));
        assert!(t.generating, "迟到消息不该清掉进行中标记");
        assert!(t.private_key.is_empty() && t.public_key.is_empty(), "迟到消息不该回填");
        // 当前代次:回填
        assert!(t.finish_generate(g1, Ok(("priv".into(), "pub".into()))));
        assert!(!t.generating);
        assert_eq!((t.private_key.as_str(), t.public_key.as_str()), ("priv", "pub"));
        // 再来一代:上一代迟到的失败不该显示
        let g2 = t.start_generate(1024).unwrap();
        assert!(!t.finish_generate(g1, Err("上一代的失败".into())));
        assert!(t.gen_error.is_none() && t.generating);
        assert!(t.finish_generate(g2, Err("这一代的失败".into())));
        assert_eq!(t.gen_error.as_deref(), Some("这一代的失败"));
        assert!(!t.generating);
    }
}

#[cfg(test)]
mod ws_tests {
    use super::*;
    use shujing_core::ws_tool::{Command, FrameKind, NetEvent};

    fn connected() -> (WsTool, tokio::sync::mpsc::UnboundedReceiver<Command>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut t = WsTool::default();
        assert_eq!(t.on_connecting(tx), 1);
        assert_eq!(t.state, WS_CONNECTING);
        assert!(!t.is_connected() && !t.can_connect());
        t.on_event(1, NetEvent::Connected { summary: "HTTP 101 Switching Protocols · 3 ms".into() });
        assert_eq!(t.state, WS_CONNECTED);
        assert!(t.is_connected());
        (t, rx)
    }

    /// 状态机(不接后台,确定性):连接中 → 已连接 → 关闭中(通道里收到 Close)→ 已结束;
    /// 旧代次的事件丢弃;失败也回到"可重连"
    #[test]
    fn session_state_machine() {
        let (mut t, mut rx) = connected();
        assert!(t.note.contains("已连接") && t.note.contains("HTTP 101"));
        // 旧代次:丢弃
        t.on_event(0, NetEvent::Failed { message: "stale".into() });
        assert_eq!(t.state, WS_CONNECTED);
        assert_eq!(t.rows.len(), 1);
        // 发送:通道里收到对应指令
        t.input = "hi".into();
        t.send_input();
        assert_eq!(rx.try_recv().unwrap(), Command::SendText("hi".into()));
        t.send_kind = 1;
        t.input = "01 02".into();
        t.send_input();
        assert_eq!(rx.try_recv().unwrap(), Command::SendBinary(vec![1, 2]));
        // 非法 Hex:进时间线、不发送
        t.input = "zz".into();
        t.send_input();
        assert!(rx.try_recv().is_err(), "非法 Hex 不该发出去");
        assert!(t.rows.last().unwrap().error && t.rows.last().unwrap().text.contains("Hex"));
        t.command(Command::Ping(b"hb".to_vec()));
        assert_eq!(rx.try_recv().unwrap(), Command::Ping(b"hb".to_vec()));
        // 本地关闭:进入关闭中,通道里收到 Close;此时不能再发
        t.close();
        assert_eq!(t.state, WS_CLOSING);
        assert!(!t.is_connected() && !t.can_connect());
        assert_eq!(rx.try_recv().unwrap(), Command::Close);
        // 对端确认 → 已结束;之后可以重连
        t.on_event(1, NetEvent::Closed { code: Some(1000), reason: String::new(), detail: "本地发起关闭,对端已确认".into() });
        assert_eq!(t.state, WS_ENDED);
        assert!(t.can_connect());
        assert!(t.note.contains("关闭码 1000"));
        // 重连是新的一场:代次 +1、时间线清空
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(t.on_connecting(tx), 2);
        assert!(t.rows.is_empty());
        // 失败 → 已结束(可重连),时间线红行
        t.on_event(2, NetEvent::Failed { message: "连接被拒绝".into() });
        assert_eq!(t.state, WS_ENDED);
        assert!(t.can_connect() && t.rows.last().unwrap().error);
    }

    /// 事件 → 时间线行:方向、类型、大小、预览、说明
    #[test]
    fn events_become_rows() {
        let (mut t, _rx) = connected();
        t.on_event(1, NetEvent::Frame { sent: true, kind: FrameKind::Text, data: "a\nb".as_bytes().to_vec(), note: String::new() });
        t.on_event(1, NetEvent::Frame { sent: false, kind: FrameKind::Binary, data: vec![0xff, 0x00], note: String::new() });
        t.on_event(1, NetEvent::Frame { sent: false, kind: FrameKind::Ping, data: b"hb".to_vec(), note: "已自动回复 Pong".into() });
        t.on_event(1, NetEvent::Closed { code: None, reason: String::new(), detail: "连接断开(对端没有发关闭帧就断了)".into() });
        let rows: Vec<String> = t.rows.iter().map(|r| format!("{} {} {} {}{}", r.mark, r.kind, r.size, r.text, if r.sent { " [sent]" } else { "" })).collect();
        assert_eq!(
            rows,
            vec![
                "● 已连接  HTTP 101 Switching Protocols · 3 ms".to_string(),
                "→ 文本 3 B a\\nb [sent]".to_string(),
                "← 二进制 2 B ff 00".to_string(),
                "← Ping 2 B hb  (已自动回复 Pong)".to_string(),
                "● 已关闭  无关闭帧 · 连接断开(对端没有发关闭帧就断了)".to_string(),
            ]
        );
        assert!(t.timeline_text().lines().count() == 5);
        // 时间线有上限:更早的行被丢掉
        for i in 0..(WS_MAX_ROWS + 5) {
            t.push("●", "x", String::new(), i.to_string(), false, false);
        }
        assert_eq!(t.rows.len(), WS_MAX_ROWS);
        assert_eq!(t.rows.last().unwrap().text, (WS_MAX_ROWS + 4).to_string());
    }

    /// 地址不合法:不建会话,直接进时间线
    #[test]
    fn bad_endpoint_is_immediate() {
        let mut t = WsTool::default();
        t.on_bad_endpoint("主机名为空".into());
        assert_eq!(t.state, WS_ENDED);
        assert!(t.can_connect());
        assert_eq!(t.rows.len(), 1);
        assert!(t.rows[0].error && t.rows[0].text == "主机名为空");
        assert_eq!(ws_endpoint_note("ws://"), ("主机名为空".to_string(), true));
        assert_eq!(ws_endpoint_note("127.0.0.1:9").1, false);
    }
}

/// 文案表的英文模式断言。这些表(原 const 数组,现在是随语言走的函数)和
/// 枚举显示名映射的返回值都喂给直绘/下拉显示,不进节点树——
/// render_test::toolbox_english_pages_have_no_cjk 抓不到它们
#[cfg(test)]
mod i18n_tables {
    use super::*;
    use shujing_core::ws_tool::{EndpointKind, FrameKind};

    fn has_cjk(s: &str) -> bool {
        s.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
    }

    #[test]
    fn tables_have_no_cjk_in_english_mode() {
        let _scope = ui_kit::i18n::english_scope(true);
        let mut zh = Vec::new();
        let mut check = |what: &str, s: &str| {
            if has_cjk(s) {
                zh.push(format!("{what}: {s}"));
            }
        };
        for (cat, name, _) in tools() {
            check("tools 分类", cat);
            check("tools 名称", name);
        }
        for s in codec_modes() {
            check("codec_modes", s);
        }
        for s in hash_modes() {
            check("hash_modes", s);
        }
        for (v, d) in hmac_fmts() {
            check("hmac_fmts 值", v);
            check("hmac_fmts 显示", d);
        }
        check("copied", copied());
        for (n, e) in regex_presets() {
            check("regex_presets 名", n);
            check("regex_presets 表达式", e);
        }
        for s in http_body_modes() {
            check("http_body_modes", s);
        }
        for s in rsa_ops() {
            check("rsa_ops", s);
        }
        for s in rsa_mgf1s() {
            check("rsa_mgf1s", s);
        }
        for s in ws_send_kinds() {
            check("ws_send_kinds", s);
        }
        for i in 0..FK_PRESET_KEYS.len() {
            check("fk_preset_name", fk_preset_name(i));
            // 只查字段名:param 里的枚举/固定文本是生成的数据内容,故意保持中文
            for f in fk_preset_fields(i) {
                check("fk_preset_fields 字段名", &f.name);
            }
        }
        for (k, n) in shujing_core::faker::all_kinds() {
            check("faker 类型名(core)", n);
            check("fk_param_hint", &fk_param_hint(match k {
                shujing_core::faker::Kind::Name => 0,
                shujing_core::faker::Kind::Mobile => 1,
                shujing_core::faker::Kind::IdCard => 2,
                shujing_core::faker::Kind::Email => 3,
                shujing_core::faker::Kind::Uuid => 4,
                shujing_core::faker::Kind::Int => 5,
                shujing_core::faker::Kind::Decimal => 6,
                shujing_core::faker::Kind::Date => 7,
                shujing_core::faker::Kind::Timestamp => 8,
                shujing_core::faker::Kind::Enum => 9,
                shujing_core::faker::Kind::Ipv4 => 10,
                shujing_core::faker::Kind::Fixed => 11,
            }));
        }
        for k in [EndpointKind::Ws, EndpointKind::Wss, EndpointKind::Tcp] {
            check("ws 端点名(core)", k.name());
        }
        for k in [
            FrameKind::Text,
            FrameKind::Binary,
            FrameKind::Ping,
            FrameKind::Pong,
            FrameKind::Close,
        ] {
            check("ws 帧名(core)", k.name());
        }
        assert!(zh.is_empty(), "英文模式下文案表仍有中文:\n{}", zh.join("\n"));
    }

    /// 默认(中文)模式下文案表与迁移前逐字一致——const 改函数不许改默认值
    #[test]
    fn tables_keep_chinese_by_default() {
        assert!(!ui_kit::i18n::is_english(), "测试线程不该是英文(其他测试的 english_scope 不该泄漏)");
        assert_eq!(codec_modes()[0], "Base64 编码");
        assert_eq!(hash_modes(), ["文本摘要", "HMAC", "文件"]);
        assert_eq!(copied(), "已复制到剪贴板");
        assert_eq!(rsa_ops(), ["加密", "解密", "签名", "验签"]);
        assert_eq!(ws_send_kinds(), ["文本", "二进制(Hex)"]);
        assert_eq!(http_body_modes(), ["无", "JSON", "表单", "原文"]);
        assert_eq!(fk_preset_name(1), "订单表");
        assert_eq!(fk_preset_fields(0)[2].name, "身份证号");
        assert_eq!(shujing_core::faker::all_kinds()[0].1, "中文姓名");
        assert_eq!(EndpointKind::Ws.name(), "WebSocket(明文)");
        assert_eq!(FrameKind::Binary.name(), "二进制");
        assert_eq!(fk_param_hint(9), "选项一,选项二,选项三");
        let (_, name, _) = tools()[13];
        assert_eq!(name, "二维码");
    }
}
