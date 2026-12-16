//! 开发工具箱:每个工具一个独立标签页(批次131 导航迁去侧栏树)。
//!
//! 工具页的设计语言(批次132 对齐 CPUI;新页面照此写,别再直接堆表单组件):
//! - 开头 tool_header:只有一句说明(工具名在标签页上,页内不重复)
//! - 分段用 tool_section(标题粗体主文字色;可带右侧操作:tool_section_head);
//!   多模式用 tool_tabs(分段控件,与应用标签条的下划线式区分开)
//! - 字段一律"标签在上":单行 tool_field、多行 tool_field_ml、下拉 tool_select,
//!   并排进 tool_row。标签是粗体主文字色(CPUI ui.field),不是灰色小字
//! - 输出/长内容用 tool_block(标题行右侧放复制等幽灵操作),列表用 tool_card
//!   (透明底 + 描边,与输入框的 surface 填充区分开:一眼看得出哪是输入哪是结果)
//! - 空态给占位提示,不摆一排没有值的标签;报错只在用户开始输入之后出现
//! - 页脚说明统一 tool_note
//!
//! 两条布局纪律(都是"像素上才看得出来"的坑,各有哨兵/测试兜底):
//! - 任何一行都不能比页面宽:整页滚动区会跟着内容撑宽,全宽元素全顶到窗口边。
//!   复合行用 tool_flex_row(右到左排,弹性框吃剩余宽度),别估文字宽度
//! - 垂直居中的横排别给整页剩余高度:这一行会撑满整页。tool_flex_row 内部已限成一行高
//!   (toolbox_pages_never_overflow_horizontally 断言两条都不发生)
use ui_kit::theme::RespTip;

use crate::app::ToolboxTab;
use crate::table_view::TabAction;
use crate::theme;
use chrono::Datelike;
use egui::{Color32, Rect, RichText};
use shujing_core::hashing::Algo;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// 标签槽:字段标签行的固定高度与标签到控件的间距(同行控件的顶边都按它对齐)
fn label_slot() -> f32 {
    theme::fs_px(18.0)
}
const LABEL_GAP: f32 = 6.0;

/// 工具条目:(分类, 名称)。分类只用于导航分组。文案随界面语言走,所以是函数不是 const
pub(crate) fn tools() -> [(&'static str, &'static str, Tool); 15] {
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

/// 工具的显示名(标签页标题/侧栏树行共用)
pub(crate) fn tool_name(tool: Tool) -> &'static str {
    tools()
        .iter()
        .find(|(_, _, t)| *t == tool)
        .map(|(_, n, _)| *n)
        .unwrap_or("工具")
}

/// 工具页头:只有一句说明(12.5 次文字色)。工具名已经在标签页和侧栏行上,
/// 页内再写一遍是重复——批次132 之前"哈希 / HMAC"上下挨着出现两遍
fn tool_header(ui: &mut egui::Ui, desc: &str) {
    ui.label(RichText::new(desc.to_owned()).size(theme::fs_px(12.5)).color(theme::c().text2));
}

/// 工具页段落:小节标题(13 粗体主文字色)+ 内容。段前 20px、标题下 8px:
/// 段与段之间靠它拉开层级(字段之间只有 6-10px)。只有一个字段的段不用套它,
/// 字段标签本身就是标题
fn tool_section<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    tool_section_head(ui, title, |_| {}, add)
}

/// 带头部操作的段落:标题在左(粗体主文字色),操作在右(Outline/幽灵按钮)。
/// 操作的点击结果由调用方的闭包自己带走(函数只返回内容的返回值)
fn tool_section_head<R>(
    ui: &mut egui::Ui,
    title: &str,
    head: impl FnOnce(&mut egui::Ui),
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let p = theme::c();
    ui.add_space(20.0);
    let w = ui.available_width();
    let _ = ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(ui.cursor().min, egui::vec2(w, f32::INFINITY)))
            .layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(RichText::new(title.to_owned()).size(theme::fs_px(13.0)).strong().color(p.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), head);
            });
        },
    );
    ui.add_space(8.0);
    add(ui)
}

/// 幽灵文字按钮(块标题/段标题右侧的第三优先级动作):24pt 高、次文字色,
/// 悬停垫底并升到主文字色。theme::button 是 28pt,放在标题行里会把行撑高一截
fn ghost_button(ui: &mut egui::Ui, label: &str) -> bool {
    theme::button_ex(ui, label, None, theme::BtnKind::Ghost, 24.0, None).clicked()
}

/// 只读结果框:与输入框同款的框,等宽值 + 右侧复制图标(悬停才提亮)。
/// 转换类工具的"输出"用它,不再是一行裸文本。返回是否点了复制
fn tool_readout(ui: &mut egui::Ui, id: &str, text: &str, width: f32) -> bool {
    let p = theme::c();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, theme::field_h()), egui::Sense::hover());
    let radius = egui::CornerRadius::same(theme::radius_ctrl() as u8);
    ui.painter().rect_filled(rect, radius, p.input_bg);
    ui.painter().rect_stroke(rect, radius, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    // 值超长时在框内裁掉(和只读输入框一个行为),复制拿到的是全文
    let btn_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 16.0, rect.center().y),
        egui::vec2(22.0, 22.0),
    );
    let inner = egui::Rect::from_min_max(rect.min + egui::vec2(10.0, 0.0), egui::pos2(btn_rect.left() - 2.0, rect.bottom()));
    let painter = ui.painter_at(inner);
    let g = painter.layout_no_wrap(text.to_owned(), theme::mono(12.5), p.text);
    painter.galley(egui::pos2(inner.left(), rect.center().y - g.size().y / 2.0), g, p.text);
    let tip = || ui_kit::t!("Copy", "复制").to_string();
    let br = ui.interact(btn_rect, egui::Id::new((id, "copy")), egui::Sense::click());
    let hot = br.hovered();
    if hot {
        ui.painter().rect_filled(btn_rect, radius, p.hover);
    }
    crate::icons::paint_icon(ui.painter(), &crate::icons::COPY, btn_rect.center(), 14.0, if hot { p.text } else { p.muted });
    br.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip()));
    br.on_hover_cursor(egui::CursorIcon::PointingHand).tip(tip()).clicked()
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
    let w = wide.min(ui.available_width());
    tool_col(ui, label, w, |ui| theme::multiline_box_hinted(ui, id_salt, text, w, rows, hint))
}

/// 字段标签(标签在上):占一行标签槽,文字垂直居中。粗体主文字色(CPUI ui.field
/// 的标签语言)——11.5 的灰色常规体像注释,一页十几个字段读下来没有骨架
fn tool_label(ui: &mut egui::Ui, label: &str) {
    let p = theme::c();
    let g = ui.painter().layout_no_wrap(label.to_owned(), theme::bold(theme::fs_px(12.5)), p.text);
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), label_slot()), egui::Sense::hover());
    ui.painter().galley(
        egui::pos2(rect.left(), rect.center().y - g.size().y / 2.0),
        g,
        p.text,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label));
}

/// 列头标签(字段表的"列名 / 类型 / 参数"):比段标题和字段标签低一级——
/// 12 次文字色常规体,不然"字段"标题下面紧跟着四个一样粗的列名
fn tool_label_dim(ui: &mut egui::Ui, label: &str) {
    let p = theme::c();
    let g = ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::proportional(theme::fs_px(12.0)), p.text2);
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), label_slot()), egui::Sense::hover());
    ui.painter().galley(
        egui::pos2(rect.left(), rect.center().y - g.size().y / 2.0),
        g,
        p.text2,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label));
}

/// 文本的自然宽度:"输入框 + 按钮"这类要精确分配宽度的行用它
fn text_w(ui: &egui::Ui, text: &str, font: egui::FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
        .size()
        .x
}

/// 单行文本的超长裁切(尾部省略):给画出来的只读值用——输入框和标签自带裁切,
/// 直接 painter 画的没有,不裁会越过卡片边框
fn clip_job(text: &str, max_w: f32, font: egui::FontId) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, Color32::PLACEHOLDER);
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    job
}

/// theme::button 按钮的自然宽度(左右各 13px 内边距 + 13 常规体文字)
fn button_w(ui: &egui::Ui, label: &str) -> f32 {
    26.0 + text_w(ui, label, egui::FontId::proportional(theme::fs_px(13.0)))
}

/// 横排里的字段标签:自然宽度(tool_label 会占满所在列的宽度,横排里不能用)
fn tool_label_inline(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.label(RichText::new(label.to_owned()).size(theme::fs_px(12.5)).strong().color(theme::c().text))
}

/// 横排里的定宽小格(表格列头/数据行逐列同宽,天然对齐)。宽度必须显式给:
/// 不给的话子区域会取"本行剩余全宽",内容一占满,后面的格就被挤到下一行
fn tool_cell<R>(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    // egui 只在"按尺寸分配"时才折行;显式 max_rect 的子格不走那条路,放不下会直接
    // 溢出到右边——而整页滚动区会跟着内容撑宽,页面上所有全宽元素一起变宽
    // (批次129 的 WS 页:地址行溢出 10pt,时间线框顶到了窗口边)。
    // 所以放不下就先换行(不在行首才换:行首还放不下是窗口太窄,只能溢出)
    let layout = ui.layout();
    if layout.main_wrap() && layout.is_horizontal() {
        let avail = ui.available_rect_before_wrap();
        let at_row_start = avail.left() <= ui.max_rect().left() + 0.5;
        if !at_row_start && width > avail.width() {
            ui.end_row();
        }
    }
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(ui.cursor().min, egui::vec2(width, f32::INFINITY)))
            .layout(egui::Layout::top_down(egui::Align::Min)),
        add,
    )
    .inner
}

/// 标签在上的一列(宽 `width`):标签 + 控件。并排在 tool_row 里时每列自成一个
/// 纵向子区域,纵向间距固定 5px
fn tool_col<R>(ui: &mut egui::Ui, label: &str, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    tool_cell(ui, width, |ui| {
        ui.spacing_mut().item_spacing.y = LABEL_GAP;
        tool_label(ui, label);
        add(ui)
    })
}

/// 单行输入框(标签在上)
fn tool_field(
    ui: &mut egui::Ui,
    label: &str,
    id_salt: &str,
    text: &mut String,
    width: f32,
    hint: &str,
) -> egui::Response {
    tool_col(ui, label, width, |ui| theme::field_hint(ui, id_salt, text, width, false, hint))
}

/// 下拉框(标签在上;值是下标)。返回是否选中了新值
fn tool_select(
    ui: &mut egui::Ui,
    label: &str,
    id: &str,
    names: &[&str],
    selected: &mut usize,
    width: f32,
) -> bool {
    tool_col(ui, label, width, |ui| fmt_select_w(ui, id, names, selected, width))
}

/// 下拉框(标签在上;值是任意字符串,options = [(值, 显示)])。返回选中的新值
fn tool_select_val(
    ui: &mut egui::Ui,
    label: &str,
    id: &str,
    selected: &str,
    options: &[(String, String)],
    width: f32,
) -> Option<String> {
    tool_col(ui, label, width, |ui| theme::select(ui, id, selected, options, width))
}

/// 参数行:并排若干"标签在上"的列(tool_col/tool_field/tool_select)或裸控件
/// (tool_ctl)。列间距 12px、顶对齐——控件的顶边都落在标签槽之下
fn tool_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    // 整行宽度的折行横排(horizontal_top 不折行,溢出没有兜底);顶对齐
    let avail = ui.available_rect_before_wrap();
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(avail)
            .layout(egui::Layout::left_to_right(egui::Align::Min).with_main_wrap(true)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            add(ui)
        },
    )
    .inner
}

/// 复合行(请求行/地址行):右侧控件按右到左依次排,弹性输入框吃掉剩余宽度。
/// 宽度都是"画出来多少算多少",不估文字宽——估小了整行横向溢出,会把整页撑宽
fn tool_flex_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    // 子区域只给一行高、内容超了再长(与 ui.horizontal 同款):垂直居中的横排里
    // 每个控件的"框"会撑满可用高度,可用高度若是整页剩余高度,这一行就吃掉整页
    let avail = ui.available_rect_before_wrap();
    let first_row = egui::Rect::from_min_size(avail.min, egui::vec2(avail.width(), ui.spacing().interact_size.y));
    let out = ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(first_row)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            add(ui)
        },
    );
    // 行高兜底:子区域若拿到整页剩余高度,这一行会撑满整页,后面的内容全被挤出
    // 视口(批次129 踩过:只有看像素才发现)。一行复合控件不该超过 3 个控件高
    let h = out.response.rect.height();
    if h > theme::field_h() * 3.0 {
        OVERFLOW.with(|o| o.borrow_mut().push(("flex-row".to_owned(), h)));
    }
    out.inner
}

/// 行内裸控件(按钮/下拉):上方垫出一个标签行,与同行字段的框顶边对齐;
/// `ctl_h` 是控件自身高度,不足 field_h 的部分上下均分(按钮 28 在 30 的框里居中)
fn tool_ctl_h<R>(ui: &mut egui::Ui, ctl_h: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(label_slot() + LABEL_GAP + (theme::field_h() - ctl_h).max(0.0) / 2.0);
        add(ui)
    })
    .inner
}

/// 无标签行里的裸控件(字段表/请求头表的删除按钮、唯一开关):占一个 field_h 高的格,
/// 控件在格内垂直居中——与同行输入框同高同中心,不管外层横排是顶对齐还是居中。
/// 用 tool_ctl 会多垫一个标签槽,删除按钮落到输入框下方半个行高(批次132 之前
/// HTTP / 测试数据页的 × 都是这么歪的)。
/// 格子按矩形分配、不用 ui.vertical 包:vertical 子区从可用矩形的左上角起排,放进
/// 右到左的复合行里会跑到行首,把后面的控件挤到负坐标(只有把节点矩形打出来才看得见)
fn tool_ctl_bare<R>(ui: &mut egui::Ui, size: egui::Vec2, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size.x, theme::field_h()), egui::Sense::hover());
    // new_child 不推进父光标:格子已经在上一行按 field_h 分配好了
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    add(&mut child)
}

/// "名称 / 值 / 删除"行表(HTTP 与 WebSocket 的请求头共用):每行一个复合控件,
/// 名称列定宽、值吃剩余宽度、删除在行尾垂直居中。删除收集到循环后统一应用
/// (避免同帧 id 复用)。控件 id = `{id_prefix}-hk-{i}` / `{id_prefix}-hv-{i}`
fn kv_rows(ui: &mut egui::Ui, id_prefix: &str, name_hint: &str, value_hint: &str, rows: &mut Vec<(String, String)>) {
    if rows.is_empty() {
        // 空表给一行占位:段标题下面 otherwise 是一片空白
        tool_note(ui, &ui_kit::t!("No headers yet — use “+ Add header” on the right", "还没有请求头,点右上角「+ 添加」添加"));
        return;
    }
    let w_k = 220.0_f32.min(ui.available_width() * 0.4);
    let mut remove: Option<usize> = None;
    ui.spacing_mut().item_spacing.y = 8.0;
    for (i, (k, v)) in rows.iter_mut().enumerate() {
        tool_flex_row(ui, |ui| {
            tool_ctl_bare(ui, egui::vec2(28.0, 28.0), |ui| {
                if tool_remove(ui) {
                    remove = Some(i);
                }
            });
            let w_v = (ui.available_width() - w_k - 8.0).max(120.0);
            theme::field_hint(ui, &format!("{id_prefix}-hv-{i}"), v, w_v, false, value_hint);
            theme::field_hint(ui, &format!("{id_prefix}-hk-{i}"), k, w_k, false, name_hint);
        });
    }
    if let Some(i) = remove {
        rows.remove(i);
    }
}

/// tool_ctl_h 的按钮高度版(28pt 按钮)
fn tool_ctl<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    tool_ctl_h(ui, 28.0, add)
}

/// 行内复选框(在字段行里与框垂直居中)
fn tool_check(ui: &mut egui::Ui, checked: &mut bool, label: &str) -> egui::Response {
    tool_ctl_h(ui, 18.0, |ui| theme::checkbox(ui, checked, label))
}

/// 行删除按钮:图标(悬停才提亮),不再是和输入框等高的描边方块。
/// 返回是否点击
fn tool_remove(ui: &mut egui::Ui) -> bool {
    ui_kit::widgets::tool_button(
        ui,
        Some(&crate::icons::X),
        "",
        &ui_kit::t!("Remove this row", "删除此行").to_string(),
    )
}

/// 内容块:标题行(标题 + 备注在左,调用方的操作按钮在右)+ 等宽框。
/// `text` 是框里编辑的真实存储:只读展示传临时副本,可编辑的(RSA 密钥)传原值。
/// 返回标题行操作的返回值
#[allow(clippy::too_many_arguments)]
fn tool_block<R>(
    ui: &mut egui::Ui,
    title: &str,
    note: &str,
    note_color: egui::Color32,
    id: &str,
    text: &mut String,
    width: f32,
    rows: usize,
    hint: &str,
    head: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(ui.cursor().min, egui::vec2(width, f32::INFINITY)))
            .layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            ui.spacing_mut().item_spacing.y = LABEL_GAP;
            let r = ui
                .horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    tool_label_inline(ui, title);
                    if !note.is_empty() {
                        ui.label(RichText::new(note.to_owned()).size(theme::fs_px(11.5)).color(note_color));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), head)
                        .inner
                })
                .inner;
            theme::code_box(ui, id, text, theme::fit_width(width, ui.available_width()), rows, hint);
            r
        },
    )
    .inner
}

/// 结果卡片:透明底 + 一道描边(CPUI ui.table 的脸),高度随内容。与输入框的
/// surface 填充区分开——一眼看得出哪是输入、哪是结果(此前两者同一个脸)。
/// 不用 Frame 包:Frame::show 会吃满剩余高度(批次109 踩过)——底框先在
/// 背景层占位,内容画完再按实际矩形替换
fn tool_card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let p = theme::c();
    let avail = ui.available_rect_before_wrap();
    let bg = ui.painter().add(egui::Shape::Noop);
    let save = ui.spacing().item_spacing.y;
    let out = ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(
                avail.min + egui::vec2(14.0, 10.0),
                avail.max - egui::vec2(14.0, 10.0),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            add(ui)
        },
    );
    // 子区域只占到内容底:补回底部内边距(间距归零,不掺全局行距)
    ui.spacing_mut().item_spacing.y = 0.0;
    let _ = ui.allocate_exact_size(egui::vec2(0.0, 10.0), egui::Sense::hover());
    ui.spacing_mut().item_spacing.y = save;
    ui.painter().set(
        bg,
        egui::Shape::Rect(egui::epaint::RectShape::new(
            egui::Rect::from_min_max(avail.min, egui::pos2(avail.right(), out.response.rect.bottom() + 10.0)),
            egui::CornerRadius::same(theme::radius_card() as u8),
            Color32::TRANSPARENT,
            egui::Stroke::new(1.0, p.border),
            egui::StrokeKind::Inside,
        )),
    );
    out.inner
}

/// 空态卡:与有内容时同高的占位(虚线框 + 居中引导语),结果区没内容时用它,
/// 页面不会在"有结果/没结果"之间大幅跳动。`a11y` 给读屏/测试定位
fn tool_empty(ui: &mut egui::Ui, width: f32, height: f32, hint: &str) {
    let p = theme::c();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    ui.painter().rect_filled(rect, egui::CornerRadius::same(theme::radius_card() as u8), p.bg);
    theme::dashed_frame(ui.painter(), rect.shrink(0.5), p.border);
    let g = ui.painter().layout_no_wrap(hint.to_owned(), egui::FontId::proportional(theme::fs_px(12.5)), p.muted);
    ui.painter().galley(
        egui::pos2(rect.center().x - g.size().x / 2.0, rect.center().y - g.size().y / 2.0),
        g,
        p.muted,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, hint));
}

/// 卡片里的等高行列表(行间发丝线):触发时刻/摘要这类"每行一条结果"用它。
/// 行内是左到右、垂直居中的横排,列间距 12;`row` 拿到行下标,`ui.max_rect()`
/// 就是整行的矩形(要做整行点击/悬停垫底就从它出发)。行距归零,发丝线紧贴两行。
/// 行矩形先在父区显式分配:new_child 不推进父光标,而画出来的内容(文字/图标)
/// 不占位——`Ui::interact` 是 &self,撑不大子区的 min_rect,靠子区自己占位的话
/// 行高会塌成 0,四行叠在一起(只有把节点矩形打出来才看得见)
fn tool_rows<R>(
    ui: &mut egui::Ui,
    count: usize,
    row_h: f32,
    mut row: impl FnMut(usize, &mut egui::Ui) -> R,
) {
    let p = theme::c();
    let w = ui.available_width();
    let save = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 0.0;
    for i in 0..count {
        if i > 0 {
            let (r, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 0.0, p.row_line);
        }
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, row_h), egui::Sense::hover());
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        child.spacing_mut().item_spacing.x = 12.0;
        row(i, &mut child);
    }
    ui.spacing_mut().item_spacing.y = save;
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

/// 拖放区(文件摘要 / 图片转换共用):虚线框。`large` = 图标 + 引导语 + 按钮竖排
/// (还没有文件时);否则收成一条 = 引导语 + 次要按钮横排(已有文件,把结果提上来)。
/// `a11y` 是拖放区本身的无障碍名(读屏/测试靠它定位)。
/// 返回 (点了选择按钮, 指针落在本区时放下的第一个带路径的文件)
#[allow(clippy::too_many_arguments)]
fn drop_zone(
    ui: &mut egui::Ui,
    width: f32,
    large: bool,
    icon: &crate::icons::Icon,
    title: &str,
    a11y: &str,
    btn_label: &str,
    btn_kind: theme::BtnKind,
) -> (bool, Option<std::path::PathBuf>) {
    let p = theme::c();
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(width, if large { 108.0 } else { 48.0 }),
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
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, a11y));
    let mut pick = false;
    let layout = if large {
        egui::Layout::top_down(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center).with_main_align(egui::Align::Center)
    };
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(rect.shrink(10.0))
            .layout(layout),
        |ui| {
            if large {
                let (ir, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
                crate::icons::paint_icon(
                    ui.painter(),
                    icon,
                    ir.center(),
                    18.0,
                    if over { p.accent } else { p.muted },
                );
                ui.add_space(6.0);
                ui.label(RichText::new(title).size(theme::fs_px(12.5)).color(p.text2));
                ui.add_space(8.0);
                pick = theme::button(ui, btn_label, btn_kind).clicked();
            } else {
                ui.add_space(4.0);
                ui.label(RichText::new(title).size(theme::fs_px(12.5)).color(p.text2));
                pick = theme::button(ui, btn_label, btn_kind).clicked();
            }
        },
    );
    // 指针落在本区且有文件放下:第一个带路径的文件
    let dropped: Option<std::path::PathBuf> =
        ui.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
    (pick, dropped.filter(|_| pointer_in_zone))
}

/// 说明行(页脚备注/语法提示):12px muted,自动折行
fn tool_note(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text.to_owned())
            .size(theme::fs_px(12.0))
            .color(theme::c().muted),
    );
}

/// 错误行:图标 + 红字(不用 ● ✗ 字符:字体回退会撑乱行高,批次90 踩过)
fn tool_error(ui: &mut egui::Ui, text: &str) {
    status(ui, &crate::icons::CIRCLE_X, theme::c().red, text.to_owned());
}

/// 模式页签(工具页专用):分段控件(CPUI ui.tabs——muted 井 + 浮起的 surface 卡)。
/// 批次132 之前是下划线式,和应用标签条同一张脸,"文本摘要 / HMAC / 文件"
/// 看着像第二排标签。分段控件只在页内出现,层级一眼分明
fn tool_tabs(ui: &mut egui::Ui, tabs: &[&str], selected: &mut usize) -> usize {
    theme::form_tabs(ui, tabs, selected)
}

/// 工具标签页内容(批次131:导航迁去侧栏树,这里只画单个工具页——整页可滚,
/// 内容列限宽 960 并水平居中)。每个工具是独立 tab,状态共享在 ToolboxTab 的各子结构里
pub fn draw_tool_tab(ctx: &egui::Context, tab_id: &str, tb: &mut ToolboxTab) -> Vec<TabAction> {
    let mut actions = Vec::new();
    theme::console_body_panel(ctx, |ui| {
        // 工具页可能比窗口高(如 RSA 验签),整页要能滚——console_body_panel 只是
        // CentralPanel,本身不滚
        egui::ScrollArea::vertical()
            .id_salt(format!("toolbox-page-scroll-{tab_id}"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // 内容列限宽并水平居中:此前最宽 760、左贴死,1360 宽的窗口右半边全空,
                // 更宽的屏幕上像页面没做完。上下各留 20/24,页脚说明不贴状态栏
                let avail = ui.available_width();
                let wide = (avail - 32.0).clamp(420.0, 960.0);
                let x0 = ui.cursor().min.x + ((avail - wide) / 2.0).max(0.0);
                ui.add_space(20.0);
                // 页面内容整体限宽 wide:块/卡片/复合行与字段共用一个右缘。
                // 此前只有字段受限,全宽元素跟着窗口走——真机 1360 宽的窗口里
                // 同一页"明文"框 670、输出块 870,右缘对不齐(测试窗口 1280 下看不出来)
                // 只限宽不限高:高度沿用滚动区内容区的有限高度(视口高)。给无穷的话,
                // 页面里按"可用高度"分配的元素会分到无穷高,cursor 加上无穷后一路 NaN
                let page = ui.allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(egui::Rect::from_min_size(
                            egui::pos2(x0, ui.cursor().min.y),
                            egui::vec2(wide, ui.available_height()),
                        ))
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                    |ui| draw_tool_page(ui, tab_id, tb, wide, &mut actions),
                );
                // 横向溢出哨兵:页面里任何一行比 wide 宽,滚动区的内容就跟着变宽,下一帧起
                // 整页撑到窗口边(全宽元素全变宽)。像素上才看得出来,节点位置测不出——
                // 记下来给测试断言(批次129:WS 地址行按估算宽度算,溢出 10pt)
                note_overflow(tb.tool, page.response.rect.width() - wide);
                ui.add_space(24.0);
            });
    });
    actions
}

thread_local! {
    /// 横向溢出哨兵:(工具名, 溢出量 pt)。恒为空才是对的;测试 take_overflow 取走
    static OVERFLOW: std::cell::RefCell<Vec<(String, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn note_overflow(tool: Tool, over: f32) {
    if over > 0.5 {
        OVERFLOW.with(|o| o.borrow_mut().push((format!("{tool:?}"), over)));
    }
}

/// 取走并清空横向溢出记录(测试用)
#[cfg(test)]
pub(crate) fn take_overflow() -> Vec<(String, f32)> {
    OVERFLOW.with(|o| std::mem::take(&mut *o.borrow_mut()))
}

/// 当前工具页(在整页滚动区里画)
fn draw_tool_page(ui: &mut egui::Ui, tab_id: &str, tb: &mut ToolboxTab, wide: f32, actions: &mut Vec<TabAction>) {
    match tb.tool {
        Tool::Codec => draw_codec(ui, &mut tb.codec, wide),
        Tool::Timestamp => draw_timestamp(ui, &mut tb.ts, actions),
        Tool::Uuid => draw_uuid(ui, &mut tb.uuid, wide, actions),
        Tool::Faker => draw_faker(ui, &mut tb.faker, wide, actions),
        Tool::Json => draw_json(ui, &mut tb.json, wide, actions),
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
        &ui_kit::t!("Base64 / URL / Hex / Unicode, converts as you type", "Base64 / URL / Hex / Unicode,输入即输出").to_string(),
    );
    ui.add_space(20.0);
    tool_tabs(ui, &codec_modes(), &mut t.mode);
    ui.add_space(12.0);
    tool_field_ml(ui, &ui_kit::t!("Input", "输入").to_string(), "codec-input", &mut t.input, wide, 8, "");
    match codec_convert(t.mode, &t.input) {
        Ok(out) => {
            t.output = out;
            t.error = None;
        }
        Err(e) => t.error = Some(e),
    }
    let mut shown = t.output.clone();
    // 输出块:标题行右侧是复制/回填(幽灵按钮),不再是框下面一排灰块
    ui.add_space(6.0);
    tool_block(
        ui,
        &ui_kit::t!("Output", "输出").to_string(),
        &ui_kit::tf!("{} bytes", "{} 字节", t.output.len()),
        p.muted,
        "codec-output",
        &mut shown,
        wide,
        8,
        &ui_kit::t!("Converted output appears here in real time", "转换结果会在这里实时显示").to_string(),
        |ui| {
            if ghost_button(ui, &ui_kit::t!("Output → input", "输出变输入").to_string()) && !t.output.is_empty() {
                t.input = t.output.clone();
            }
            if ghost_button(ui, &ui_kit::t!("Copy output", "复制输出").to_string()) && !t.output.is_empty() {
                ui.ctx().copy_text(t.output.clone());
            }
        },
    );
    if let Some(e) = &t.error {
        ui.add_space(8.0);
        tool_error(ui, e);
    }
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
    /// 页签:0=单个转换 1=批量转换
    pub tab: usize,
    /// 当前时间戳条的单位:0=秒 1=毫秒
    pub now_unit: usize,
    /// 暂停后数字冻结在 `now_frozen`(毫秒);不暂停为 None
    pub now_paused: bool,
    pub now_frozen: Option<i64>,
    /// 时间戳转日期时间的输入;精度档 0=自动识别,其后见 ts_unit_labels
    pub stamp_in: String,
    pub stamp_unit: usize,
    /// 时区选择器的档位:0=本机,其余 = IANA 时区表下标 + 1(core `zone_pick`)
    pub stamp_zone: usize,
    /// 日期时间转时间戳的输入(无时区后缀的写法按所选时区解释)
    pub date_in: String,
    pub date_zone: usize,
    /// 批量:时间戳列表 / 日期时间列表,每行一个
    pub batch_in: String,
    pub batch_unit: usize,
    pub batch_zone: usize,
    pub batch_date_in: String,
    pub batch_date_zone: usize,
    /// 批量"日期时间转时间戳"的输出精度:见 ts_out_labels
    pub batch_out: usize,
    /// 时区互转:源时区档(zone_options 下标,0=本机)+ 墙上时间输入
    pub tz_zone: usize,
    pub tz_in: String,
    /// 时刻加减:基准 + 年/月/天/时/分/秒(可负)
    pub calc_base: String,
    pub calc_y: String,
    pub calc_mo: String,
    pub calc_d: String,
    pub calc_h: String,
    pub calc_mi: String,
    pub calc_s: String,
    /// 日期差:起 / 止
    pub diff_a: String,
    pub diff_b: String,
}

/// 键值行结果卡(名称 + mono 值 + 行尾复制图标):当前时间/换算结果/时区行/日期差
/// 共用。点整行或图标复制值(与摘要卡同一套交互,批次132 已验证)
fn kv_card(ui: &mut egui::Ui, id: &str, rows: &[(String, String)], actions: &mut Vec<TabAction>) {
    kv_card_w(ui, id, rows, 96.0, actions)
}

/// 名称列加宽的变体(常用时间戳的名称带日期,窄列会截成一串省略号)
fn kv_card_w(
    ui: &mut egui::Ui,
    id: &str,
    rows: &[(String, String)],
    name_w_req: f32,
    actions: &mut Vec<TabAction>,
) {
    let p = theme::c();
    let copy_tip = ui_kit::t!("Copy", "复制").to_string();
    tool_card(ui, |ui| {
        let name_w = name_w_req.min(ui.available_width() * 0.5);
        let mut clicked: Option<String> = None;
        tool_rows(ui, rows.len(), 30.0, |i, ui| {
            let (name, value) = &rows[i];
            let row = ui.max_rect();
            let resp = ui.interact(row, egui::Id::new((id, "row", i)), egui::Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(row, 4.0, p.row_hover);
            }
            // 文字直接画在行矩形上(整行一个点击目标和无障碍节点,节点标签带全文)
            let painter = ui.painter();
            let g = painter.layout_job(clip_job(name, name_w - 12.0, theme::mono(12.0)));
            painter.galley(
                egui::pos2(row.left() + 4.0, row.center().y - g.size().y / 2.0),
                g,
                p.text2,
            );
            let text_x = row.left() + 4.0 + name_w + 8.0;
            let avail = (row.right() - text_x - 30.0).max(40.0);
            let g = painter.layout_job(clip_job(value, avail, theme::mono(12.5)));
            painter.galley(
                egui::pos2(text_x, row.center().y - g.size().y / 2.0),
                g,
                p.text,
            );
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{name} {value}"))
            });
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(row.right() - 14.0, row.center().y),
                egui::vec2(28.0, 26.0),
            );
            let br = ui.interact(icon_rect, egui::Id::new((id, "copy", i)), egui::Sense::click());
            let hot = br.hovered() || resp.hovered();
            if br.hovered() {
                ui.painter().rect_filled(icon_rect, 4.0, p.hover);
            }
            crate::icons::paint_icon(
                ui.painter(),
                &crate::icons::COPY,
                icon_rect.center(),
                14.0,
                if hot { p.text } else { p.muted },
            );
            br.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, copy_tip.clone()));
            if br.clicked() || resp.clicked() {
                clicked = Some(value.clone());
            }
        });
        if let Some(text) = clicked {
            actions.push(TabAction::CopyToClipboard { text, toast: copied().into() });
        }
    });
}

/// 精度档下拉(时间戳转日期时间 / 批量时间戳):0=自动识别,其后与 core 的 Unit 一一对应
fn ts_unit_labels() -> [&'static str; 5] {
    [
        ui_kit::t!("Auto", "自动"),
        ui_kit::t!("Seconds", "秒"),
        ui_kit::t!("Milliseconds", "毫秒"),
        ui_kit::t!("Microseconds", "微秒"),
        ui_kit::t!("Nanoseconds", "纳秒"),
    ]
}

/// 输出精度下拉(日期时间转时间戳的批量版):秒 / 毫秒 / 微秒
fn ts_out_labels() -> [&'static str; 3] {
    [
        ui_kit::t!("Seconds", "秒"),
        ui_kit::t!("Milliseconds", "毫秒"),
        ui_kit::t!("Microseconds", "微秒"),
    ]
}

/// 精度档下拉的下标 → core 的 Unit;0(自动)→ None
fn ts_unit_of(idx: usize) -> Option<shujing_core::ts_tool::Unit> {
    use shujing_core::ts_tool::Unit;
    match idx {
        1 => Some(Unit::Secs),
        2 => Some(Unit::Millis),
        3 => Some(Unit::Micros),
        4 => Some(Unit::Nanos),
        _ => None,
    }
}

/// 毫秒时刻按输出精度档(ts_out_labels 的下标)折成整数
fn ts_out_value(ms: i64, idx: usize) -> i64 {
    match idx {
        1 => ms,
        2 => ms * 1000,
        _ => ms.div_euclid(1000),
    }
}

/// "填入当前"写进输入框的值:跟随精度档(自动 = 秒)。乘法走 i128:纳秒档
/// 在 2262 年后会超 i64,系统时钟被调到未来时不能静默回绕成负数
fn ts_now_in_unit(now_ms: i64, unit_idx: usize) -> String {
    let v = now_ms as i128;
    match unit_idx {
        2 => v.to_string(),
        3 => (v * 1_000).to_string(),
        4 => (v * 1_000_000).to_string(),
        _ => now_ms.div_euclid(1000).to_string(),
    }
}

/// 时区选择器某一档的显示名:0=本机,其余 = IANA 时区名
fn ts_zone_label(idx: usize) -> String {
    match shujing_core::ts_tool::zone_pick(idx) {
        None => ui_kit::t!("Local", "本地").to_string(),
        Some(tz) => shujing_core::ts_tool::zone_name(tz).to_string(),
    }
}

/// 时区选择器的候选,最多 TS_ZONE_LIMIT 条;第二个返回值 = 是否真有候选被截断
/// (恰好 80 个匹配时不该谎报"仅显示前 80 个")。搜索词为空:本机 + 常用时区置顶 +
/// 其余按字母序;有搜索词:按子串过滤、不分大小写。截断判定到就提前停,
/// 不再对每帧剩余的几百个时区白做小写化
pub(crate) fn ts_zone_candidates(filter: &str) -> (Vec<(usize, String)>, bool) {
    use shujing_core::ts_tool as ts;
    let needle = filter.trim().to_lowercase();
    let mut out: Vec<(usize, String)> = Vec::new();
    // 已收录的名字(常用置顶与全表可能重名):查重用
    let mut seen: Vec<&'static str> = Vec::new();
    let mut truncated = false;
    let local = ui_kit::t!("Local", "本地");
    push_zone_candidate(&mut out, &mut seen, &mut truncated, &needle, 0, local);
    if needle.is_empty() {
        for (_, _, tz) in ts::zones() {
            if let Some(i) = ts::all_zones().iter().position(|z| *z == tz) {
                push_zone_candidate(&mut out, &mut seen, &mut truncated, &needle, i + 1, ts::zone_name(tz));
            }
        }
    }
    for (i, tz) in ts::all_zones().iter().enumerate() {
        push_zone_candidate(&mut out, &mut seen, &mut truncated, &needle, i + 1, ts::zone_name(*tz));
        if truncated {
            break;
        }
    }
    (out, truncated)
}

/// 收一条候选:命中搜索词且没收录过才进列表;满了就置截断标志(调用方据此提前停,
/// 不再对每帧剩余的几百个时区白做小写化)
fn push_zone_candidate(
    out: &mut Vec<(usize, String)>,
    seen: &mut Vec<&'static str>,
    truncated: &mut bool,
    needle: &str,
    idx: usize,
    name: &'static str,
) {
    if !(needle.is_empty() || name.to_lowercase().contains(needle)) || seen.contains(&name) {
        return;
    }
    if out.len() < TS_ZONE_LIMIT {
        out.push((idx, name.to_string()));
        seen.push(name);
    } else {
        *truncated = true;
    }
}

/// 时区选择器弹层里最多列多少条(全表近 600 个,逐帧排版太多;搜索框负责缩小范围)
pub(crate) const TS_ZONE_LIMIT: usize = 80;

/// 可搜索的时区选择器:闭合时与普通下拉同一张脸(theme::select 的画法),弹层里
/// 先给搜索框,列表按子串过滤、不分大小写。档位:0=本机,其余见 ts_zone_candidates。
/// 搜索词存在 egui 临时状态里(每个选择器各存各的),重新打开时清空并把焦点交给搜索框
fn ts_zone_select(ui: &mut egui::Ui, id: &str, label: &str, selected: &mut usize, width: f32) {
    tool_col(ui, label, width, |ui| {
        let p = theme::c();
        let width = ui.available_width();
        let popup_id = egui::Id::new(id).with("popup");
        let opened = ui.memory(|m| m.is_popup_open(popup_id));
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, theme::field_h()), egui::Sense::click());
        let radius = egui::CornerRadius::same(theme::radius_ctrl() as u8);
        let painter = ui.painter();
        painter.rect_filled(rect, radius, p.input_bg);
        let edge = if opened {
            p.accent
        } else if resp.hovered() {
            theme::border_strong()
        } else {
            p.border
        };
        painter.rect_stroke(rect, radius, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
        let shown = ts_zone_label(*selected);
        let g = painter.layout_job(clip_job(&shown, width - 32.0, egui::FontId::proportional(theme::fs_px(13.0))));
        painter.galley(egui::pos2(rect.left() + 12.0, rect.center().y - g.size().y / 2.0), g, p.text);
        // 折线箭头(与 theme::select 同款)
        let (cx, cy) = (rect.right() - 14.0, rect.center().y);
        let dir = if opened { -1.0 } else { 1.0 };
        let chev = egui::Stroke::new(1.5, p.text2);
        painter.line_segment([egui::pos2(cx - 5.0, cy - dir * 3.0), egui::pos2(cx, cy + dir * 3.0)], chev);
        painter.line_segment([egui::pos2(cx, cy + dir * 3.0), egui::pos2(cx + 5.0, cy - dir * 3.0)], chev);
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, shown.clone()));

        let fresh_id = egui::Id::new(id).with("fresh");
        let filter_id = egui::Id::new(id).with("filter");
        let mut picked = None;
        if opened {
            // 这一帧刚打开:清掉上次的搜索词,焦点直接落在搜索框上(打开就能打字)
            let fresh = ui.data(|d| d.get_temp::<bool>(fresh_id)) != Some(true);
            ui.data_mut(|d| d.insert_temp(fresh_id, true));
            let mut filter: String = if fresh {
                String::new()
            } else {
                ui.data(|d| d.get_temp::<String>(filter_id)).unwrap_or_default()
            };
            let _ = egui::popup_below_widget(
                ui,
                popup_id,
                &resp,
                egui::PopupCloseBehavior::CloseOnClickOutside,
                |ui| {
                    ui.set_width(width.max(260.0));
                    let search = theme::search_box(
                        ui,
                        &format!("{id}-search"),
                        &mut filter,
                        ui_kit::t!("Search time zones", "搜索时区"),
                        ui.available_width(),
                    );
                    if fresh {
                        search.request_focus();
                    }
                    ui.add_space(4.0);
                    let (list, capped) = ts_zone_candidates(&filter);
                    let empty = list.is_empty();
                    egui::ScrollArea::vertical()
                        .id_salt(egui::Id::new(id).with("list"))
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for (idx, name) in &list {
                                if theme::menu_item_rich_ex(ui, RichText::new(name.clone()), *idx == *selected, true).clicked() {
                                    picked = Some(*idx);
                                    ui.memory_mut(|m| m.close_popup());
                                }
                            }
                        });
                    if empty {
                        tool_note(ui, ui_kit::t!("No matching time zone", "没有匹配的时区"));
                    } else if capped {
                        tool_note(ui, &ui_kit::tf!(
                            "Showing the first {} matches — type to narrow down",
                            "仅显示前 {} 个匹配,输入关键字缩小范围",
                            TS_ZONE_LIMIT
                        ));
                    }
                },
            );
            ui.data_mut(|d| d.insert_temp(filter_id, filter));
        } else {
            ui.data_mut(|d| d.insert_temp(fresh_id, false));
        }
        if let Some(i) = picked {
            *selected = i;
        }
    });
}

/// 走秒是否应冻结:窗口失焦/最小化时不排帧——每秒一次的 GPU 提交会把 Metal 驱动的
/// 图形私有池(~90MB,实测)钉在峰值不回收(驱动要空闲约 1s 才回收);
/// 回焦后下一帧追上当前时间。用 ViewportInfo 是因为 egui 0.31 不透传 macOS 遮挡态,
/// 失焦是最接近"用户看不到这个窗口"的信号
pub(crate) fn ts_tick_hidden(vp: &egui::ViewportInfo) -> bool {
    vp.minimized == Some(true) || vp.focused == Some(false)
}

/// 当前时间戳条(对照 tool.lu):大号等宽数字 + 单位徽标,右侧 切换单位 / 复制 / 暂停。
/// 点数字 = 把它填进"时间戳转日期时间"的输入框(并切回单个转换页签)。
/// 不暂停且窗口在前台时每秒请求一次重绘,数字跟着走(失焦/最小化冻结,见 ts_tick_hidden)
fn ts_now_bar(ui: &mut egui::Ui, t: &mut TsTool, now_ms: i64, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    let secs_mode = t.now_unit == 0;
    let shown_ms = if t.now_paused { t.now_frozen.unwrap_or(now_ms) } else { now_ms };
    let value = if secs_mode { shown_ms.div_euclid(1000).to_string() } else { shown_ms.to_string() };
    let unit_label = if secs_mode { ui_kit::t!("s", "秒") } else { ui_kit::t!("ms", "毫秒") };
    let switch_label = ui_kit::t!("Switch unit", "切换单位");
    let copy_label = ui_kit::t!("Copy", "复制");
    let pause_label = if t.now_paused { ui_kit::t!("Resume", "继续") } else { ui_kit::t!("Pause", "暂停") };

    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 76.0), egui::Sense::hover());
    let radius = egui::CornerRadius::same(theme::radius_ctrl() as u8);
    ui.painter().rect_filled(rect, radius, p.input_bg);
    let painter = ui.painter_at(rect);
    painter.text(
        egui::pos2(rect.left() + 14.0, rect.top() + 12.0),
        egui::Align2::LEFT_TOP,
        ui_kit::t!("Current timestamp", "当前时间戳"),
        egui::FontId::proportional(theme::fs_px(12.0)),
        p.muted,
    );
    // 大号数字:可点(填入转换输入)
    let g = painter.layout_no_wrap(value.clone(), theme::mono(24.0), p.text);
    let num_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 14.0, rect.top() + 32.0),
        g.size() + egui::vec2(4.0, 4.0),
    );
    let fill_tip = ui_kit::t!("Fill into the converter", "填入转换输入");
    let resp = ui.interact(num_rect, egui::Id::new("ts-now-stamp"), egui::Sense::click());
    let fill_clicked = resp.clicked();
    if resp.hovered() {
        ui.painter().rect_filled(num_rect, 4.0, p.hover);
    }
    painter.galley(num_rect.min + egui::vec2(2.0, 2.0), g, if resp.hovered() { p.accent } else { p.text });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .tip(fill_tip)
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, value.clone()));
    // 单位徽标
    let badge_font = egui::FontId::proportional(theme::fs_px(11.5));
    let bt = painter.layout_no_wrap(unit_label.to_string(), badge_font, p.accent);
    let badge = egui::Rect::from_min_size(
        egui::pos2(num_rect.right() + 8.0, num_rect.center().y - bt.size().y / 2.0 - 3.0),
        bt.size() + egui::vec2(12.0, 6.0),
    );
    painter.rect_filled(badge, badge.height() / 2.0, theme::tint(p.accent, 24));
    painter.galley(egui::pos2(badge.left() + 6.0, badge.top() + 3.0), bt, p.accent);

    // 右侧三个按钮(右到左依次排,贴右缘)。内容列最窄 392(420 钳制-卡内边距),
    // 英文三个按钮 ~243pt + 数字/徽标 ~250pt 会叠上,窄于 520 就挪到条下方一行
    let narrow = w < 520.0;
    if !narrow {
        let btn_rect = egui::Rect::from_min_max(
            egui::pos2(badge.right() + 16.0, rect.center().y - 14.0),
            egui::pos2(rect.right() - 12.0, rect.center().y + 14.0),
        );
        // new_child 不推进父光标:条的高度上面已经分配过了(用 allocate_new_ui 会把
        // 光标拉回按钮行底部,下面的页签条压进条里——截图才看得出)
        let mut bar = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(btn_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        ts_now_buttons(&mut bar, t, &value, now_ms, pause_label, copy_label, switch_label, actions);
    }
    if fill_clicked {
        t.stamp_in = value.clone();
        // 精度档拉回「自动」:填入值的单位跟着条上的当前档走,而结果区的下拉可能
        // 被用户停在别的档(毫秒值按「秒」算出公元 58890 年);自动识别两头都对
        t.stamp_unit = 0;
        t.tab = 0;
    }
    // 引用不能穿出 ui.input 闭包,布尔在闭包内算好
    let bg_hidden = ui.input(|i| ts_tick_hidden(i.viewport()));
    if !t.now_paused && !bg_hidden {
        // 对齐到下一秒边界(+2ms 余量),数字每秒跳一次
        let until_next = 1000 - now_ms.rem_euclid(1000) + 2;
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(until_next.max(1) as u64));
    }
    if narrow {
        // 按钮行:占位推进光标(new_child 本身不推),右到左贴右缘
        ui.add_space(4.0);
        let (row_rect, _) = ui.allocate_exact_size(egui::vec2(w, 28.0), egui::Sense::hover());
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(row_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        ts_now_buttons(&mut row, t, &value, now_ms, pause_label, copy_label, switch_label, actions);
    }
}

/// 实时条的三个动作按钮(暂停/复制/切换单位)。条内与窄条下的按钮行共用
fn ts_now_buttons(
    ui: &mut egui::Ui,
    t: &mut TsTool,
    value: &str,
    now_ms: i64,
    pause_label: &str,
    copy_label: &str,
    switch_label: &str,
    actions: &mut Vec<TabAction>,
) {
    ui.spacing_mut().item_spacing.x = 8.0;
    let kind = if t.now_paused { theme::BtnKind::Primary } else { theme::BtnKind::Secondary };
    if theme::button(ui, pause_label, kind).clicked() {
        t.now_paused = !t.now_paused;
        t.now_frozen = t.now_paused.then_some(now_ms);
    }
    if theme::button(ui, copy_label, theme::BtnKind::Outline).clicked() {
        actions.push(TabAction::CopyToClipboard { text: value.to_string(), toast: copied().into() });
    }
    if theme::button(ui, switch_label, theme::BtnKind::Outline).clicked() {
        t.now_unit = 1 - t.now_unit;
    }
}

/// 卡片内的小节标题(13 粗体主文字色)
fn ts_card_title(ui: &mut egui::Ui, title: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(title.to_owned()).size(theme::fs_px(13.0)).strong().color(theme::c().text));
    ui.add_space(4.0); // 标题与下面的字段标签拉开(tool_card 内 item_spacing 只有 4)
}

/// 卡片内两节之间的分隔线
fn ts_divider(ui: &mut egui::Ui) {
    let w = ui.available_width();
    ui.add_space(10.0);
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 1.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 0.0, theme::c().border);
    ui.add_space(10.0);
}

/// 单个转换(对照 tool.lu):时间戳转日期时间 / 日期时间转时间戳,各带单位与时区下拉。
/// 边输入边出结果(不做"转换"按钮——即时模式下按键反而多一步)
fn ts_single(ui: &mut egui::Ui, t: &mut TsTool, now_ms: i64, actions: &mut Vec<TabAction>) {
    use shujing_core::ts_tool as ts;
    let p = theme::c();

    // 时间戳 → 日期时间:精度可选(默认按数量级自动识别),结果按所选时区给出
    ts_card_title(ui, ui_kit::t!("Timestamp → Date & time", "时间戳转日期时间"));
    let unit_labels = ts_unit_labels();
    tool_row(ui, |ui| {
        let w = ui.available_width();
        let unit_w = 110.0_f32.min(w * 0.3);
        tool_field(
            ui,
            ui_kit::t!("Timestamp", "时间戳"),
            "ts-in",
            &mut t.stamp_in,
            w - unit_w - 12.0,
            ui_kit::t!("Unix timestamp", "输入时间戳"),
        );
        tool_select(ui, ui_kit::t!("Unit", "单位"), "ts-unit", &unit_labels, &mut t.stamp_unit, unit_w);
    });
    let mut fill_now = false;
    tool_row(ui, |ui| {
        let w = ui.available_width();
        ts_zone_select(ui, "ts-zone", ui_kit::t!("Time zone", "时区"), &mut t.stamp_zone, (w * 0.6).max(180.0));
        tool_ctl(ui, |ui| {
            if theme::button(ui, ui_kit::t!("Insert current", "填入当前"), theme::BtnKind::Outline).clicked() {
                fill_now = true;
            }
        });
    });
    if fill_now {
        t.stamp_in = ts_now_in_unit(now_ms, t.stamp_unit);
    }
    let input = t.stamp_in.trim().to_string();
    ui.add_space(8.0);
    if input.is_empty() {
        tool_note(ui, ui_kit::t!("Enter a timestamp — the result updates as you type", "输入时间戳,边输入边出结果"));
    } else {
        match ts::detect_in(&input, ts_unit_of(t.stamp_unit)) {
            Err(e) => tool_error(ui, &e),
            Ok(m) => {
                if t.stamp_unit == 0 {
                    let (zh, en) = m.unit.zh_en();
                    ui.label(
                        RichText::new(ui_kit::tf!("Detected: {}", "识别为:{}", ui_kit::t!(en, zh)))
                            .size(theme::fs_px(12.0))
                            .color(p.muted),
                    );
                    ui.add_space(4.0);
                }
                let rows = vec![
                    (ts_zone_label(t.stamp_zone), ts::zone_string_opt(m.ms, ts::zone_pick(t.stamp_zone))),
                    ("UTC".to_string(), ts::utc_string(m.ms)),
                    ("ISO 8601".to_string(), ts::iso_string(m.ms)),
                    (ui_kit::t!("Relative", "相对").to_string(), ts::relative(m.ms, now_ms)),
                ];
                kv_card(ui, "ts-out", &rows, actions);
            }
        }
    }

    ts_divider(ui);

    // 日期时间 → 时间戳:无时区后缀的写法按所选时区解释(夏令时规则由 chrono-tz 处理)
    ts_card_title(ui, ui_kit::t!("Date & time → Timestamp", "日期时间转时间戳"));
    tool_row(ui, |ui| {
        let w = ui.available_width();
        let zone_w = (w * 0.45).max(180.0);
        tool_field(
            ui,
            ui_kit::t!("Date & time", "日期时间"),
            "date-in",
            &mut t.date_in,
            w - zone_w - 12.0,
            "YYYY-MM-DD HH:mm:ss",
        );
        ts_zone_select(ui, "date-zone", ui_kit::t!("Time zone", "时区"), &mut t.date_zone, zone_w);
    });
    let input = t.date_in.trim().to_string();
    ui.add_space(8.0);
    if input.is_empty() {
        tool_note(ui, ui_kit::t!("Enter a date — the result updates as you type", "输入日期时间,边输入边出结果"));
    } else {
        match ts::parse_in_zone(&input, ts::zone_pick(t.date_zone)) {
            Err(e) => tool_error(ui, &e),
            Ok(m) => {
                let rows = vec![
                    (ui_kit::t!("Seconds", "秒").to_string(), m.ms.div_euclid(1000).to_string()),
                    (ui_kit::t!("Milliseconds", "毫秒").to_string(), m.ms.to_string()),
                    (ui_kit::t!("Microseconds", "微秒").to_string(), (m.ms * 1000).to_string()),
                    ("ISO 8601".to_string(), ts::iso_string(m.ms)),
                ];
                kv_card(ui, "date-out", &rows, actions);
            }
        }
    }
}

/// 批量转换最多处理的行数(再多就是贴错东西了,输入框自己也不会更长)
const TS_BATCH_LIMIT: usize = 200;

/// 批量输入 → 结果行:(输入, 输出, 是否出错)。空行跳过;超过 TS_BATCH_LIMIT 的部分
/// 不转换(返回 true 提示)
fn ts_batch_rows(input: &str, convert: impl Fn(&str) -> Result<String, String>) -> (Vec<(String, String, bool)>, bool) {
    let mut rows = Vec::new();
    let mut truncated = false;
    for line in input.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if rows.len() >= TS_BATCH_LIMIT {
            truncated = true;
            break;
        }
        rows.push(match convert(line) {
            Ok(out) => (line.to_string(), out, false),
            Err(e) => (line.to_string(), e, true),
        });
    }
    (rows, truncated)
}

/// 批量转换的结果表:标题条(转换结果 + 右侧「复制输出列」)+「输入 | 输出」两列,
/// 等宽字体;出错的行输出列画红字。点某一行复制该行的输出
fn ts_result_table(ui: &mut egui::Ui, id: &str, rows: &[(String, String, bool)], actions: &mut Vec<TabAction>) {
    let p = theme::c();
    let mut copied_text: Option<String> = None;
    tool_card(ui, |ui| {
        let w = ui.available_width();
        let in_w = (w * 0.4).max(160.0);
        // 标题条
        let (head, _) = ui.allocate_exact_size(egui::vec2(w, 30.0), egui::Sense::hover());
        let radius = egui::CornerRadius::same(theme::radius_ctrl() as u8);
        ui.painter().rect_filled(head, radius, p.hover);
        ui.painter().text(
            egui::pos2(head.left() + 10.0, head.center().y),
            egui::Align2::LEFT_CENTER,
            ui_kit::t!("Result", "转换结果"),
            egui::FontId::proportional(theme::fs_px(12.0)),
            p.text2,
        );
        let btn_rect = egui::Rect::from_min_max(
            egui::pos2(head.center().x, head.top()),
            egui::pos2(head.right() - 4.0, head.bottom()),
        );
        // new_child 不推进父光标(标题条的高度上面已经分配过了)
        {
            let mut head_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(btn_rect)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            head_ui.spacing_mut().item_spacing.x = 0.0;
            if ghost_button(&mut head_ui, ui_kit::t!("Copy outputs", "复制输出列")) {
                copied_text = Some(rows.iter().map(|(_, o, _)| o.clone()).collect::<Vec<_>>().join("\n"));
            }
        }
        // 列头(底部带一条发丝线,与数据行的行线同款)
        let (cols, _) = ui.allocate_exact_size(egui::vec2(w, 26.0), egui::Sense::hover());
        for (x, name) in [
            (cols.left() + 10.0, ui_kit::t!("Input", "输入")),
            (cols.left() + in_w + 10.0, ui_kit::t!("Output", "输出")),
        ] {
            ui.painter().text(
                egui::pos2(x, cols.center().y),
                egui::Align2::LEFT_CENTER,
                name,
                egui::FontId::proportional(theme::fs_px(12.0)),
                p.text2,
            );
        }
        ui.painter().line_segment(
            [egui::pos2(cols.left(), cols.bottom()), egui::pos2(cols.right(), cols.bottom())],
            egui::Stroke::new(1.0, p.row_line),
        );
        // 数据行
        tool_rows(ui, rows.len(), 30.0, |i, ui| {
            let (input, output, err) = &rows[i];
            let row = ui.max_rect();
            let resp = ui.interact(row, egui::Id::new((id, "row", i)), egui::Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(row, 4.0, p.row_hover);
            }
            let out_x = row.left() + in_w + 10.0;
            let paint = |ui: &egui::Ui, text: &str, x: f32, max_w: f32, color| {
                let g = ui.painter().layout_job(clip_job(text, max_w, theme::mono(12.5)));
                ui.painter().galley(egui::pos2(x, row.center().y - g.size().y / 2.0), g, color);
            };
            paint(ui, input, row.left() + 10.0, in_w - 20.0, p.text2);
            paint(
                ui,
                output,
                out_x,
                row.right() - out_x - 10.0,
                if *err { p.red } else { p.text },
            );
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{input} {output}")));
            if resp.clicked() {
                copied_text = Some(output.clone());
            }
        });
    });
    if let Some(text) = copied_text {
        actions.push(TabAction::CopyToClipboard { text, toast: copied().into() });
    }
}

/// 批量转换(对照 tool.lu):两个方向各一个多行输入(每行一个),结果是"输入 | 输出"
/// 两列表,坏行原样保留并在输出列标错
fn ts_batch(ui: &mut egui::Ui, t: &mut TsTool, actions: &mut Vec<TabAction>) {
    use shujing_core::ts_tool as ts;
    let w = ui.available_width();

    ts_card_title(ui, ui_kit::t!("Batch: timestamp → date & time", "批量时间戳转日期时间"));
    tool_field_ml(
        ui,
        ui_kit::t!("Timestamps (one per line)", "时间戳列表(每行一个)"),
        "ts-batch",
        &mut t.batch_in,
        w,
        4,
        ui_kit::t!("One timestamp per line", "每行一个时间戳"),
    );
    let unit_labels = ts_unit_labels();
    tool_row(ui, |ui| {
        let w = ui.available_width();
        let unit_w = 110.0_f32.min(w * 0.3);
        ts_zone_select(ui, "batch-zone", ui_kit::t!("Time zone", "时区"), &mut t.batch_zone, w - unit_w - 12.0);
        tool_select(ui, ui_kit::t!("Unit", "单位"), "batch-unit", &unit_labels, &mut t.batch_unit, unit_w);
    });
    let (rows, truncated) = ts_batch_rows(&t.batch_in, |line| {
        ts::detect_in(line, ts_unit_of(t.batch_unit))
            .map(|m| ts::zone_string_opt(m.ms, ts::zone_pick(t.batch_zone)))
    });
    ts_batch_out(ui, "ts-batch-out", &rows, truncated, actions);

    ts_divider(ui);

    ts_card_title(ui, ui_kit::t!("Batch: date & time → timestamp", "批量日期时间转时间戳"));
    tool_field_ml(
        ui,
        ui_kit::t!("Dates & times (one per line)", "日期时间列表(每行一个)"),
        "ts-batch-date",
        &mut t.batch_date_in,
        w,
        4,
        "2024-01-01 12:00:00",
    );
    let out_labels = ts_out_labels();
    tool_row(ui, |ui| {
        let w = ui.available_width();
        let unit_w = 110.0_f32.min(w * 0.3);
        ts_zone_select(ui, "batch-date-zone", ui_kit::t!("Time zone", "时区"), &mut t.batch_date_zone, w - unit_w - 12.0);
        tool_select(ui, ui_kit::t!("Unit", "单位"), "batch-out", &out_labels, &mut t.batch_out, unit_w);
    });
    let (rows, truncated) = ts_batch_rows(&t.batch_date_in, |line| {
        ts::parse_in_zone(line, ts::zone_pick(t.batch_date_zone)).map(|m| ts_out_value(m.ms, t.batch_out).to_string())
    });
    ts_batch_out(ui, "ts-batch-date-out", &rows, truncated, actions);
}

/// 批量结果:有行才出表(空输入不留空表);超出上限给提示
fn ts_batch_out(ui: &mut egui::Ui, id: &str, rows: &[(String, String, bool)], truncated: bool, actions: &mut Vec<TabAction>) {
    if rows.is_empty() {
        return;
    }
    ui.add_space(8.0);
    ts_result_table(ui, id, rows, actions);
    if truncated {
        tool_note(ui, &ui_kit::tf!(
            "Only the first {} lines are converted",
            "只转换前 {} 行",
            TS_BATCH_LIMIT
        ));
    }
}

/// 各语言取当前时间戳的写法(对照 tool.lu;单位秒)。点行即复制
fn ts_snippets() -> Vec<(String, String)> {
    [
        ("Swift", "NSDate().timeIntervalSince1970"),
        ("Go", "time.Now().Unix()"),
        ("Java", "System.currentTimeMillis() / 1000"),
        ("Java 8+", "Instant.now().getEpochSecond()"),
        ("C", "gettimeofday(&tv, NULL); tv.tv_sec"),
        ("JavaScript", "Math.round(new Date() / 1000)"),
        ("Objective-C", "[[NSDate date] timeIntervalSince1970]"),
        ("MySQL", "SELECT unix_timestamp(now())"),
        ("SQLite", "SELECT strftime('%s', 'now')"),
        ("Erlang", "os:system_time(second)"),
        ("PHP", "time()"),
        ("Python", "int(time.time())"),
        ("Ruby", "Time.now().to_i"),
        ("Rust", "SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs()"),
        ("Shell", "date +%s"),
        ("Groovy", "(new Date().time / 1000).longValue()"),
        ("Lua", "os.time()"),
        (".NET / C#", "DateTimeOffset.UtcNow.ToUnixTimeSeconds()"),
        ("Dart", "(DateTime.now().millisecondsSinceEpoch / 1000).truncate()"),
    ]
    .iter()
    .map(|(lang, code)| (lang.to_string(), code.to_string()))
    .collect()
}

fn draw_timestamp(ui: &mut egui::Ui, t: &mut TsTool, actions: &mut Vec<TabAction>) {
    use shujing_core::ts_tool as ts;
    tool_header(
        ui,
        &ui_kit::t!(
            "Multi-precision Unix timestamps, time zones and date math",
            "多精度 Unix 时间戳、多时区换算与日期计算"
        )
        .to_string(),
    );
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    // 主卡片(对照 tool.lu 的结构):当前时间戳条 → 单个/批量页签 → 对应内容
    ui.add_space(16.0);
    tool_card(ui, |ui| {
        ts_now_bar(ui, t, now_ms, actions);
        ui.add_space(12.0);
        let tabs = [ui_kit::t!("Single", "单个转换"), ui_kit::t!("Batch", "批量转换")];
        tool_tabs(ui, &tabs, &mut t.tab);
        ui.add_space(12.0);
        if t.tab == 0 {
            ts_single(ui, t, now_ms, actions);
        } else {
            ts_batch(ui, t, actions);
        }
    });

    // 各语言取当前时间戳(对照 tool.lu 的码表)
    tool_section(ui, ui_kit::t!("Get the current timestamp", "获取当前时间戳"), |ui| {
        kv_card_w(ui, "ts-snippets", &ts_snippets(), 110.0, actions);
    });

    // 时区互转(批次137):某时区的墙上时间 → 全时区对照。输入带 Z/±偏移的
    // 优先按其自身;朴素写法按源时区解释(夏令时规则由 chrono-tz 处理)
    tool_section(ui, &ui_kit::t!("Zone ↔ Zone", "时区互转"), |ui| {
        let zone_labels: Vec<&'static str> = ts::zone_options()
            .iter()
            .map(|(zh, en, _)| ui_kit::t!(en, zh))
            .collect();
        let source = ts::zone_options()[t.tz_zone.min(6)].2;
        tool_row(ui, |ui| {
            tool_select(ui, &ui_kit::t!("Source zone", "源时区"), "ts-tz-zone", &zone_labels, &mut t.tz_zone, 130.0);
            let fw = ui.available_width();
            theme::field_hint(ui, "ts-tz-in", &mut t.tz_in, fw, false, "2026-03-10 09:00");
        });
        let input = t.tz_in.trim().to_string();
        if input.is_empty() {
            return;
        }
        match ts::parse_in_zone(&input, source) {
            Err(e) => {
                ui.add_space(8.0);
                tool_error(ui, &e);
            }
            Ok(m) => {
                ui.add_space(8.0);
                let mut rows: Vec<(String, String)> = vec![(
                    ui_kit::t!("Local", "本地").to_string(),
                    ts::local_string(m.ms),
                )];
                for (zh, en, tz) in ts::zones() {
                    rows.push((ui_kit::t!(en, zh).to_string(), ts::zone_string(m.ms, tz)));
                }
                kv_card(ui, "ts-tz-out", &rows, actions);
            }
        }
    });

    // 时刻加减:基准 ± 年/月/天/时/分/秒;月按日历加(1 月 31 日 +1 个月 → 2 月 28 日)
    // 头部闭包只置旗标,返回后再写 calc_base(两个闭包不能同时可变借 t)
    let mut base_now = false;
    tool_section_head(ui, &ui_kit::t!("Add / Subtract", "时刻加减"), |ui| {
        if ghost_button(ui, &ui_kit::t!("Base = now", "基准=现在").to_string()) {
            base_now = true;
        }
    }, |ui| {
        let w = ui.available_width();
        tool_field(
            ui,
            &ui_kit::t!("Base date", "基准"),
            "ts-calc-base",
            &mut t.calc_base,
            w,
            "2026-11-28 10:30:00",
        );
        ui.add_space(8.0);
        tool_row(ui, |ui| {
            let fw = (ui.available_width() - 5.0 * 12.0) / 6.0;
            for (hint, field) in [
                (ui_kit::t!("years", "年"), &mut t.calc_y),
                (ui_kit::t!("months", "月"), &mut t.calc_mo),
                (ui_kit::t!("days", "天"), &mut t.calc_d),
                (ui_kit::t!("hours", "时"), &mut t.calc_h),
                (ui_kit::t!("minutes", "分"), &mut t.calc_mi),
                (ui_kit::t!("seconds", "秒"), &mut t.calc_s),
            ] {
                theme::field_hint(ui, &format!("ts-calc-{hint}"), field, fw, false, &hint.to_string());
            }
        });
        ui.add_space(6.0);
        tool_note(
            ui,
            &ui_kit::t!(
                "Months follow the calendar (Jan 31 + 1 month = Feb 28); negative values subtract",
                "月按日历加(1 月 31 日 +1 个月 = 2 月 28 日);各框可填负数"
            ),
        );
        let base = t.calc_base.trim().to_string();
        if base.is_empty() {
            return;
        }
        match ts::parse_input(&base) {
            Err(e) => {
                ui.add_space(8.0);
                tool_error(ui, &e);
            }
            Ok(bms) => {
                let f = |s: &str| -> i64 { s.trim().parse::<i64>().unwrap_or(0) };
                match ts::add(bms, f(&t.calc_y), f(&t.calc_mo), f(&t.calc_d), f(&t.calc_h), f(&t.calc_mi), f(&t.calc_s)) {
                    Err(e) => {
                        ui.add_space(8.0);
                        tool_error(ui, &e);
                    }
                    Ok(rms) => {
                        ui.add_space(6.0);
                        let rows = vec![
                            (ui_kit::t!("Result", "结果").to_string(), ts::local_string(rms)),
                            (ui_kit::t!("Seconds", "秒").to_string(), rms.div_euclid(1000).to_string()),
                            (ui_kit::t!("Milliseconds", "毫秒").to_string(), rms.to_string()),
                        ];
                        kv_card(ui, "ts-calc-out", &rows, actions);
                    }
                }
            }
        }
    });
    if base_now {
        t.calc_base = ts::local_string(now_ms);
    }

    // 日期差:止 - 起,可负;人类可读拆解 + 总量
    tool_section(ui, &ui_kit::t!("Date Difference", "日期差"), |ui| {
        tool_row(ui, |ui| {
            let cw = (ui.available_width() - 12.0) / 2.0;
            theme::field_hint(ui, "diff-a", &mut t.diff_a, cw, false, ui_kit::t!("From", "起"));
            theme::field_hint(ui, "diff-b", &mut t.diff_b, cw, false, ui_kit::t!("To", "止"));
        });
        let (a, b) = (t.diff_a.trim().to_string(), t.diff_b.trim().to_string());
        if a.is_empty() || b.is_empty() {
            return;
        }
        match (ts::parse_input(&a), ts::parse_input(&b)) {
            (Err(e), _) | (_, Err(e)) => {
                ui.add_space(8.0);
                tool_error(ui, &e);
            }
            (Ok(ams), Ok(bms)) => {
                ui.add_space(6.0);
                let dms = bms - ams;
                let span = ts::human_span(dms.abs());
                let human = if dms < 0 {
                    ui_kit::tf!("-{}", "-{}", span)
                } else {
                    span
                };
                let rows = vec![
                    (ui_kit::t!("Interval", "间隔").to_string(), human),
                    (ui_kit::t!("Total seconds", "总秒").to_string(), dms.div_euclid(1000).to_string()),
                    (ui_kit::t!("Total milliseconds", "总毫秒").to_string(), dms.to_string()),
                ];
                kv_card(ui, "ts-diff", &rows, actions);
            }
        }
    });

    // 常用时间戳:里程碑参考,点行复制秒值
    tool_section(ui, &ui_kit::t!("Common Epochs", "常用时间戳"), |ui| {
        let rows: Vec<(String, String)> = ts::milestones()
            .iter()
            .map(|(zh, en, secs)| {
                // local_string 收毫秒:里程碑表给的是秒,×1000(此前直接传秒,
                // 页面上 2038 的里程碑显示成 1970 年——单位换算错)
                let date = ts::local_string(*secs * 1000);
                let date = date.get(..10).unwrap_or(&date).to_string();
                (format!("{} · {}", ui_kit::t!(en, zh), date), secs.to_string())
            })
            .collect();
        kv_card_w(ui, "ts-milestones", &rows, 240.0, actions);
    });
}

// ---------------------------------------------------------------- UUID

#[derive(Default, Clone)]
pub struct UuidTool {
    pub count: String,
    pub output: String,
    /// 版本档:0=v4 随机,1=v7 时间有序(批次134)
    pub ver: usize,
    /// 显示格式:0=小写,1=大写,2=无连字符(批次134)
    pub fmt: usize,
    /// 解析(批次134):输入 UUID → 版本/变体/内嵌时间
    pub parse_in: String,
}

fn draw_uuid(ui: &mut egui::Ui, t: &mut UuidTool, wide: f32, actions: &mut Vec<TabAction>) {
    use shujing_core::uuid_tool as ut;
    tool_header(
        ui,
        &ui_kit::t!(
            "Batch-generate v4 / v7 (1-500), formats and parsing",
            "批量生成 v4 / v7(1-500 个),格式与解析"
        )
        .to_string(),
    );
    // 生成:v4 / v7 分档,结果显示格式可选
    tool_section(ui, &ui_kit::t!("Generate", "生成"), |ui| {
        tool_row(ui, |ui| {
            tool_select(ui, &ui_kit::t!("Version", "版本"), "uuid-ver", &["v4", "v7"], &mut t.ver, 100.0);
            tool_field(ui, &ui_kit::t!("Count", "数量"), "uuid-count", &mut t.count, 110.0, "1-500");
            let fmt_labels = [
                ui_kit::t!("lowercase", "小写"),
                ui_kit::t!("uppercase", "大写"),
                ui_kit::t!("no hyphens", "无连字符"),
            ];
            tool_select(ui, &ui_kit::t!("Format", "格式"), "uuid-fmt", &fmt_labels, &mut t.fmt, 130.0);
            tool_ctl(ui, |ui| {
                let label = if t.ver == 1 { "Generate v7" } else { "Generate v4" };
                let label = ui_kit::t!(label, if t.ver == 1 { "生成 v7" } else { "生成 v4" });
                if theme::button(ui, label, theme::BtnKind::Primary).clicked() {
                    let n = t.count.trim().parse::<usize>().unwrap_or(1).clamp(1, 500);
                    let fmt = [
                        ut::Format::Lower,
                        ut::Format::Upper,
                        ut::Format::Compact,
                    ][t.fmt.min(2)];
                    let list = if t.ver == 1 {
                        ut::generate_v7(n)
                    } else {
                        ut::generate_v4(n)
                    };
                    t.output = list.iter().map(|u| fmt.render(u)).collect::<Vec<_>>().join("\n");
                }
            });
        });
    });
    // 结果段:有结果才出现;行数随结果走(2~14 行)不空撑
    if !t.output.is_empty() {
        let mut shown = t.output.clone();
        let n = t.output.lines().count();
        let rows = n.clamp(2, 14);
        let text = t.output.clone();
        tool_block(
            ui,
            &ui_kit::t!("Result", "结果").to_string(),
            &ui_kit::tf!("{} items", "{} 个", n),
            theme::c().muted,
            "uuid-out",
            &mut shown,
            wide.min(ui.available_width()),
            rows,
            "",
            |ui| {
                if ghost_button(ui, &ui_kit::t!("Copy all", "复制全部").to_string()) {
                    ui.ctx().copy_text(text);
                }
            },
        );
    }

    // 解析(批次134):版本 / 变体 / v1、v7 内嵌时间(本地时区)
    tool_section(ui, &ui_kit::t!("Parse", "解析"), |ui| {
        let w = ui.available_width();
        theme::field_hint(ui, "uuid-parse", &mut t.parse_in, w, false, "67e55044-10b1-426f-9247-bb680e5fe0c8");
        let input = t.parse_in.trim().to_string();
        if input.is_empty() {
            return;
        }
        match ut::parse(&input) {
            Err(e) => {
                ui.add_space(8.0);
                tool_error(ui, &e);
            }
            Ok(info) => {
                ui.add_space(6.0);
                let mut rows: Vec<(String, String)> = vec![
                    (
                        ui_kit::t!("Version", "版本").to_string(),
                        info.version.map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
                    ),
                    (ui_kit::t!("Variant", "变体").to_string(), info.variant.to_string()),
                ];
                if let Some(ms) = info.embedded_ms_utc {
                    rows.push((
                        ui_kit::t!("Embedded time (local)", "内嵌时间(本地)").to_string(),
                        ut::embedded_time_string(ms),
                    ));
                }
                kv_card(ui, "uuid-parse", &rows, actions);
            }
        }
    });
}

// ---------------------------------------------------------------- JSON

#[derive(Default, Clone)]
pub struct JsonTool {
    pub input: String,
    pub output: String,
    pub error: Option<String>,
    /// JSONPath 查询(批次134 子集语法:$.a.b[0] $..key [*] [0,1])
    pub path_in: String,
    /// JSONPath 结果缓存:(输入+路径哈希, 命中文本列表或错误)。
    /// 此前只要 path/input 非空就每帧全量 parse + 查询 + 序列化(1MB JSON
    /// 在输入框打字期间每帧解析一次);缓存存命中原文,显示标签每帧现拼(语言可切)
    path_cache: Option<(u64, Result<Vec<String>, String>)>,
}

fn draw_json(ui: &mut egui::Ui, t: &mut JsonTool, wide: f32, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("Format / minify / validate, pretty-print with one click", "格式化 / 压缩 / 校验,一键美化").to_string(),
    );
    tool_section(ui, &ui_kit::t!("Input", "输入"), |ui| {
        theme::multiline_box_hinted(ui, "json-in", &mut t.input, wide.min(ui.available_width()), 7, r#"{"name": "数镜"}"#);
        // 动作行贴着输入框下面:格式化是主操作,压缩/校验是轮廓按钮
        ui.add_space(8.0);
        button_row(ui, |ui| {
            if theme::button(ui, ui_kit::t!("Format", "格式化"), theme::BtnKind::Primary).clicked() {
                match shujing_core::json_tool::validate(&t.input) {
                    Ok(v) => {
                        t.output = serde_json::to_string_pretty(&v).unwrap_or_default();
                        t.error = None;
                    }
                    Err(e) => t.error = Some(e.display()),
                }
            }
            if theme::button(ui, ui_kit::t!("Minify", "压缩"), theme::BtnKind::Outline).clicked() {
                match shujing_core::json_tool::validate(&t.input) {
                    Ok(v) => {
                        t.output = serde_json::to_string(&v).unwrap_or_default();
                        t.error = None;
                    }
                    Err(e) => t.error = Some(e.display()),
                }
            }
            if theme::button(ui, ui_kit::t!("Validate", "校验"), theme::BtnKind::Outline).clicked() {
                t.error = Some(match shujing_core::json_tool::validate(&t.input) {
                    Ok(_) => ui_kit::t!("Valid JSON ✓", "JSON 有效 ✓").to_string(),
                    Err(e) => e.display(),
                });
            }
            // 转义/去转义(批次134):输入 ↔ JSON 字符串字面量
            if theme::button(ui, ui_kit::t!("Escape", "转义"), theme::BtnKind::Outline).clicked() {
                t.output = shujing_core::json_tool::escape(&t.input);
                t.error = None;
            }
            if theme::button(ui, ui_kit::t!("Unescape", "去转义"), theme::BtnKind::Outline).clicked() {
                match shujing_core::json_tool::unescape(&t.input) {
                    Ok(raw) => {
                        t.output = raw;
                        t.error = None;
                    }
                    Err(e) => t.error = Some(e),
                }
            }
            // JSON↔YAML(批次136):转 YAML 把输入当 JSON;转 JSON 把输入当 YAML
            if theme::button(ui, ui_kit::t!("To YAML", "转 YAML"), theme::BtnKind::Outline).clicked() {
                match shujing_core::json_tool::json_to_yaml(&t.input) {
                    Ok(y) => {
                        t.output = y;
                        t.error = None;
                    }
                    Err(e) => t.error = Some(e),
                }
            }
            if theme::button(ui, ui_kit::t!("From YAML", "YAML 转 JSON"), theme::BtnKind::Outline).clicked() {
                match shujing_core::json_tool::yaml_to_json(&t.input) {
                    Ok(j) => {
                        t.output = j;
                        t.error = None;
                    }
                    Err(e) => t.error = Some(e),
                }
            }
            if let Some(e) = &t.error {
                // 校验成功时 t.error 里放的是"JSON 有效 ✓"(成功不是错,不用红字)
                let ok = e.ends_with('✓');
                ui.label(
                    RichText::new(crate::icons::clip(e, 90))
                        .size(theme::fs_px(12.0))
                        .color(if ok { p.green } else { p.red }),
                );
            }
        });
    });
    let mut shown = t.output.clone();
    let out = t.output.clone();
    tool_block(
        ui,
        &ui_kit::t!("Output", "输出").to_string(),
        "",
        p.muted,
        "json-out",
        &mut shown,
        wide.min(ui.available_width()),
        9,
        &ui_kit::t!("Formatted JSON appears here", "格式化结果会显示在这里").to_string(),
        |ui| {
            if ghost_button(ui, &ui_kit::t!("Copy output", "复制输出").to_string()) && !out.is_empty() {
                ui.ctx().copy_text(out);
            }
        },
    );
    // JSONPath 查询(批次135 子集):$.a.b[0] $..key [*] [0,1];每行一个命中
    ui.add_space(20.0);
    tool_section(ui, &ui_kit::t!("JSONPath", "JSONPath"), |ui| {
        let w = ui.available_width();
        theme::field_hint(
            ui,
            "json-path",
            &mut t.path_in,
            w,
            false,
            &ui_kit::t!("$.store.book[*].author  $..price", "$.store.book[*].author  $..price").to_string(),
        );
        let path = t.path_in.trim().to_string();
        if path.is_empty() || t.input.trim().is_empty() {
            t.path_cache = None;
            return;
        }
        // 输入+路径哈希做缓存键:命中即不再每帧 parse/查询/序列化
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        t.input.hash(&mut h);
        path.hash(&mut h);
        let key = h.finish();
        let stale = t
            .path_cache
            .as_ref()
            .map(|(k, _)| *k != key)
            .unwrap_or(true);
        if stale {
            let val = match serde_json::from_str::<serde_json::Value>(&t.input) {
                Err(e) => Err(e.to_string()),
                Ok(v) => match shujing_core::json_tool::jsonpath(&v, &path) {
                    Err(e) => Err(e),
                    // 缓存命中文本原文(语言无关);「命中 N」标签每帧现拼
                    Ok(hits) => Ok(hits
                        .iter()
                        .map(|hit| serde_json::to_string(hit).unwrap_or_default())
                        .collect()),
                },
            };
            t.path_cache = Some((key, val));
        }
        if let Some((_, val)) = t.path_cache.as_ref() {
            match val {
                Err(e) => tool_error(ui, e),
                Ok(hits) => {
                    if hits.is_empty() {
                        ui.add_space(6.0);
                        tool_note(ui, &ui_kit::t!("No match in this JSON", "这份 JSON 里没有命中").to_string());
                    } else {
                        ui.add_space(6.0);
                        let rows: Vec<(String, String)> = hits
                            .iter()
                            .enumerate()
                            .map(|(i, text)| {
                                (
                                    format!("{}{}",
                                        ui_kit::t!("Hit", "命中"),
                                        i + 1),
                                    text.clone(),
                                )
                            })
                            .collect();
                        kv_card(ui, "json-path-out", &rows, actions);
                    }
                }
            }
        }
    });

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
    /// CRC32(IEEE)十六进制;非密码学,文件校验场景用
    pub crc32: String,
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
    /// 摘要以 Base64 显示(默认 hex;CRC32 行恒为 hex)
    pub b64: bool,
    /// 文本摘要与 HMAC 共用
    pub input: String,
    pub text_out: shujing_core::hashing::Digests,
    last_input: String,
    /// CRC32 随 last_input 一起缓存(此前每帧无条件全量重算,
    /// 粘贴 10MB 文本后任何重绘都全量 CRC 一遍)
    crc_out: String,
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
            b64: false,
            input: String::new(),
            text_out: Default::default(),
            last_input: String::new(),
            crc_out: String::new(),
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
            crc32: String::new(),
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
        &ui_kit::t!("MD5 / SHA-1 / SHA-256 / SHA-512 computed as you type; files supported", "MD5 / SHA-1 / SHA-256 / SHA-512,输入即算,支持文件").to_string(),
    );
    ui.add_space(16.0);
    let mode = tool_tabs(ui, &hash_modes(), &mut t.mode);
    ui.add_space(12.0);
    match mode {
        1 => draw_hash_hmac(ui, t, wide, actions),
        2 => draw_hash_file(ui, tab_id, t, wide, actions),
        _ => draw_hash_text(ui, t, wide, actions),
    }
}

/// "复制全部"给出的纯文本:每行"算法  摘要",不折行
fn digest_plain(digests: &shujing_core::hashing::Digests, upper: bool) -> String {
    Algo::ALL
        .iter()
        .zip(digests)
        .map(|(a, d)| format!("{}  {}", a.name(), cased(d, upper)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 摘要列表卡:每个算法一行——算法名(muted mono 定宽列)+ 摘要(mono)+ 行尾复制图标。
/// 点整行即复制该摘要。SHA-512(128 字符)一行放不下时中间省略(首尾各留一半),
/// 悬停看全文,复制拿到的仍是完整值。标题行右侧是"大写"开关与"复制全部"。
#[allow(clippy::too_many_arguments)]
fn digest_card(
    ui: &mut egui::Ui,
    id: &str,
    digests: &shujing_core::hashing::Digests,
    crc32: Option<&str>,
    b64: &mut bool,
    upper: &mut bool,
    actions: &mut Vec<TabAction>,
) {
    let p = theme::c();
    let mut copy_all = false;
    // 标题行闭包(复选框)要独占 upper,与内容闭包同时存活——行里用切换前的快照。
    // 勾"大写"晚一帧生效,肉眼看不出来;复制全部在两个闭包都跑完后按最新值拼
    let up = *upper;
    let use_b64 = *b64;
    tool_section_head(ui, &ui_kit::t!("Digest", "摘要").to_string(), |ui| {
        if ghost_button(ui, &ui_kit::t!("Copy all", "复制全部").to_string()) {
            copy_all = true;
        }
        theme::checkbox(ui, upper, ui_kit::t!("Uppercase", "大写"));
        theme::checkbox(ui, b64, ui_kit::t!("Base64", "Base64"));
    }, |ui| {
        let name_w = 76.0;
        let btn_w = 28.0;
        tool_card(ui, |ui| {
            let inner_w = ui.available_width();
            let copy_tip = ui_kit::t!("Copy", "复制").to_string();
            let mut clicked: Option<String> = None;
            let row_count = Algo::ALL.len() + usize::from(crc32.is_some());
            tool_rows(ui, row_count, 34.0, |i, ui| {
                // 第 5 行(可选)= CRC32:恒 hex,不受大写/Base64 影响
                if let Some(crc) = crc32 {
                    if i == Algo::ALL.len() {
                        let row = ui.max_rect();
                        let resp = ui.interact(row, egui::Id::new((id, "row", "crc")), egui::Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(row, 4.0, p.row_hover);
                        }
                        let painter = ui.painter();
                        let g = painter.layout_no_wrap("CRC32".to_owned(), theme::mono(12.0), p.text2);
                        painter.galley(
                            egui::pos2(row.left() + 4.0, row.center().y - g.size().y / 2.0),
                            g,
                            p.text2,
                        );
                        let text_x = row.left() + 4.0 + name_w + 12.0;
                        let g = painter.layout_no_wrap(crc.to_owned(), theme::mono(12.5), p.text);
                        painter.galley(
                            egui::pos2(text_x, row.center().y - g.size().y / 2.0),
                            g,
                            p.text,
                        );
                        resp.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                true,
                                format!("CRC32 {crc}"),
                            )
                        });
                        if resp.clicked() {
                            clicked = Some(crc.to_owned());
                        }
                        return;
                    }
                }
                let algo = Algo::ALL[i];
                let full = if use_b64 {
                    shujing_core::hashing::hex_digest_to_base64(&digests[i])
                } else {
                    cased(&digests[i], up)
                };
                let row = ui.max_rect();
                let resp = ui.interact(row, egui::Id::new((id, "row", i)), egui::Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(row, 4.0, p.row_hover);
                }
                // 文字直接画在行矩形上:整行是同一个点击目标和无障碍节点
                // (节点标签带完整摘要),位置按行矩形算,不依赖行内布局
                let painter = ui.painter();
                let text_x = row.left() + 4.0 + name_w + 12.0;
                let name_g = painter.layout_no_wrap(algo.name().to_owned(), theme::mono(12.0), p.text2);
                painter.galley(
                    egui::pos2(row.left() + 4.0, row.center().y - name_g.size().y / 2.0),
                    name_g,
                    p.text2,
                );
                // 放得下就整段展示;放不下首尾各留 (容量-1)/2 个字符,中间用 … 接
                let text_w_avail = inner_w - 4.0 - name_w - btn_w - 8.0;
                let char_w = text_w(ui, "0", theme::mono(12.5));
                let cap = (text_w_avail / char_w).floor() as usize;
                let truncated = full.len() > cap;
                let shown = if truncated {
                    let keep = cap.saturating_sub(1) / 2;
                    format!("{}…{}", &full[..keep], &full[full.len() - keep..])
                } else {
                    full.clone()
                };
                let g = painter.layout_no_wrap(shown, theme::mono(12.5), p.text);
                painter.galley(egui::pos2(text_x, row.center().y - g.size().y / 2.0), g, p.text);
                if truncated {
                    // 只在被省略时给全文气泡:整行放得下还弹气泡是噪音
                    resp.clone().tip(full.clone());
                }
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{} {full}", algo.name()))
                });
                if resp.clicked() {
                    clicked = Some(full.clone());
                }
                // 行尾复制图标(与整行点击同一个动作)
                let icon_rect = egui::Rect::from_center_size(
                    egui::pos2(row.right() - btn_w / 2.0, row.center().y),
                    egui::vec2(btn_w, 28.0),
                );
                let br = ui.interact(icon_rect, egui::Id::new((id, "copy", i)), egui::Sense::click());
                let hot = br.hovered() || resp.hovered();
                if br.hovered() {
                    ui.painter().rect_filled(icon_rect, 4.0, p.hover);
                }
                crate::icons::paint_icon(
                    ui.painter(),
                    &crate::icons::COPY,
                    icon_rect.center(),
                    14.0,
                    if hot { p.text } else { p.muted },
                );
                br.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, copy_tip.clone()));
                if br.clicked() {
                    clicked = Some(full);
                }
            });
            if let Some(text) = clicked {
                actions.push(TabAction::CopyToClipboard { text, toast: copied().into() });
            }
        });
    });
    if copy_all {
        let mut text = digest_plain(digests, *upper);
        if let Some(crc) = crc32 {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&format!("CRC32 {crc}"));
        }
        actions.push(TabAction::CopyToClipboard { text, toast: copied().into() });
    }
}

/// 文本摘要:输入即算。输入变了才重算(大文本哈希有成本,不逐帧算)
fn draw_hash_text(ui: &mut egui::Ui, t: &mut HashTool, wide: f32, actions: &mut Vec<TabAction>) {
    tool_field_ml(ui, &ui_kit::t!("Input", "输入").to_string(), "hash-in", &mut t.input, wide, 6,
        &ui_kit::t!("Digests are computed in real time as you type", "输入内容,摘要实时计算").to_string());
    if t.last_input != t.input {
        t.text_out = shujing_core::hashing::digest_bytes(t.input.as_bytes());
        t.crc_out = shujing_core::hashing::crc32_hex(t.input.as_bytes());
        t.last_input = t.input.clone();
    }
    // 空态:同高的占位卡,不出一排没有值的算法名,也不出复制按钮
    if t.input.is_empty() {
        ui.add_space(6.0);
        tool_empty(
            ui,
            wide.min(ui.available_width()),
            5.0 * 34.0 + 4.0 + 20.0,
            &ui_kit::t!("Digests appear here as you type", "输入内容后,四种摘要会显示在这里"),
        );
        return;
    }
    let crc = t.crc_out.clone();
    digest_card(ui, "hash-out", &t.text_out, Some(&crc), &mut t.b64, &mut t.upper, actions);
}

fn cased(s: &str, upper: bool) -> String {
    if upper {
        s.to_uppercase()
    } else {
        s.to_string()
    }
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

/// HMAC:算法 / 输出格式 / 密钥 / 输入,四者任一变化才重算
fn draw_hash_hmac(ui: &mut egui::Ui, t: &mut HashTool, wide: f32, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    let algos: Vec<(String, String)> = HMAC_ALGOS.iter().map(|n| (n.to_string(), n.to_string())).collect();
    let fmts: Vec<(String, String)> = hmac_fmts()
        .iter()
        .map(|(v, d)| (v.to_string(), d.to_string()))
        .collect();
    tool_row(ui, |ui| {
        let sel = HMAC_ALGOS[t.hmac_algo.min(3)].to_string();
        if let Some(v) = tool_select_val(ui, &ui_kit::t!("Algorithm", "算法"), "hash-hmac-algo", &sel, &algos, 170.0) {
            if let Some(i) = HMAC_ALGOS.iter().position(|n| *n == v) {
                t.hmac_algo = i;
            }
        }
        let sel_f = hmac_fmts()[t.hmac_fmt.min(2)].0.to_string();
        if let Some(v) = tool_select_val(ui, &ui_kit::t!("Output", "输出"), "hash-hmac-fmt", &sel_f, &fmts, 150.0) {
            if let Some(i) = hmac_fmts().iter().position(|(val, _)| *val == v) {
                t.hmac_fmt = i;
            }
        }
    });
    ui.add_space(8.0);
    tool_field(
        ui,
        &ui_kit::t!("Key", "密钥"),
        "hash-hmac-key",
        &mut t.hmac_key,
        320.0_f32.min(ui.available_width()),
        &ui_kit::t!("Any length", "任意长度"),
    );
    tool_field_ml(
        ui,
        &ui_kit::t!("Input", "输入"),
        "hash-hmac-in",
        &mut t.input,
        wide,
        6,
        &ui_kit::t!("Message to sign; the HMAC is computed as you type", "要签名的消息,输入即算").to_string(),
    );
    let key = (t.hmac_algo, t.hmac_key.clone(), t.input.clone(), t.hmac_fmt);
    if key != t.last_hmac {
        t.hmac_out = hmac_out(t.hmac_algo, &t.hmac_key, &t.input, t.hmac_fmt);
        t.last_hmac = key;
    }
    // 结果块:标题行右侧是复制(不再是挂在左标签下面的孤零零一个按钮);
    // 密钥与消息都为空时只给占位——空消息的 HMAC 没有意义,摆出来像 bug
    let empty = t.hmac_key.is_empty() && t.input.is_empty();
    let mut shown = if empty { String::new() } else { t.hmac_out.clone() };
    let hint = if empty {
        ui_kit::t!("The HMAC appears here once you enter a key and a message", "填写密钥与消息后,结果会显示在这里").to_string()
    } else {
        String::new()
    };
    tool_block(ui, &ui_kit::t!("Digest", "摘要"), "", p.muted, "hash-hmac-out", &mut shown, wide.min(ui.available_width()), 3, &hint, |ui| {
        if ghost_button(ui, &ui_kit::t!("Copy digest", "复制摘要").to_string()) {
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
    let tab_id = tab_id.to_string();

    // 拖放区:还没有文件或在算时是大块;已有结果就收成一条细带,把结果提上来
    let compact = t
        .file
        .as_ref()
        .is_some_and(|f| f.running.is_none());
    let (pick, dropped) = drop_zone(
        ui,
        wide,
        !compact,
        &crate::icons::UPLOAD,
        &if compact {
            ui_kit::t!("Drop another file here, or", "把其他文件拖到这里,或").to_string()
        } else {
            ui_kit::t!("Drop a file here to hash", "把文件拖到这里计算摘要").to_string()
        },
        &ui_kit::t!("Drop a file here to hash", "把文件拖到这里计算摘要").to_string(),
        &ui_kit::t!("Choose file", "选择文件").to_string(),
        if compact { theme::BtnKind::Outline } else { theme::BtnKind::Primary },
    );
    if let Some(path) = dropped {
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
    let (cancel, redo, clear) = draw_file_state(ui, f, &mut t.upper, &mut t.b64, wide, actions);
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
    b64: &mut bool,
    _wide: f32,
    actions: &mut Vec<TabAction>,
) -> (bool, bool, bool) {
    let p = theme::c();
    let running = f.running.is_some();
    let mut clicked = [false; 3];
    // 段标题行:文件名在左(粗体),操作在右(计算中=取消;其余=重新计算 + 清除)。
    // 标题闭包只借 clicked,内容闭包借 f / upper / actions,互不重叠
    let head = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if running {
            clicked[0] = theme::button(ui, ui_kit::t!("Cancel", "取消"), theme::BtnKind::Outline).clicked();
        } else {
            clicked[2] = theme::button(ui, ui_kit::t!("Clear", "清除"), theme::BtnKind::Outline).clicked();
            clicked[1] = theme::button(ui, ui_kit::t!("Recompute", "重新计算"), theme::BtnKind::Outline).clicked();
        }
    };
    let name = f.name.clone();
    let line = format!(
        "{}  ·  {}",
        f.path,
        crate::app::fmt_bytes(f.total.max(f.done))
    );
    tool_section_head(ui, &name, head, |ui| {
        ui.label(RichText::new(line).font(theme::mono(11.5)).color(p.muted));
        if running {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                theme::progress_bar(ui, f.done, f.total, 260.0);
                ui.label(RichText::new(progress_text(f.done, f.total)).size(theme::fs_px(12.0)).color(p.muted));
            });
        } else if let Some(e) = &f.error {
            tool_error(ui, &ui_kit::tf!("Read failed: {e}", "读取失败:{e}"));
        } else if f.cancelled {
            ui.label(RichText::new(ui_kit::t!("Cancelled", "已取消")).size(theme::fs_px(12.5)).color(p.muted));
        } else {
            digest_card(ui, "hash-file-out", &f.digests, Some(&f.crc32), b64, upper, actions);
        }
    });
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
    /// 重签发(批次134):payload 编辑副本 / 开关 / HS 算法档 / 结果
    pub payload_edit: String,
    pub payload_editing: bool,
    pub resign_alg: usize,
    pub resigned: Option<Result<String, String>>,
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

/// JWT 的一段内容(header / payload / 签名):内容块,标题行右侧是「复制」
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
    let snapshot = text.clone();
    tool_block(ui, title, note, p.muted, id, text, width, rows, "", |ui| {
        if ghost_button(ui, ui_kit::t!("Copy", "复制")) {
            actions.push(TabAction::CopyToClipboard {
                text: snapshot.clone(),
                toast: copied().into(),
            });
        }
    });
}

/// payload 里的时间声明:header 下面的小卡片,一声明一行(本地时间;悬停看原始秒数)
fn jwt_time_claims(ui: &mut egui::Ui, claims: &[shujing_core::jwt::TimeClaim]) {
    let p = theme::c();
    if claims.is_empty() {
        return;
    }
    ui.add_space(10.0);
    tool_label(ui, &ui_kit::t!("Time claims", "时间声明").to_string());
    tool_card(ui, |ui| {
        tool_rows(ui, claims.len(), 26.0, |i, ui| {
            let c = &claims[i];
            ui.add_space(4.0);
            ui.label(RichText::new(c.name).font(theme::mono(12.0)).color(p.text2));
            ui.add(
                egui::Label::new(RichText::new(&c.local).font(theme::mono(12.0)).color(p.text))
                    .sense(egui::Sense::hover()),
            )
            .tip(ui_kit::tf!("{} (s)", "{} (秒)", c.ts));
        });
    });
}

/// JWT 解码与验签。解码 ≠ 可信:没验签时状态行明说"内容可被伪造"
fn draw_jwt(ui: &mut egui::Ui, t: &mut JwtTool, wide: f32, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("Decode header/payload, verify signature (HS/RS/PS/ES/EdDSA)", "解码 header / payload,验签(HS / RS / PS / ES / EdDSA)").to_string(),
    );
    ui.add_space(16.0);
    tool_field_ml(
        ui,
        &ui_kit::t!("Token", "令牌"),
        "jwt-token",
        &mut t.token,
        wide,
        3,
        &ui_kit::t!(
            "Paste a JWT (three dot-separated parts starting with eyJ) to split header, payload and signature",
            "粘贴 JWT(eyJ 开头的三段式)后自动拆开 header、payload 与签名",
        ),
    );
    t.refresh();

    // 解不开:只有真输错了才报错;空态的引导就是框里的占位提示
    let Some(jwt) = &t.decoded else {
        if let Some(e) = &t.decode_error {
            ui.add_space(8.0);
            tool_error(ui, e);
        }
        return;
    };

    // 摘要行:算法 + 验签状态 + 有效期
    let unsigned = jwt.alg == "none";
    let now_ms = chrono::Local::now().timestamp_millis();
    ui.add_space(10.0);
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
            tool_label_inline(ui, &ui_kit::t!("Signature", "签名").to_string());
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

    // 验签:填了密钥/公钥即自动验(填法写在框的占位提示里)
    tool_section(ui, &ui_kit::t!("Verify", "验签"), |ui| {
        tool_field_ml(
            ui,
            &ui_kit::t!("Key / public key", "密钥 / 公钥"),
            "jwt-key",
            &mut t.key,
            wide,
            3,
            &ui_kit::t!(
                "HS: shared secret; RS / PS / ES / EdDSA: PEM public key. Signature is verified as you type",
                "HS 系列填共享密钥;RS / PS / ES / EdDSA 填 PEM 公钥。填入即自动验签",
            ),
        );
    });

    // 重签发(批次134):编辑 payload → 选 HS 算法 → 用验签密钥重签出新令牌。
    // RS/PS/ES/EdDSA 的私钥签名暂不支持,只开放 HS 系
    {
        let mut toggle_edit = false;
        let mut do_resign = false;
        tool_section_head(ui, &ui_kit::t!("Resign (HS)", "重签发(HS)"), |ui| {
            if ghost_button(ui, &ui_kit::t!("Edit payload", "编辑 payload").to_string()) {
                toggle_edit = true;
            }
        }, |ui| {
            if !t.payload_editing {
                tool_note(
                    ui,
                    &ui_kit::t!(
                        "Edit the payload, then re-sign with the key above (HS only). The new token is signed with bytes we produce — key order may differ from the original",
                        "点「编辑 payload」改内容,再用上面的密钥重签(仅 HS 系)。新令牌按我们产出的字节签名,键序可能与原令牌不同"
                    ),
                );
                return;
            }
            let w = ui.available_width();
            theme::code_box(ui, "jwt-payload-edit", &mut t.payload_edit, w, 6, "");
            ui.add_space(8.0);
            tool_row(ui, |ui| {
                tool_select(ui, &ui_kit::t!("Algorithm", "算法"), "jwt-resign-alg", &["HS256", "HS384", "HS512"], &mut t.resign_alg, 150.0);
                if theme::button(ui, ui_kit::t!("Resign", "重签发"), theme::BtnKind::Primary).clicked() {
                    do_resign = true;
                }
                ui.label(
                    RichText::new(ui_kit::t!("Signed with the key above", "使用上面验签区的密钥"))
                        .size(theme::fs_px(11.5))
                        .color(p.muted),
                );
            });
        });
        if toggle_edit {
            t.payload_editing = !t.payload_editing;
            if t.payload_editing && t.payload_edit.is_empty() {
                t.payload_edit = if jwt.payload_is_json {
                    serde_json::to_string_pretty(&jwt.payload).unwrap_or_default()
                } else {
                    jwt.payload.as_str().unwrap_or_default().to_string()
                };
            }
            t.resigned = None;
        }
        if do_resign {
            let alg = ["HS256", "HS384", "HS512"][t.resign_alg.min(2)];
            let payload_val: Result<serde_json::Value, String> = if jwt.payload_is_json {
                serde_json::from_str(&t.payload_edit).map_err(|e| {
                    ui_kit::tf!("Payload is not valid JSON: {e}", "payload 不是合法 JSON:{e}")
                })
            } else {
                Err(ui_kit::t!(
                    "The original payload is not JSON; resigning applies to JSON payloads",
                    "原 payload 不是 JSON,重签发只支持 JSON payload"
                ).to_string())
            };
            t.resigned = Some(match payload_val {
                Err(e) => Err(e),
                Ok(pv) => shujing_core::jwt::resign_hs(alg, t.key.trim(), &jwt.header, &pv),
            });
        }
        if let Some(Err(e)) = &t.resigned {
            ui.add_space(8.0);
            tool_error(ui, e);
        }
        if let Some(Ok(new_token)) = &t.resigned {
            ui.add_space(8.0);
            let rows = (new_token.len() / 64).clamp(3, 8);
            let mut shown = new_token.clone();
            tool_block(
                ui,
                &ui_kit::t!("New token", "新令牌"),
                &ui_kit::t!("Verify it with the same key", "可用同一密钥在上面验签"),
                p.muted,
                "jwt-resigned",
                &mut shown,
                wide.min(ui.available_width()),
                rows,
                "",
                |ui| {
                    if ghost_button(ui, &ui_kit::t!("Copy token", "复制令牌").to_string()) {
                        actions.push(TabAction::CopyToClipboard {
                            text: new_token.clone(),
                            toast: copied().into(),
                        });
                    }
                },
            );
        }
    }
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
        &ui_kit::t!("5-field and Quartz 6/7-field, next triggers previewed", "5 段与 Quartz 6/7 段,触发时刻预演").to_string(),
    );
    ui.add_space(16.0);
    // 表达式 + 常用表达式(动作选择器:始终显示"常用表达式",选中即填入——
    // 不再回显输入框里的内容,那是第二个只读的表达式框)
    let preset_w = 150.0;
    tool_row(ui, |ui| {
        let expr_w = (ui.available_width() - preset_w - 12.0).max(200.0);
        tool_field(
            ui,
            &ui_kit::t!("Expression", "表达式"),
            "cron-expr",
            &mut t.expr,
            expr_w,
            &ui_kit::t!(
                "min hour dom month dow (5) or sec min hour dom month dow [year] (Quartz)",
                "5 段(分 时 日 月 周)或 Quartz 6/7 段(秒 分 时 日 月 周 [年])",
            ),
        );
        let opts: Vec<(String, String)> = CRON_PRESETS
            .iter()
            .map(|e| (e.to_string(), e.to_string()))
            .chain(std::iter::once(("__none".into(), ui_kit::t!("Common expressions", "常用表达式").into())))
            .collect();
        tool_ctl(ui, |ui| {
            if let Some(v) = theme::select(ui, "cron-preset", "__none", &opts, preset_w) {
                if v != "__none" {
                    t.expr = v;
                }
            }
        });
    });
    // 语法说明跟着输入框走(边输入边看),不是沉在页脚的备注
    ui.add_space(8.0);
    tool_note(
        ui,
        &ui_kit::t!(
            "5-field crontab (@macros) and 6/7-field Quartz (sec min hour dom month dow [year]; ? = no constraint; dow 1=SUN..7=SAT; L/W/# supported). Previewed in the local timezone",
            "5 段 crontab(@宏)与 6/7 段 Quartz(秒 分 时 日 月 周 [年];? 表示不约束;周 1=周日..7=周六;支持 L/W/#)。按本机时区预演",
        ),
    );
    t.refresh();

    match &t.parsed {
        None => {}
        Some(Err(e)) => {
            ui.add_space(8.0);
            tool_error(ui, e);
        }
        Some(Ok(c)) => {
            // 人话描述:卡片里的结论行,复制在右
            let d = c.describe();
            let mut copy = false;
            tool_card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(d.clone()).size(theme::fs_px(13.5)).strong().color(p.text));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        copy = ghost_button(ui, ui_kit::t!("Copy description", "复制描述"));
                    });
                });
            });
            if copy {
                actions.push(TabAction::CopyToClipboard { text: d, toast: copied().into() });
            }
            // 接下来几次触发(每次渲染按当前时刻现算):等高行列表,行间发丝线
            tool_section(ui, &ui_kit::t!("Next 6 fires", "接下来 6 次触发"), |ui| {
                let now = chrono::Local::now().naive_local();
                let now_ms = now.and_utc().timestamp_millis();
                let fires: Vec<(chrono::NaiveDateTime, i64)> =
                    c.next_n(now, 6).into_iter().map(|f| (f, f.and_utc().timestamp_millis())).collect();
                tool_card(ui, |ui| {
                    tool_rows(ui, fires.len(), 32.0, |i, ui| {
                        let (fire, fire_ms) = fires[i];
                        let wd = [
                            ui_kit::t!("Sun", "周日"),
                            ui_kit::t!("Mon", "周一"),
                            ui_kit::t!("Tue", "周二"),
                            ui_kit::t!("Wed", "周三"),
                            ui_kit::t!("Thu", "周四"),
                            ui_kit::t!("Fri", "周五"),
                            ui_kit::t!("Sat", "周六"),
                        ][fire.weekday().num_days_from_sunday() as usize];
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(fire.format("%Y-%m-%d %H:%M").to_string())
                                .font(theme::mono(12.5))
                                .color(p.text),
                        );
                        ui.label(RichText::new(wd).size(theme::fs_px(12.5)).color(p.text2));
                        ui.label(
                            RichText::new(ui_kit::tf!("in {}", "{}后", human_duration_ms(fire_ms - now_ms)))
                                .size(theme::fs_px(12.0))
                                .color(p.muted),
                        );
                    });
                });
            });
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
    last: (String, bool, bool, bool, String, String),
    result: Option<Result<shujing_core::regex_tool::RegexResult, String>>,
}

impl RegexTool {
    /// 任一输入变了才重跑(含替换串:此前缓存键漏了 replacement,
    /// 只改「替换为」时替换预览永远停在旧值)
    fn refresh(&mut self) {
        let key = (
            self.pattern.clone(),
            self.flag_i,
            self.flag_m,
            self.flag_s,
            self.text.clone(),
            self.replacement.clone(),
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
/// 正则原文高亮(regex101 的核心体验):把匹配段画上强调色底,
/// 其余照常。文本过长只预览前段,避免每帧排版大文本
fn regex_highlight(ui: &mut egui::Ui, text: &str, matches: &[shujing_core::regex_tool::RegexMatch]) {
    let p = theme::c();
    const PREVIEW_CAP: usize = 4000; // 字符
    let text: &str = {
        let mut end = text.len();
        let mut count = 0;
        for (bi, _) in text.char_indices() {
            if count == PREVIEW_CAP {
                end = bi;
                break;
            }
            count += 1;
        }
        &text[..end]
    };
    // 匹配区间是字符偏移,换算成字节偏移;越界/交叉的按界内裁剪合并
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let char_to_byte = |ci: usize| -> usize {
        text.char_indices().nth(ci).map(|(b, _)| b).unwrap_or(text.len())
    };
    for m in matches {
        let s = char_to_byte(m.start.min(PREVIEW_CAP));
        let e = char_to_byte(m.end.min(PREVIEW_CAP));
        if e > s {
            if let Some(last) = ranges.last_mut() {
                if s <= last.1 {
                    last.1 = last.1.max(e);
                    continue;
                }
            }
            ranges.push((s, e));
        }
    }
    if ranges.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    let font = theme::mono(theme::fs_px(12.5));
    let bg = crate::theme::mix(p.input_bg, p.accent, 0.28);
    let mut pos = 0usize;
    for (s, e) in ranges {
        if s > pos {
            job.append(
                &text[pos..s],
                0.0,
                egui::text::TextFormat::simple(font.clone(), p.text),
            );
        }
        job.append(
            &text[s..e],
            0.0,
            egui::text::TextFormat {
                background: bg,
                ..egui::text::TextFormat::simple(font.clone(), p.text)
            },
        );
        pos = e;
    }
    if pos < text.len() {
        job.append(
            &text[pos..],
            0.0,
            egui::text::TextFormat::simple(font, p.text),
        );
    }
    let galley = ui.fonts(|f| f.layout_job(job));
    let size = galley.size();
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().galley(rect.min, galley, p.text);
    if text.len() < matches.iter().map(|m| m.end).max().unwrap_or(0) {
        // 不会到这里:区间裁剪在 PREVIEW_CAP 之内
    }
}

fn draw_regex(
    ui: &mut egui::Ui,
    t: &mut RegexTool,
    wide: f32,
    actions: &mut Vec<TabAction>,
) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("Match list and replacement preview, flags i/m/s", "匹配列表与替换预览,支持 i/m/s 标志").to_string(),
    );
    ui.add_space(16.0);
    // 表达式 + 常用正则(动作选择器:始终显示"常用正则",选中即填入)
    let preset_w = 190.0;
    tool_row(ui, |ui| {
        let pat_w = (ui.available_width() - preset_w - 12.0).max(200.0);
        tool_field(
            ui,
            &ui_kit::t!("Pattern", "表达式"),
            "regex-pat",
            &mut t.pattern,
            pat_w,
            r"\d{4}-\d{2}",
        );
        let opts: Vec<(String, String)> = regex_presets()
            .iter()
            .map(|(n, e)| (e.to_string(), format!("{n}  {e}")))
            .chain(std::iter::once((
                "__none".into(),
                ui_kit::t!("Common patterns", "常用正则").into(),
            )))
            .collect();
        tool_ctl(ui, |ui| {
            if let Some(v) = theme::select(ui, "regex-preset", "__none", &opts, preset_w) {
                if v != "__none" {
                    if let Some((_, e)) = regex_presets().iter().find(|(_, e)| *e == v) {
                        t.pattern = e.to_string();
                    }
                }
            }
        });
    });
    // 标志:紧贴表达式下面一行
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        theme::checkbox(ui, &mut t.flag_i, ui_kit::t!("Ignore case", "忽略大小写"));
        theme::checkbox(ui, &mut t.flag_m, ui_kit::t!("^ $ match line boundaries", "^ $ 匹配每行"));
        theme::checkbox(ui, &mut t.flag_s, ui_kit::t!(". matches newline", ". 匹配换行"));
    });
    ui.add_space(8.0);
    tool_field_ml(
        ui,
        &ui_kit::t!("Test text", "测试文本").to_string(),
        "regex-text",
        &mut t.text,
        wide,
        4,
        &ui_kit::t!("Matches are listed as you type", "输入文本后,匹配会逐条列在这里").to_string(),
    );
    t.refresh();

    match &t.result {
        None => {}
        Some(Err(e)) => {
            ui.add_space(8.0);
            tool_error(ui, e);
        }
        Some(Ok(r)) => {
            // 高亮预览(regex101 核心体验):原文上把匹配段涂底,只读不可编辑
            if !r.matches.is_empty() {
                tool_section(ui, &ui_kit::t!("Highlight", "高亮"), |ui| {
                    regex_highlight(ui, &t.text, &r.matches);
                });
            }
            // 匹配列表:位置用字符偏移,与编辑器/向量口径一致;段标题带计数
            tool_section(
                ui,
                &ui_kit::tf!("{} matches", "{} 处匹配", r.matches.len()),
                |ui| {
                    if r.matches.is_empty() {
                        tool_note(ui, &ui_kit::t!("No match in the test text", "测试文本里没有匹配").to_string());
                        return;
                    }
                    tool_card(ui, |ui| {
                        for (i, m) in r.matches.iter().take(50).enumerate() {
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
                    });
                    if r.matches.len() > 50 {
                        ui.add_space(6.0);
                        tool_note(
                            ui,
                            &ui_kit::tf!(
                                "… {} more not shown",
                                "…其余 {} 处未列出",
                                r.matches.len() - 50
                            ),
                        );
                    }
                },
            );
            // 替换预览
            tool_section(ui, &ui_kit::t!("Replace", "替换"), |ui| {
                tool_field(
                    ui,
                    &ui_kit::t!("Replace with", "替换为"),
                    "regex-repl",
                    &mut t.replacement,
                    320.0_f32.min(ui.available_width()),
                    &ui_kit::t!("$1 or ${name}", "$1 或 ${name}"),
                );
                if !t.replacement.is_empty() {
                    ui.add_space(8.0);
                    let mut shown = r.replaced.clone();
                    let w = ui.available_width();
                    tool_block(ui, &ui_kit::t!("Result", "结果"), "", p.muted, "regex-replaced", &mut shown, w, 4, "", |ui| {
                        if ghost_button(ui, ui_kit::t!("Copy result", "复制结果")) {
                            actions.push(TabAction::CopyToClipboard {
                                text: r.replaced.clone(),
                                toast: copied().into(),
                            });
                        }
                    });
                }
            });
            ui.add_space(8.0);
            tool_note(
                ui,
                &ui_kit::t!(
                    r"$0 whole match, $1..$9 groups, ${name} named group; lookaround/backrefs \1 unsupported",
                    r"替换引用:$0 全匹配、$1..$9 分组、${name} 命名组;环视/回引 \1 不受支持",
                ),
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

/// 下拉框(值是下标的十进制字符串;宽度 110 的常用款)。返回是否选中了新值
fn fmt_select(ui: &mut egui::Ui, id: &str, names: &[&str], selected: &mut usize) -> bool {
    fmt_select_w(ui, id, names, selected, 110.0)
}

/// fmt_select 的指定宽度版
fn fmt_select_w(ui: &mut egui::Ui, id: &str, names: &[&str], selected: &mut usize, width: f32) -> bool {
    let opts: Vec<(String, String)> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (i.to_string(), n.to_string()))
        .collect();
    let picked = theme::select(ui, id, &selected.to_string(), &opts, width);
    if let Some(v) = picked {
        if let Ok(i) = v.parse::<usize>() {
            if i < names.len() {
                *selected = i;
                return true;
            }
        }
    }
    false
}

/// 国密 SM4 加解密:ECB/CBC(PKCS#7)与 CTR;输入即输出
fn draw_sm4(ui: &mut egui::Ui, t: &mut Sm4Tool, wide: f32, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("ECB/CBC + PKCS7 padding, CTR stream mode", "ECB/CBC + PKCS7 填充,CTR 流模式").to_string(),
    );
    ui.add_space(16.0);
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

    tool_section(ui, &ui_kit::t!("Parameters", "参数"), |ui| {
        tool_row(ui, |ui| {
            tool_select(ui, &ui_kit::t!("Mode", "模式"), "sm4-mode", &SM4_MODES, &mut t.mode, 130.0);
            tool_select(ui, &ui_kit::t!("Input", "输入"), "sm4-in-fmt", &TEXT_FMTS, &mut t.in_fmt, 130.0);
            tool_select(ui, &ui_kit::t!("Output", "输出"), "sm4-out-fmt", &TEXT_FMTS, &mut t.out_fmt, 130.0);
        });
    });

    // 密钥(与 IV):并排两列,列内是"输入框 + 随机按钮";IV 只在需要它的模式下出现
    // (模式是上面那行刚选的,当帧生效)
    ui.add_space(8.0);
    let needs_iv = Sm4Tool::mode_of(t.mode).needs_iv();
    let random_label = ui_kit::t!("Random", "随机").to_string();
    let hint = ui_kit::t!("16 bytes, 32 hex chars", "16 字节,32 个十六进制字符").to_string();
    tool_row(ui, |ui| {
        let cols = if needs_iv { 2.0 } else { 1.0 };
        let col_w = ((ui.available_width() - 12.0 * (cols - 1.0)) / cols).min(320.0);
        let field_w = col_w - 8.0 - button_w(ui, &random_label);
        tool_col(ui, &ui_kit::t!("Key", "密钥"), col_w, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                theme::field_hint(ui, "sm4-key", &mut t.key, field_w, false, &hint);
                if theme::button(ui, &random_label, theme::BtnKind::Outline).clicked() {
                    t.key = shujing_core::sm4_tool::random_hex16();
                }
            })
        });
        if needs_iv {
            tool_col(ui, "IV", col_w, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    theme::field_hint(ui, "sm4-iv", &mut t.iv, field_w, false, &hint);
                    if theme::button(ui, &random_label, theme::BtnKind::Outline).clicked() {
                        t.iv = shujing_core::sm4_tool::random_hex16();
                    }
                })
            });
        }
    });

    // 明文 / 密文
    let in_label = if t.encrypt {
        ui_kit::t!("Plaintext", "明文")
    } else {
        ui_kit::t!("Ciphertext", "密文")
    };
    let in_hint = if t.encrypt {
        ui_kit::t!("Text to encrypt; the ciphertext updates as you type", "输入明文,密文实时计算")
    } else {
        ui_kit::t!("Ciphertext to decrypt; the plaintext updates as you type", "输入密文,明文实时计算")
    };
    ui.add_space(12.0);
    tool_field_ml(ui, in_label, "sm4-in", &mut t.input, wide, 4, in_hint);
    t.refresh();

    // 报错只在"已经开始填"之后出现:默认空态不摆一行红字
    let started = !t.key.is_empty() || !t.iv.is_empty() || !t.input.is_empty();
    if started {
        if let Some(Err(e)) = &t.result {
            ui.add_space(8.0);
            tool_error(ui, e);
        }
    }
    let ok_out = match &t.result {
        Some(Ok(out)) => Some(out.clone()),
        _ => None,
    };
    let mut shown = ok_out.clone().unwrap_or_default();
    let out_hint = if ok_out.is_some() {
        String::new()
    } else {
        ui_kit::t!("Fill in the key and text; the result appears here", "填写密钥与文本后,结果会显示在这里").to_string()
    };
    let out_title = if t.encrypt {
        ui_kit::t!("Ciphertext", "密文")
    } else {
        ui_kit::t!("Plaintext", "明文")
    };
    let w = ui.available_width();
    // 右起:复制输出 在最右,输出变输入 在它左边
    tool_block(ui, out_title, "", p.muted, "sm4-out", &mut shown, w, 4, &out_hint, |ui| {
        let Some(out) = ok_out else { return };
        if ghost_button(ui, ui_kit::t!("Output → input", "输出变输入"))
            && !out.is_empty()
        {
            t.input = out.clone();
        }
        if ghost_button(ui, ui_kit::t!("Copy output", "复制输出")) {
            actions.push(TabAction::CopyToClipboard { text: out, toast: copied().into() });
        }
    });
    ui.add_space(8.0);
    tool_note(
        ui,
        &ui_kit::t!(
            "Chinese standard SM4 (GB/T 32907-2016). ECB/CBC use PKCS#7 padding; CTR is a stream mode with no padding. If the decrypted output is not valid UTF-8, switch the output format to Hex",
            "国密 SM4(GB/T 32907-2016)。ECB/CBC 用 PKCS#7 填充,CTR 为流式不填充;解密结果不是合法 UTF-8 时请把输出格式切到 Hex",
        ),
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
        &ui_kit::t!("Seeded fake data: reproducible, valid formats", "种子可控的造假数据:可复现、格式合法").to_string(),
    );

    tool_section(ui, &ui_kit::t!("Output", "输出"), |ui| {
        tool_row(ui, |ui| {
            tool_field(ui, &ui_kit::t!("Rows", "行数"), "fk-rows", &mut t.rows, 90.0, "20");
            tool_field(ui, &ui_kit::t!("Seed", "种子"), "fk-seed", &mut t.seed, 110.0, "42");
            tool_select(ui, &ui_kit::t!("Format", "格式"), "fk-fmt", &FK_FMTS, &mut t.fmt, 150.0);
            if t.fmt == 2 {
                tool_field(ui, &ui_kit::t!("Table", "表名"), "fk-table", &mut t.table, 150.0, "users");
            }
            let sel = if t.preset == 0 {
                ui_kit::t!("Custom", "自定义").to_string()
            } else {
                fk_preset_name(t.preset - 1).to_string()
            };
            let opts: Vec<(String, String)> = std::iter::once((
                "__none".to_string(),
                ui_kit::t!("Custom", "自定义").to_string(),
            ))
            .chain(
                FK_PRESET_KEYS
                    .iter()
                    .enumerate()
                    .map(|(i, k)| (k.to_string(), fk_preset_name(i).to_string())),
            )
            .collect();
            if let Some(v) = tool_select_val(ui, &ui_kit::t!("Preset", "预设"), "fk-preset", &sel, &opts, 150.0) {
                if v == "__none" {
                    t.preset = 0;
                } else if let Some(i) = FK_PRESET_KEYS.iter().position(|k| *k == v) {
                    t.preset = i + 1;
                    t.fields = fk_preset_fields(i);
                }
            }
        });
    });

    // 字段表:列头 + 每行(列名/类型/参数/唯一/删除);删除收集到行尾统一应用
    tool_section(ui, &ui_kit::t!("Fields", "字段"), |ui| {
        let avail = ui.available_width();
        let (w_name, w_kind, w_rm, w_unique) = (150.0, 130.0, 28.0, 52.0);
        let w_param = (avail - w_name - w_kind - w_rm - w_unique - 8.0 * 4.0).max(110.0);
        // 列头与数据行同一套宽度序列逐列排,天然对齐
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for (w, label) in [
                (w_name, ui_kit::t!("Column", "列名")),
                (w_kind, ui_kit::t!("Type", "类型")),
                (w_param, ui_kit::t!("Parameter", "参数")),
                (w_unique, ui_kit::t!("Unique", "唯一")),
            ] {
                tool_cell(ui, w, |ui| tool_label_dim(ui, label));
            }
        });
        ui.add_space(2.0);
        let kind_names: Vec<&str> =
            shujing_core::faker::all_kinds().iter().map(|(_, n)| *n).collect();
        let mut remove: Option<usize> = None;
        for (i, f) in t.fields.iter_mut().enumerate() {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                theme::field_hint(ui, &format!("fk-name-{i}"), &mut f.name, w_name, false, ui_kit::t!("Column", "列名"));
                fmt_select_w(ui, &format!("fk-kind-{i}"), &kind_names, &mut f.kind, w_kind);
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
                // 行里没有标签槽:唯一开关/删除按钮按输入框高度居中(tool_ctl 会多垫一个标签槽)。
                // 开关占满"唯一"列(w_unique),在列内居中——删除按钮才落在页面列右缘
                tool_ctl_bare(ui, egui::vec2(w_unique, 18.0), |ui| {
                    ui.add_space((w_unique - 15.0) / 2.0);
                    theme::checkbox_named(ui, &mut f.unique, "", ui_kit::t!("Unique", "唯一"));
                });
                tool_ctl_bare(ui, egui::vec2(28.0, 28.0), |ui| {
                    if tool_remove(ui) {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            // 至少留一个字段(空表在 core 校验里报错,但 UI 上删光无从下手恢复)
            if t.fields.len() > 1 {
                t.fields.remove(i);
            }
        }
        ui.add_space(4.0);
        if theme::button(ui, ui_kit::t!("+ Add field", "+ 添加字段"), theme::BtnKind::Outline).clicked() {
            t.fields.push(FkField::default());
        }
    });
    t.refresh();

    match &t.result {
        None => {}
        Some(Err(e)) => {
            ui.add_space(8.0);
            tool_error(ui, e);
        }
        Some(Ok(out)) => {
            let mut shown = out.clone();
            let w = ui.available_width();
            ui.add_space(14.0);
            tool_block(ui, &ui_kit::t!("Preview", "预览"), "", p.muted, "fk-out", &mut shown, w, 10, "", |ui| {
                if ghost_button(ui, ui_kit::t!("Copy output", "复制输出")) {
                    actions.push(TabAction::CopyToClipboard { text: out.clone(), toast: copied().into() });
                }
            });
        }
    }
    ui.add_space(8.0);
    tool_note(
        ui,
        &ui_kit::t!(
            "Same seed gives byte-identical, reproducible output. All data is random and fictitious but format-valid, for dev/test filling only (ID numbers pass the GB 11643 checksum)",
            "种子固定则输出逐字节一致,可复现;数据均为随机虚构、格式合法,仅供开发测试填充(身份证校验码符合 GB 11643)",
        ),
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

pub(crate) const HTTP_METHODS: [&str; 7] = ["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];
/// 响应区高度:与响应体块(10 行)同高,空态/发送中的占位卡也用它,页面不跳
const RESP_H: f32 = 10.0 * 17.0 + 12.0;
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
    /// cURL 导入(批次134):粘贴的命令行 + 解析错误
    pub curl_in: String,
    pub curl_err: String,
    /// 响应区分段页签:0 响应体 / 1 响应头
    pub resp_tab: usize,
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
            resp_tab: 0,
            curl_in: String::new(),
            curl_err: String::new(),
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
        &ui_kit::t!("Method/URL/headers/body, cURL preview", "方法 / URL / 请求头 / 请求体,可预览 cURL").to_string(),
    );
    ui.add_space(16.0);

    // 从 cURL 导入(批次134):粘贴命令行解析成请求要素,回填方法/URL/头/体
    tool_section_head(ui, &ui_kit::t!("Import from cURL", "从 cURL 导入"), |ui| {}, |ui| {
        let w = ui.available_width();
        theme::code_box(ui, "http-curl-in", &mut t.curl_in, w, 3, r#"curl -X POST 'https://…' -H 'Content-Type: application/json' -d '{"k":"v"}'"#);
        if !t.curl_err.is_empty() {
            ui.add_space(6.0);
            tool_error(ui, &t.curl_err.clone());
        }
        ui.add_space(6.0);
        if theme::button(ui, ui_kit::t!("Parse and fill", "解析并填入"), theme::BtnKind::Primary).clicked() {
            let cmd = t.curl_in.trim().to_string();
            if cmd.is_empty() {
                t.curl_err = ui_kit::t!("Paste a curl command first", "先粘贴 curl 命令").to_string();
            } else {
                match shujing_core::http_tool::parse_curl(&cmd) {
                    Err(e) => t.curl_err = e,
                    Ok(c) => {
                        t.curl_err.clear();
                        if let Some(i) = HTTP_METHODS.iter().position(|m| m.eq_ignore_ascii_case(&c.method)) {
                            t.method = i;
                        }
                        t.url = c.url;
                        if !c.headers.is_empty() {
                            t.headers = c.headers.clone();
                        }
                        if let Some(body) = &c.body {
                            t.body = body.clone();
                            // 体是 JSON 就按 JSON 模式发;否则按表单
                            t.body_mode = if serde_json::from_str::<serde_json::Value>(body).is_ok() {
                                1
                            } else {
                                2
                            };
                        }
                        t.follow = t.follow || c.follow;
                        t.curl_in.clear();
                    }
                }
            }
        }
    });

    // 请求行:方法 / URL / 发送——一个复合控件,不带标签。右到左排:
    // 发送按钮、吃掉剩余宽度的 URL、方法(在最左)
    tool_flex_row(ui, |ui| {
        // 按钮只画一次:别把绘制写进 if 条件(条件为真且没点中时会再画一个)
        let btn = if t.running {
            theme::button(ui, ui_kit::t!("Sending…", "发送中…"), theme::BtnKind::Secondary)
        } else {
            theme::button(ui, ui_kit::t!("Send", "发送"), theme::BtnKind::Primary)
        };
        if btn.clicked() {
            actions.push(TabAction::HttpSend { tab_id: tab_id.to_string() });
        }
        let w_method = 96.0;
        let w_url = (ui.available_width() - w_method - 8.0).max(180.0);
        theme::field_hint(ui, "http-url", &mut t.url, w_url, false, "https://api.example.com/v1/…");
        fmt_select_w(ui, "http-method", &HTTP_METHODS, &mut t.method, w_method);
    });
    // 选项:跟随重定向 / 超时
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        theme::checkbox(ui, &mut t.follow, ui_kit::t!("Follow redirects", "跟随重定向"));
        ui.label(RichText::new(ui_kit::t!("Timeout", "超时")).size(theme::fs_px(11.5)).color(p.muted));
        theme::field_hint(ui, "http-timeout", &mut t.timeout_s, 64.0, false, "30");
        ui.label(RichText::new(ui_kit::t!("s", "秒")).size(theme::fs_px(11.5)).color(p.muted));
    });

    // 请求头:名/值/删,一行一个复合控件(左到右:名称、吃剩余宽度的值、行尾删除)。
    // 删除收集到循环后统一应用(避免同帧 id 复用)。「+ 添加头」在段标题行右侧。
    // 此前删除按钮用 tool_ctl 垫了一个标签槽,落到输入框下方半个行高
    let mut add_header = false;
    tool_section_head(ui, &ui_kit::t!("Request headers", "请求头"), |ui| {
        add_header = theme::button(ui, ui_kit::t!("+ Add header", "+ 添加头"), theme::BtnKind::Outline).clicked();
    }, |ui| {
        kv_rows(ui, "http", ui_kit::t!("Name", "名称"), ui_kit::t!("Value", "值"), &mut t.headers);
    });
    if add_header {
        t.headers.push((String::new(), String::new()));
    }

    // 请求体:页签决定体模式;Content-Type 自动带(头表里写了以头表为准)
    tool_section(ui, &ui_kit::t!("Request body", "请求体"), |ui| {
        tool_tabs(ui, &http_body_modes(), &mut t.body_mode);
        if t.body_mode > 0 {
            let (hint, ct) = match t.body_mode {
                1 => (r#"{"key": "value"}"#, "application/json"),
                2 => ("key=value&key2=value2", "application/x-www-form-urlencoded"),
                _ => ("", "text/plain"),
            };
            let hint = if hint.is_empty() { ui_kit::t!("Raw request body", "原始请求体") } else { hint };
            ui.add_space(12.0);
            tool_field_ml(ui, &ui_kit::t!("Body", "内容"), "http-body", &mut t.body, wide, 4, hint);
            ui.add_space(6.0);
            tool_note(ui, &ui_kit::tf!(
                "Content-Type: {ct} is sent automatically (the header table wins if it sets one)",
                "发送时自动带 Content-Type: {ct}(头表里写了则以头表为准)",
                ct = ct,
            ));
        }
    });

    // 响应区:状态行在段标题行(状态码 + 耗时/大小;复制 cURL / 复制响应体在右),
    // 下面是"响应体 / 响应头"分段页签。空态与发送中给同高的占位,页面不在
    // "有结果/没结果"之间大幅跳动(此前空态是一条单行输入框样子的框)
    let mut copy_curl = false;
    let mut copy_body = false;
    // 标题行只读得到页签快照:内容闭包要可变借 t.resp_tab(分段页签),两个闭包同时存活
    let tab_now = t.resp_tab;
    tool_section_head(ui, &ui_kit::t!("Response", "响应"), |ui| {
        let Some(Ok(r)) = &t.result else { return };
        if ghost_button(ui, ui_kit::t!("Copy cURL", "复制 cURL")) {
            copy_curl = true;
        }
        if tab_now == 0 && ghost_button(ui, ui_kit::t!("Copy response body", "复制响应体")) {
            copy_body = true;
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let st_color = if r.status < 400 { p.green } else { p.red };
            ui.label(
                RichText::new(format!("{} {}", r.status, r.reason))
                    .size(theme::fs_px(12.5))
                    .strong()
                    .color(st_color),
            );
            ui.label(
                RichText::new(ui_kit::tf!(
                    "{} ms · {}",
                    "{} ms · {}",
                    r.duration_ms,
                    fmt_bytes(r.body_bytes)
                ))
                .size(theme::fs_px(12.0))
                .color(p.muted),
            );
        });
    }, |ui| {
        let w = ui.available_width();
        if t.running {
            tool_empty(ui, w, RESP_H, &ui_kit::t!("Sending…", "发送中…"));
            return;
        }
        match &t.result {
            None => tool_empty(
                ui,
                w,
                RESP_H,
                &ui_kit::t!("Send a request; the response appears here", "发送请求后,响应会显示在这里"),
            ),
            Some(Err(e)) => tool_error(ui, e),
            Some(Ok(r)) => {
                let body_tab = ui_kit::t!("Body", "响应体");
                let head_tab = ui_kit::tf!("Headers ({})", "响应头({})", r.headers.len());
                let tab = theme::form_tabs(ui, &[body_tab, head_tab.as_str()], &mut t.resp_tab);
                ui.add_space(12.0);
                if r.redirected {
                    ui.label(
                        RichText::new(ui_kit::tf!("Redirected to {}", "已重定向 → {}", r.final_url))
                            .size(theme::fs_px(12.0))
                            .color(p.muted),
                    );
                    ui.add_space(8.0);
                }
                if tab == 0 {
                    let mut shown = r.body.clone();
                    theme::code_box(ui, "http-body-out", &mut shown, w, 10, "");
                    if r.body_truncated {
                        ui.add_space(6.0);
                        tool_note(ui, &ui_kit::tf!(
                            "Preview truncated, {} bytes in total. Use Copy response body for the full content",
                            "预览截断,共 {} 字节;完整内容请用「复制响应体」",
                            fmt_bytes(r.body_bytes)
                        ));
                    }
                } else {
                    tool_card(ui, |ui| {
                        let mut copy: Option<String> = None;
                        tool_rows(ui, r.headers.len(), 32.0, |i, ui| {
                            let (k, v) = &r.headers[i];
                            let row = ui.max_rect();
                            let resp = ui.interact(row, egui::Id::new(("http-resp-h", i)), egui::Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(row, 4.0, p.row_hover);
                            }
                            // 文字直接画在行矩形上(整行一个点击目标);值超长在卡片内
                            // 尾部省略、悬停看全文;点整行复制"名: 值"
                            let painter = ui.painter();
                            let key_w = 180.0_f32.min(row.width() * 0.4);
                            let g = painter.layout_job(clip_job(k, key_w, theme::mono(12.0)));
                            painter.galley(egui::pos2(row.left() + 4.0, row.center().y - g.size().y / 2.0), g, p.text2);
                            let avail = (row.right() - (row.left() + 4.0) - key_w - 12.0 - 12.0).max(40.0);
                            let clipped = text_w(ui, v, theme::mono(12.5)) > avail;
                            let g = painter.layout_job(clip_job(v, avail, theme::mono(12.5)));
                            painter.galley(
                                egui::pos2(row.left() + 4.0 + key_w + 12.0, row.center().y - g.size().y / 2.0),
                                g,
                                p.text,
                            );
                            if clipped {
                                resp.clone().tip(v.clone());
                            }
                            resp.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{k}: {v}"))
                            });
                            if resp.clicked() {
                                copy = Some(format!("{k}: {v}"));
                            }
                        });
                        if let Some(text) = copy {
                            actions.push(TabAction::CopyToClipboard { text, toast: copied().into() });
                        }
                    });
                }
            }
        }
    });
    if copy_curl {
        let curl = shujing_core::http_tool::to_curl(&t.build_request());
        actions.push(TabAction::CopyToClipboard { text: curl, toast: copied().into() });
    }
    if copy_body {
        if let Some(Ok(r)) = &t.result {
            actions.push(TabAction::CopyToClipboard { text: r.body.clone(), toast: copied().into() });
        }
    }
    ui.add_space(8.0);
    tool_note(
        ui,
        &ui_kit::t!(
            "Requests are sent from a background thread; timeouts and connection failures are reported as-is. Response bodies over 1 MB are previewed up to the first 1 MB, with the original size reported",
            "请求由后台线程发出,超时/连接失败如实报告;响应体超过 1 MB 只预览前 1 MB,原始大小如实报",
        ),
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
        &ui_kit::t!("Generate key pairs, OAEP/PSS encrypt-decrypt and signing", "生成密钥对,OAEP / PSS 加解密与签名").to_string(),
    );

    // 密钥:段标题行右侧是"位数 + 生成"(后台跑,期间按钮变"生成中…")。
    // 标题行闭包只碰局部变量(位数下标/点击标志),不借 t——它和内容闭包同时存活
    let mut gen_click = false;
    let generating = t.generating;
    let mut bits_idx = rsa::GEN_BITS.iter().position(|b| *b == t.bits).unwrap_or(1);
    tool_section_head(ui, &ui_kit::t!("Keys", "密钥"), |ui| {
        // 右起:生成按钮在最右,位数下拉在它左边(右到左布局里先画的是最右的)
        ui.spacing_mut().item_spacing.x = 8.0;
        let label = if generating {
            ui_kit::t!("Generating…", "生成中…")
        } else {
            ui_kit::t!("Generate key pair", "生成密钥对")
        };
        let kind = if generating {
            theme::BtnKind::Secondary
        } else {
            theme::BtnKind::Primary
        };
        if theme::button(ui, label, kind).clicked() && !generating {
            gen_click = true;
        }
        fmt_select_w(ui, "rsa-bits", &RSA_GEN_BIT_NAMES, &mut bits_idx, 96.0);
    }, |ui| {
        // 私钥 / 公钥:宽时并排(各占一半),窄了上下排。框是可编辑的密钥本体
        // (改动回写);标题行右侧是状态与"复制"
        let avail = ui.available_width();
        let side = avail >= 640.0;
        let w = if side { (avail - 12.0) / 2.0 } else { avail };
        let mut priv_shown = t.private_key.clone();
        let mut pub_shown = t.public_key.clone();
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
        let mut copy_priv = false;
        let mut copy_pub = false;
        let mut priv_block = |ui: &mut egui::Ui| {
            tool_block(
                ui,
                &ui_kit::t!("Private key", "私钥"),
                &priv_status.0,
                priv_status.1,
                "rsa-priv",
                &mut priv_shown,
                w,
                4,
                "-----BEGIN PRIVATE KEY-----",
                |ui| {
                    if priv_ok
                        && ghost_button(ui, ui_kit::t!("Copy private key", "复制私钥"))
                    {
                        copy_priv = true;
                    }
                },
            );
        };
        let mut pub_block = |ui: &mut egui::Ui| {
            tool_block(
                ui,
                &ui_kit::t!("Public key", "公钥"),
                &pub_status.0,
                pub_status.1,
                "rsa-pub",
                &mut pub_shown,
                w,
                4,
                "-----BEGIN PUBLIC KEY-----",
                |ui| {
                    if pub_ok
                        && ghost_button(ui, ui_kit::t!("Copy public key", "复制公钥"))
                    {
                        copy_pub = true;
                    }
                },
            );
        };
        if side {
            tool_row(ui, |ui| {
                priv_block(ui);
                pub_block(ui);
            });
        } else {
            priv_block(ui);
            ui.add_space(8.0);
            pub_block(ui);
        }
        if copy_priv {
            actions.push(TabAction::CopyToClipboard {
                text: t.private_key.clone(),
                toast: copied().into(),
            });
        }
        if copy_pub {
            actions.push(TabAction::CopyToClipboard {
                text: t.public_key.clone(),
                toast: copied().into(),
            });
        }
        if priv_shown != t.private_key {
            t.private_key = priv_shown;
        }
        if pub_shown != t.public_key {
            t.public_key = pub_shown;
        }
        // 从私钥导出:公钥框被填成与私钥配套的 SPKI PEM
        ui.add_space(8.0);
        let exported = t
            .private()
            .as_ref()
            .ok()
            .map(rsa::public_pem_from_private)
            .unwrap_or(Err(String::new()));
        if theme::button(ui, ui_kit::t!("Derive public key from private key", "从私钥导出公钥"), theme::BtnKind::Outline).clicked()
            && exported.is_ok()
        {
            t.public_key = exported.unwrap_or_default();
        }
    });
    t.bits = rsa::GEN_BITS[bits_idx.min(rsa::GEN_BITS.len() - 1)];
    if gen_click {
        actions.push(TabAction::RsaGenerate {
            tab_id: tab_id.to_string(),
            bits: t.bits,
        });
    }
    if let Some(e) = &t.gen_error {
        ui.add_space(6.0);
        tool_error(ui, e);
    }

    // 操作与参数
    tool_section(ui, &ui_kit::t!("Encrypt / Decrypt / Sign", "加解密 / 签名"), |ui| {
        tool_tabs(ui, &rsa_ops(), &mut t.op);
        let enc_op = t.op <= 1;
        // PKCS#1 v1.5 加密不用摘要
        let uses_hash = !(enc_op && t.enc_scheme == 0);
        ui.add_space(10.0);
        tool_row(ui, |ui| {
            if enc_op {
                tool_select(ui, &ui_kit::t!("Scheme", "方案"), "rsa-enc-scheme", &RSA_ENC_SCHEMES, &mut t.enc_scheme, 130.0);
            } else {
                tool_select(ui, &ui_kit::t!("Scheme", "方案"), "rsa-sig-scheme", &RSA_SIG_SCHEMES, &mut t.sig_scheme, 130.0);
            }
            if uses_hash {
                tool_select(ui, &ui_kit::t!("Digest", "摘要"), "rsa-hash", &RSA_HASH_NAMES, &mut t.hash, 130.0);
            }
            // 只有 OAEP 用 MGF1
            if enc_op && t.enc_scheme == 1 {
                tool_select(ui, "MGF1", "rsa-mgf", &rsa_mgf1s(), &mut t.mgf, 130.0);
            }
            tool_select(ui, &ui_kit::t!("Text", "文本"), "rsa-text-fmt", &RSA_TEXT_FMTS, &mut t.text_fmt, 110.0);
            tool_select(
                ui,
                &ui_kit::t!("Ciphertext / signature", "密文/签名"),
                "rsa-data-fmt",
                &RSA_DATA_FMTS,
                &mut t.data_fmt,
                130.0,
            );
        });

        // 输入
        let in_label = [
            ui_kit::t!("Plaintext", "明文"),
            ui_kit::t!("Ciphertext", "密文"),
            ui_kit::t!("Message", "消息"),
            ui_kit::t!("Message", "消息"),
        ][t.op.min(3)];
        ui.add_space(10.0);
        tool_field_ml(ui, in_label, "rsa-in", &mut t.input, wide, 3, "");
        if t.op == 3 {
            ui.add_space(8.0);
            tool_field_ml(ui, &ui_kit::t!("Signature", "签名"), "rsa-sig", &mut t.sig_input, wide, 2, "");
        }
        t.refresh();
        let outcome = t.outcome.clone().unwrap_or_default();

        // 结果:错误 / 验签结论 / 输出块(标题行右侧是一键反向与复制)
        if let Some(e) = &outcome.error {
            ui.add_space(8.0);
            tool_error(ui, e);
        }
        match outcome.verdict {
            Some(valid) => {
                ui.add_space(8.0);
                let scheme = if t.sig_scheme == 1 { "PSS" } else { "PKCS#1 v1.5" };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(
                        RichText::new(if valid {
                            ui_kit::t!("Valid signature", "签名有效")
                        } else {
                            ui_kit::t!("Invalid signature", "签名无效")
                        })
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
                let snapshot = outcome.output.clone();
                let w = ui.available_width();
                tool_block(ui, out_label, "", p.muted, "rsa-out", &mut out_shown, w, 5, "", |ui| {
                    // 一键反向:加→解 / 解→加 / 签→验(输出编码与下一步的输入编码一致)
                    let next = match t.op {
                        0 => Some((1, ui_kit::t!("Use for decryption", "拿去解密"), false)),
                        1 => Some((0, ui_kit::t!("Use for encryption", "拿去加密"), false)),
                        2 => Some((3, ui_kit::t!("Use for verification", "拿去验签"), true)),
                        _ => None,
                    };
                    if let Some((op, label, to_sig)) = next {
                        if ghost_button(ui, label) {
                            if to_sig {
                                t.sig_input = snapshot.clone();
                            } else {
                                t.input = snapshot.clone();
                            }
                            t.op = op;
                        }
                    }
                    if ghost_button(ui, ui_kit::t!("Copy output", "复制输出")) {
                        actions.push(TabAction::CopyToClipboard { text: snapshot.clone(), toast: copied().into() });
                    }
                });
            }
            _ => {}
        }
    });

    // 如实告知的注意事项(只列与当前选项相关的)
    let enc_op = t.op <= 1;
    let pkcs1_enc = enc_op && t.enc_scheme == 0;
    let pkcs1_sig = !enc_op && t.sig_scheme == 0;
    let uses_hash = !(enc_op && t.enc_scheme == 0);
    let mut warned = false;
    if pkcs1_enc || pkcs1_sig {
        ui.add_space(8.0);
        status(
            ui,
            &crate::icons::TRIANGLE_ALERT,
            p.orange,
            ui_kit::t!(
                "PKCS#1 v1.5 is kept for compatibility only: the rsa crate documents a remaining Marvin timing-attack surface (rustcrypto/RSA#626). Use OAEP / PSS for new systems",
                "PKCS#1 v1.5 仅为兼容保留:rsa 库自述仍有 Marvin 时序攻击面(rustcrypto/RSA#626),新系统请用 OAEP / PSS",
            ),
        );
        warned = true;
    }
    if pkcs1_enc && t.op == 1 {
        if !warned {
            ui.add_space(8.0);
        }
        status(
            ui,
            &crate::icons::TRIANGLE_ALERT,
            p.orange,
            ui_kit::t!(
                "PKCS#1 v1.5 decryption does not verify padding: with a wrong ciphertext or key it still outputs something, so check that it is the original text",
                "PKCS#1 v1.5 解密不校验填充:密文或密钥不对时也会输出一串结果,请核对是否为原文",
            ),
        );
    }
    if uses_hash && t.hash == 0 {
        if !warned {
            ui.add_space(8.0);
        }
        status(
            ui,
            &crate::icons::TRIANGLE_ALERT,
            p.orange,
            ui_kit::t!("SHA-1 is no longer secure, kept for compatibility only", "SHA-1 已不安全,仅为兼容保留"),
        );
    }
    ui.add_space(8.0);
    tool_note(
        ui,
        &ui_kit::t!(
            "RSA can only handle short data: plaintext limit = modulus bytes - scheme overhead (190 bytes for 2048-bit + OAEP-SHA-256). For larger data, encrypt with a symmetric cipher and wrap the key with RSA. Keys stay in local memory only, never written to disk or sent over the network",
            "RSA 只能处理很短的数据:明文上限 = 模长字节数 − 方案开销(2048 位 + OAEP-SHA-256 为 190 字节);大段数据请用对称加密后再用 RSA 封装密钥。密钥只在本地内存中使用,不写盘、不联网",
        ),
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
        &ui_kit::t!("Connect, send/receive, Ping/Close message log", "连接 / 收发 / Ping / 关闭,消息日志").to_string(),
    );
    ui.add_space(16.0);

    // 地址行不设"模式"下拉:地址本身就说明了协议(ws:// wss:// 是 WebSocket,
    // 主机:端口 是 TCP),解读实时显示在下面一行。
    // 地址 + 超时 + 连接/断开:一个复合控件,不带标签
    let is_ws = !matches!(
        shujing_core::ws_tool::parse_endpoint(&t.address),
        Ok(ep) if ep.kind == EndpointKind::Tcp
    );
    let avail = ui.available_width();
    // 地址 + 超时 + 连接/断开:一个复合控件,不带标签。右到左排(连接按钮、秒、
    // 超时框、超时标签),地址框吃掉剩余宽度
    tool_flex_row(ui, |ui| {
        if t.can_connect() {
            if theme::button(ui, ui_kit::t!("Connect", "连接"), theme::BtnKind::Primary).clicked() {
                actions.push(TabAction::WsConnect { tab_id: tab_id.to_string() });
            }
        } else if t.state == WS_CONNECTING {
            // 可点但无事发生:连接结果由后台会话回报
            theme::button(ui, ui_kit::t!("Connecting…", "连接中…"), theme::BtnKind::Secondary);
        } else if t.state == WS_CLOSING {
            theme::button(ui, ui_kit::t!("Closing…", "关闭中…"), theme::BtnKind::Secondary);
        } else if theme::button(ui, ui_kit::t!("Disconnect", "断开"), theme::BtnKind::Outline).clicked() {
            actions.push(TabAction::WsDisconnect { tab_id: tab_id.to_string() });
        }
        ui.label(RichText::new(ui_kit::t!("s", "秒")).size(theme::fs_px(11.5)).color(p.muted));
        theme::field_hint(ui, "ws-timeout", &mut t.timeout_s, 64.0, false, "10");
        ui.label(RichText::new(ui_kit::t!("Timeout", "超时")).size(theme::fs_px(11.5)).color(p.muted));
        theme::field_hint(
            ui,
            "ws-addr",
            &mut t.address,
            ui.available_width().max(160.0),
            false,
            ui_kit::t!("ws://127.0.0.1:8765/path or host:port (TCP)", "ws://127.0.0.1:8765/path 或 主机:端口(TCP)"),
        );
    });
    let (note, bad) = ws_endpoint_note(&t.address);
    ui.add_space(6.0);
    ui.label(
        RichText::new(note)
            .size(theme::fs_px(11.0))
            .color(if bad { p.red } else { p.muted }),
    );

    // 请求头(只对 WebSocket 有意义):「+ 添加请求头」在段标题行右侧
    if is_ws {
        let mut add_header = false;
        tool_section_head(ui, &ui_kit::t!("Request headers", "请求头"), |ui| {
            add_header = theme::button(ui, ui_kit::t!("+ Add header", "+ 添加请求头"), theme::BtnKind::Outline).clicked();
        }, |ui| {
            kv_rows(ui, "ws", ui_kit::t!("Header name", "请求头名称"), ui_kit::t!("Value", "值"), &mut t.headers);
        });
        if add_header {
            t.headers.push((String::new(), String::new()));
        }
    }

    // 事件日志:段标题行 = 标题 + 状态(圆点 + 说明)+ 右侧操作(Ping / 清空 / 复制)
    let mut clear_rows = false;
    let mut copy_timeline = false;
    let timeline_text = t.timeline_text();
    // 内容闭包留空:时间线要可变借 t 之后自己画;标题闭包只共享借 t 读状态
    tool_section_head(ui, &ui_kit::t!("Event log", "事件日志"), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if !t.rows.is_empty() {
            if theme::button(ui, ui_kit::t!("Copy timeline", "复制时间线"), theme::BtnKind::Outline).clicked() {
                copy_timeline = true;
            }
            if theme::button(ui, ui_kit::t!("Clear timeline", "清空时间线"), theme::BtnKind::Outline).clicked() {
                clear_rows = true;
            }
        }
        if t.is_connected() && is_ws {
            if theme::button(ui, "Ping", theme::BtnKind::Outline).clicked() {
                actions.push(TabAction::WsPing { tab_id: tab_id.to_string() });
            }
        }
        // 会话到哪一步了:圆点是画出来的(● 字符会随字体回退撑乱行高)
        let color = match t.state {
            WS_CONNECTED => p.green,
            WS_CONNECTING | WS_CLOSING => p.orange,
            WS_ENDED if t.rows.last().is_some_and(|r| r.error) => p.red,
            _ => p.muted,
        };
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            let (dot, _) = ui.allocate_exact_size(egui::vec2(9.0, 18.0), egui::Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.5, color);
            ui.label(RichText::new(&t.note).size(theme::fs_px(12.5)).color(color));
        });
    }, |_ui| {});
    if clear_rows {
        t.rows.clear();
    }
    if copy_timeline {
        actions.push(TabAction::CopyToClipboard { text: timeline_text, toast: copied().into() });
    }

    // 时间线:与代码框同款底框,高度随内容收缩(最多 280),新行自动到底
    ui.add_space(2.0);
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

    // 内容:多行代码框(多行 JSON 很常见);连接后才能发,⌘↵ 也能发。
    // 段标题不能正好是「发送」:测试按标签找发送按钮,要求页面上唯一
    tool_section(ui, &ui_kit::t!("Send message", "发送消息"), |ui| {
        let can_send = t.is_connected() && !t.input.trim().is_empty();
        tool_row(ui, |ui| {
            tool_select(ui, &ui_kit::t!("Type", "类型"), "ws-send-kind", &ws_send_kinds(), &mut t.send_kind, 150.0);
            // 按钮只画一次:别把绘制写进 if 条件(条件为真且没点中时会再画一个)
            if can_send && theme::button(ui, ui_kit::t!("Send", "发送"), theme::BtnKind::Primary).clicked() {
                actions.push(TabAction::WsSend { tab_id: tab_id.to_string() });
            }
            let hint = if t.state == WS_IDLE {
                Some(ui_kit::t!("Connect to send", "连接后可发送"))
            } else if can_send {
                Some(ui_kit::t!("⌘↵ Send", "⌘↵ 发送"))
            } else {
                None
            };
            if let Some(hint) = hint {
                tool_ctl_h(ui, 18.0, |ui| {
                    ui.label(RichText::new(hint).size(theme::fs_px(11.0)).color(p.muted))
                });
            }
        });
        let hint = if t.send_kind == 1 {
            ui_kit::t!("48 65 6c 6c 6f (whitespace between bytes is optional)", "48 65 6c 6c 6f(字节间空白可有可无)")
        } else {
            ui_kit::t!("Text to send (JSON, message…)", "要发送的文本(JSON、消息…)")
        };
        tool_label(ui, &ui_kit::t!("Message", "消息").to_string());
        let resp = theme::code_box(ui, "ws-input", &mut t.input, ui.available_width(), 3, hint);
        if can_send
            && resp.has_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.command)
        {
            actions.push(TabAction::WsSend { tab_id: tab_id.to_string() });
        }
    });
    ui.add_space(8.0);
    tool_note(
        ui,
        &ui_kit::t!(
            "WebSocket sends and receives by frame (text/binary/Ping) and automatically replies to Ping with Pong; TCP is a raw byte stream, each chunk read is logged as a row. The session runs in the background; closing the tab disconnects",
            "WebSocket 按帧收发(文本/二进制/Ping),收到 Ping 会自动回 Pong;TCP 是原始字节流,每次读到的字节块记一行。会话在后台进行,关掉标签即断开",
        ),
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
    /// 识别(批次134):图片文件路径 / 识别中 / 结果文本(可能多码)/ 错误
    pub dec_path: String,
    pub dec_loading: bool,
    pub dec_rows: Vec<String>,
    pub dec_err: String,
    /// 识别任务代次:连续拖两张图时旧图的迟到结果按它丢弃
    /// (此前是全套工具里唯一没有代次的:旧图先回会顶掉新图的在途态与结果)
    pub(crate) dec_gen: u64,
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
            dec_path: String::new(),
            dec_loading: false,
            dec_rows: Vec::new(),
            dec_err: String::new(),
            dec_gen: 0,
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

/// 二维码:内容自动生成,预览所见即导出所得。宽时左输入右预览,窄了上下排
fn draw_qr(ui: &mut egui::Ui, tab_id: &str, t: &mut QrTool, _wide: f32, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("Generate PNG/SVG, export with version and ECC", "生成 PNG / SVG,带版本与纠错等级导出").to_string(),
    );
    ui.add_space(20.0);
    t.refresh();
    let avail = ui.available_width();
    // 预览列固定 340:模块像素 = 340 ÷ 模块数取整,列再宽也不变(测试按这个像素纪律量)
    let preview_w = 340.0_f32.min(avail);
    let side = avail >= 600.0;
    let tab_id = tab_id.to_string();
    // 一列的宽度随并排/上下排变化;两列共用一个闭包(它们都要可变借 t 和 actions)
    let mut col = |ui: &mut egui::Ui, left: bool, w: f32| {
        if !left {
            // 预览:白底黑模块,尺寸随内容收缩(所见即导出所得,按当前导出边距)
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
                ui.add_space(8.0);
                ui.label(
                    RichText::new(t.info.clone())
                        .size(theme::fs_px(11.5))
                        .color(p.text2),
                );
                let out_px = (m.size as f32 + 2.0 * quiet as f32) * t.export_scale() as f32;
                ui.label(
                    RichText::new(ui_kit::tf!(
                        "Preview {}×{} px (auto-fit to window; export {}×{} px, {} px per module, {} module quiet zone)",
                        "预览 {}×{} px(窗口内自动缩放;导出 {}×{} px,每模块 {} px,边距 {} 模块)",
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
                // 空态:同尺寸的占位卡(虚线框 + 引导语),页面不再是一行飘着的灰字
                let side = ui.available_width().min(340.0).max(80.0);
                let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(side, side));
                let (rect, resp) = ui.allocate_exact_size(rect.size(), egui::Sense::hover());
                ui.painter().rect_filled(
                    rect,
                    egui::CornerRadius::same(theme::radius_ctrl() as u8),
                    p.input_bg,
                );
                theme::dashed_frame(ui.painter(), rect.shrink(0.5), p.border);
                let hint = ui_kit::t!("The QR code is generated as you type", "输入内容后自动生成二维码").to_string();
                let g = ui.painter().layout_no_wrap(
                    hint.clone(),
                    egui::FontId::proportional(theme::fs_px(12.0)),
                    p.muted,
                );
                ui.painter().galley(
                    egui::pos2(rect.center().x - g.size().x / 2.0, rect.center().y - g.size().y / 2.0),
                    g,
                    p.muted,
                );
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Label, true, hint.clone())
                });
            }
            return;
        }
        tool_field_ml(
            ui,
            &ui_kit::t!("Content", "内容").to_string(),
            "qr-input",
            &mut t.input,
            w,
            7,
            &ui_kit::t!("URL or text; the code is generated as you type", "输入 URL 或文本,二维码实时生成").to_string(),
        );
        if !t.error.is_empty() {
            ui.add_space(8.0);
            tool_error(ui, &t.error.clone());
        }
        // 纠错等级:等级越高抗污损能力越强,同内容码点越密
        tool_row(ui, |ui| {
            let labels: Vec<&str> = shujing_core::qr_tool::ALL_ECC.iter().map(|(l, _)| *l).collect();
            tool_select(ui, &ui_kit::t!("Error correction", "纠错"), "qr-ecc", &labels, &mut t.ecc, 130.0);
            // 导出参数:尺寸/边距即预览所用参数
            tool_select(ui, &ui_kit::t!("Per module", "每模块"), "qr-scale", &QR_SCALE_NAMES, &mut t.scale_idx, 110.0);
            tool_select(ui, &ui_kit::t!("Quiet zone", "边距"), "qr-quiet", &QR_QUIET_NAMES, &mut t.quiet_idx, 110.0);
        });
        ui.add_space(8.0);
        tool_note(
            ui,
            &ui_kit::t!(
                "Higher ECC levels resist more damage; the same content gets denser. The smallest version and best mask are chosen automatically",
                "纠错等级越高抗污损能力越强,同内容码点越密。二维码按内容自动选择最小版本与最优掩码",
            ),
        );
        // 导出:没有码的时候按钮置灰(不再是空页面上最亮的一个主按钮)
        let has = t.matrix.is_some();
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let png = ui.add_enabled(has, |ui: &mut egui::Ui| {
                theme::button(ui, ui_kit::t!("Save PNG…", "保存 PNG…"), theme::BtnKind::Primary)
            });
            if png.clicked() {
                actions.push(TabAction::QrSave { tab_id: tab_id.clone(), fmt: 0 });
            }
            let svg = ui.add_enabled(has, |ui: &mut egui::Ui| {
                theme::button(ui, ui_kit::t!("Save SVG…", "保存 SVG…"), theme::BtnKind::Outline)
            });
            if svg.clicked() {
                actions.push(TabAction::QrSave { tab_id: tab_id.clone(), fmt: 1 });
            }
        });
    };
    if side {
        let left_w = avail - 12.0 - preview_w;
        tool_row(ui, |ui| {
            tool_cell(ui, left_w, |ui| col(ui, true, left_w));
            tool_cell(ui, preview_w, |ui| col(ui, false, preview_w));
        });
    } else {
        let w = ui.available_width();
        let _ = ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_size(ui.cursor().min, egui::vec2(w, f32::INFINITY)))
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| col(ui, false, w),
        );
        ui.add_space(12.0);
        let w = ui.available_width();
        let _ = ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_size(ui.cursor().min, egui::vec2(w, f32::INFINITY)))
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| col(ui, true, w),
        );
    }
    ui.add_space(8.0);
    tool_note(
        ui,
        &ui_kit::t!(
            "PNG is a pixel image, SVG is vector and scales losslessly. Changing the error-correction level or content recalculates the code",
            "PNG 是像素图、SVG 是矢量可无损缩放。纠错等级或内容一改,码点即重算",
        ),
    );
    // 识别(批次134):拖入/选择含二维码的图片 → 文本。与生成互补;可能多码
    ui.add_space(20.0);
    tool_section(ui, &ui_kit::t!("Recognize", "识别"), |ui| {
        let w = ui.available_width();
        let big = t.dec_path.is_empty();
        let (pick, dropped) = drop_zone(
            ui,
            w.min(ui.available_width()),
            big,
            &crate::icons::FILE_PLUS,
            &if big {
                ui_kit::t!("Drop an image containing a QR code", "把含二维码的图片拖到这里").to_string()
            } else {
                ui_kit::t!("Drop another image, or", "换一张图片,或").to_string()
            },
            &ui_kit::t!("Drop an image containing a QR code", "把含二维码的图片拖到这里").to_string(),
            &ui_kit::t!("Choose image…", "选择图片…").to_string(),
            theme::BtnKind::Outline,
        );
        if let Some(path) = dropped {
            actions.push(TabAction::QrDecodeFile { tab_id: tab_id.to_string(), path });
        }
        if pick {
            actions.push(TabAction::QrPickFile { tab_id: tab_id.to_string() });
        }
        if t.dec_loading {
            ui.add_space(6.0);
            tool_note(ui, &ui_kit::t!("Decoding…", "识别中…"));
        } else if !t.dec_err.is_empty() {
            ui.add_space(6.0);
            tool_error(ui, &t.dec_err.clone());
        } else if !t.dec_rows.is_empty() {
            ui.add_space(8.0);
            let rows: Vec<(String, String)> = t
                .dec_rows
                .iter()
                .enumerate()
                .map(|(i, text)| {
                    (
                        if t.dec_rows.len() == 1 {
                            ui_kit::t!("Text", "文本").to_string()
                        } else {
                            format!("{}{}", ui_kit::t!("Code", "码"), i + 1)
                        },
                        text.clone(),
                    )
                })
                .collect();
            kv_card(ui, "qr-dec", &rows, actions);
            if t.dec_rows.len() > 1 {
                ui.add_space(6.0);
                tool_note(ui, &ui_kit::t!("Multiple codes found; click a row to copy its text", "图里有多枚码,点行复制对应文本"));
            }
        }
    });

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

/// 图片转换:选择/拖入文件即加载预览;格式/质量/缩放即时可改,转换在后台进行。
/// 宽时左源图右输出,窄了上下排
fn draw_img(ui: &mut egui::Ui, tab_id: &str, t: &mut ImpTool, actions: &mut Vec<TabAction>) {
    let p = theme::c();
    tool_header(
        ui,
        &ui_kit::t!("Convert between JPEG/PNG/BMP/GIF/WebP/TGA, with scaling", "JPEG / PNG / BMP / GIF / WebP / TGA 互转,可缩放").to_string(),
    );
    let avail = ui.available_width();
    let side = avail >= 600.0;
    let out_w = 300.0_f32.min(avail);
    let src_w = if side { avail - 12.0 - out_w } else { avail };
    let tab_id = tab_id.to_string();
    // 两列共用一个闭包(它们都要可变借 t 和 actions)
    let mut col = |ui: &mut egui::Ui, src: bool, w: f32| {
        if src {
            tool_section(ui, &ui_kit::t!("Source image", "源图片"), |ui| {
                // 拖放区:还没选图是大块,选了就收成一条(换图),信息与预览跟在下面
                let (pick, dropped) = drop_zone(
                    ui,
                    w.min(ui.available_width()),
                    t.path.is_empty(),
                    &crate::icons::FILE_PLUS,
                    &if t.path.is_empty() {
                        ui_kit::t!("Drop an image here to convert", "把图片拖到这里转换").to_string()
                    } else {
                        ui_kit::t!("Drop another image here, or", "把其他图片拖到这里,或").to_string()
                    },
                    &ui_kit::t!("Drop an image here to convert", "把图片拖到这里转换").to_string(),
                    &ui_kit::t!("Choose image…", "选择图片…").to_string(),
                    if t.path.is_empty() { theme::BtnKind::Primary } else { theme::BtnKind::Outline },
                );
                if let Some(path) = dropped {
                    actions.push(TabAction::ImgFile { tab_id: tab_id.clone(), path });
                }
                if pick {
                    actions.push(TabAction::ImgPickFile { tab_id: tab_id.clone() });
                }
                if let Some(info) = &t.info {
                    let name = t
                        .path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&t.path)
                        .to_string();
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "{} · {} · {}×{} · {}",
                            name,
                            info.format,
                            info.width,
                            info.height,
                            humans_bytes(info.file_bytes)
                        ))
                        .size(theme::fs_px(11.5))
                        .color(p.text2),
                    );
                } else if !t.path.is_empty() && t.loading {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(ui_kit::t!("Decoding…", "解码中…"))
                            .size(theme::fs_px(11.5))
                            .color(p.muted),
                    );
                }
                if !t.error.is_empty() {
                    ui.add_space(6.0);
                    tool_error(ui, &t.error.clone());
                }
                // 预览:源图缩略,按列宽收缩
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
            });
            return;
        }
        tool_section(ui, &ui_kit::t!("Output", "输出"), |ui| {
            let names: Vec<&str> = shujing_core::img_tool::all_out_formats()
                .iter()
                .map(|(l, _)| *l)
                .collect();
            let out_fmt = shujing_core::img_tool::all_out_formats()
                .get(t.out_fmt)
                .map(|(_, f)| *f);
            tool_row(ui, |ui| {
                tool_select(ui, &ui_kit::t!("Format", "格式"), "img-out", &names, &mut t.out_fmt, 150.0);
                if out_fmt == Some(shujing_core::img_tool::ImgFormat::Jpeg) {
                    tool_field(ui, &ui_kit::t!("Quality", "质量"), "img-quality", &mut t.quality, 90.0, "85");
                }
            });
            ui.add_space(8.0);
            // 缩放:留空=原尺寸,一边留空=按另一边等比(写在占位提示里)
            tool_row(ui, |ui| {
                tool_field(
                    ui,
                    &ui_kit::t!("Width", "宽"),
                    "img-w",
                    &mut t.resize_w,
                    130.0,
                    &ui_kit::t!("Original size", "原尺寸").to_string(),
                );
                tool_field(
                    ui,
                    &ui_kit::t!("Height", "高"),
                    "img-h",
                    &mut t.resize_h,
                    130.0,
                    &ui_kit::t!("Keep ratio", "等比").to_string(),
                );
            });
            ui.add_space(10.0);
            // 转换:没有源图(或还在解码/转换中)时按钮置灰不响应
            let can = t.bytes.is_some() && !t.loading && !t.converting;
            let btn = ui.add_enabled(can, |ui: &mut egui::Ui| {
                theme::button(ui, ui_kit::t!("Convert", "转换"), theme::BtnKind::Primary)
            });
            if btn.clicked() {
                actions.push(TabAction::ImgConvert { tab_id: tab_id.clone() });
            }
            if t.converting {
                ui.add_space(6.0);
                tool_note(ui, &ui_kit::t!("Converting…", "转换中…").to_string());
            }
            if !t.result_error.is_empty() {
                ui.add_space(6.0);
                tool_error(ui, &t.result_error.clone());
            }
            // 结果:格式/尺寸/大小 + 保存
            if let Some(out) = &t.result {
                ui.add_space(8.0);
                status(
                    ui,
                    &crate::icons::CIRCLE_CHECK,
                    p.green,
                    ui_kit::tf!(
                        "Converted: {} · {}×{} · {}",
                        "已转换:{} · {}×{} · {}",
                        out.format.name(),
                        out.width,
                        out.height,
                        humans_bytes(out.bytes.len())
                    ),
                );
                ui.add_space(8.0);
                if theme::button(ui, ui_kit::t!("Save…", "保存…"), theme::BtnKind::Primary).clicked() {
                    actions.push(TabAction::ImgSave { tab_id: tab_id.clone() });
                }
                // data URI / Base64(批次135):嵌网页、贴配置用的两种复制
                let mime = match out.format {
                    shujing_core::img_tool::ImgFormat::Png => "image/png",
                    shujing_core::img_tool::ImgFormat::Jpeg => "image/jpeg",
                    shujing_core::img_tool::ImgFormat::Bmp => "image/bmp",
                    shujing_core::img_tool::ImgFormat::Gif => "image/gif",
                    shujing_core::img_tool::ImgFormat::Webp => "image/webp",
                };
                ui.add_space(6.0);
                tool_row(ui, |ui| {
                    use base64::Engine as _;
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&out.bytes);
                    if ghost_button(ui, &ui_kit::t!("Copy data URI", "复制 data URI").to_string()) {
                        actions.push(TabAction::CopyToClipboard {
                            text: format!("data:{mime};base64,{b64}"),
                            toast: copied().into(),
                        });
                    }
                    if ghost_button(ui, &ui_kit::t!("Copy Base64", "复制 Base64").to_string()) {
                        actions.push(TabAction::CopyToClipboard {
                            text: b64,
                            toast: copied().into(),
                        });
                    }
                });
            }
        });
    };
    if side {
        tool_row(ui, |ui| {
            tool_cell(ui, src_w, |ui| col(ui, true, src_w));
            tool_cell(ui, out_w, |ui| col(ui, false, out_w));
        });
    } else {
        let w = ui.available_width();
        let _ = ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_size(ui.cursor().min, egui::vec2(w, f32::INFINITY)))
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| col(ui, true, w),
        );
        ui.add_space(4.0);
        let w = ui.available_width();
        let _ = ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_size(ui.cursor().min, egui::vec2(w, f32::INFINITY)))
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| col(ui, false, w),
        );
    }
    ui.add_space(8.0);
    tool_note(
        ui,
        &ui_kit::t!(
            "Reads PNG / JPEG / BMP / GIF / WebP / TGA; outputs PNG / JPEG / BMP / GIF and WebP (lossless only). Leave resize empty for the original size; leave one side empty to scale proportionally. Transparent pixels are flattened onto white for JPEG",
            "支持 PNG / JPEG / BMP / GIF / WebP / TGA 读取;输出 PNG / JPEG / BMP / GIF 与 WebP(WebP 仅无损)。缩放留空=原尺寸,一边留空=按另一边等比;JPEG 的透明像素会合成到白底",
        ),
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

/// 纯数据的自截图场景名 → 工具(装机包自截图与测试诊断图共用同一份示例数据,
/// 两边的图才对得上)。qr / ws / img 场景带环境变量驱动的真动作(真写文件/真连),
/// 留在 app.rs 里分派,数据部分仍调 shot_fill
pub(crate) fn shot_tool(scene: &str) -> Option<Tool> {
    Some(match scene {
        "toolbox-codec" => Tool::Codec,
        "toolbox-timestamp" | "toolbox-timestamp-batch" => Tool::Timestamp,
        "toolbox-uuid" => Tool::Uuid,
        "toolbox-json" => Tool::Json,
        "toolbox-hash" => Tool::Hash,
        "toolbox-faker" => Tool::Faker,
        "toolbox-http" => Tool::Http,
        "toolbox-sm4" => Tool::Sm4,
        "toolbox-regex" => Tool::Regex,
        "toolbox-cron" | "toolbox-cron-quartz" => Tool::Cron,
        "toolbox-jwt" => Tool::Jwt,
        "toolbox-rsa" => Tool::Rsa,
        _ => return None,
    })
}

/// 给工具页填自截图/诊断图用的示例数据(场景名见 [`shot_tool`];ws 只填表单不真连)
pub(crate) fn shot_fill(tb: &mut ToolboxTab, scene: &str) {
    match scene {
        "toolbox-codec" => tb.codec.input = "数镜 shujing-native\n第二行".into(),
        "toolbox-timestamp" => {
            tb.ts.stamp_in = "1796309100000".into();
            tb.ts.date_in = "2026-11-28 10:30:00".into();
            tb.ts.calc_base = "2026-01-31 12:00:00".into();
            tb.ts.calc_mo = "1".into();
            tb.ts.calc_d = "10".into();
            tb.ts.calc_h = "-8".into();
            tb.ts.diff_a = "2026-01-01 00:00:00".into();
            tb.ts.diff_b = "2026-12-31 23:59:59".into();
            tb.ts.tz_zone = 5;
            tb.ts.tz_in = "2026-03-10 09:00".into();
        }
        // 批量页签:两个方向各带一条坏行(看红字与原样保留的输入)
        "toolbox-timestamp-batch" => {
            tb.ts.tab = 1;
            tb.ts.batch_in = "1796309100\nabc\n1796309100000".into();
            tb.ts.batch_date_in = "2026-01-15 08:00:00\nnot a date".into();
        }
        "toolbox-uuid" => {
            tb.uuid.count = "5".into();
            tb.uuid.output = (0..5)
                .map(|_| uuid::Uuid::new_v4().to_string())
                .collect::<Vec<_>>()
                .join("\n");
        }
        "toolbox-json" => {
            tb.json.input = r#"{"name":"数镜","price":128,"tags":["数据库","客户端"],"version":0.15}"#.into();
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&tb.json.input) {
                tb.json.output = serde_json::to_string_pretty(&v).unwrap_or_default();
            }
            tb.json.path_in = "$..price".into();
        }
        "toolbox-hash" => tb.hash.input = "hello 数镜".into(),
        "toolbox-faker" => tb.faker.rows = "8".into(),
        "toolbox-http" => {
            tb.http.method = 1; // POST
            tb.http.url = "https://api.example.com/v1/users".into();
            tb.http.headers = vec![
                ("Authorization".into(), "Bearer demo-token".into()),
                ("X-Trace-Id".into(), "shot-001".into()),
            ];
            tb.http.body_mode = 1;
            tb.http.body = r#"{"name":"张三","role":"admin"}"#.into();
        }
        // curl_in 不填:导入段保持空态,避免和上面的请求要素重复
        "toolbox-sm4" => {
            tb.sm4.key = "0123456789abcdeffedcba9876543210".into();
            tb.sm4.iv = "000102030405060708090a0b0c0d0e0f".into();
            tb.sm4.input = "数镜 SM4 加解密测试".into();
        }
        "toolbox-regex" => {
            tb.regex.pattern = r"(\d{3})-(\d{4})".into();
            tb.regex.text = "联系 138-1234 或 199-5678".into();
            tb.regex.replacement = "[$1 $2]".into();
        }
        "toolbox-cron" => tb.cron.expr = "0 9 * * 1-5".into(),
        // Quartz 6 段:秒级 + 末个工作日
        "toolbox-cron-quartz" => tb.cron.expr = "0 0 12 15W * ?".into(),
        "toolbox-jwt" => {
            tb.jwt.token = toolbox_jwt_sample_for_shot();
            tb.jwt.key = "k".into();
        }
        "toolbox-qr" => {
            tb.qr.input = "https://example.com/query?order=20261129&store=明日科技".into();
        }
        // 现生成一对 2048 位密钥(发布版约百毫秒)
        "toolbox-rsa" => {
            if let Ok(g) = shujing_core::rsa_tool::generate(2048) {
                tb.rsa.private_key = g.private_pem;
                tb.rsa.public_key = g.public_pem;
            }
            tb.rsa.input = "数镜 RSA 加解密测试".into();
        }
        "toolbox-ws" => {
            tb.ws.address = "wss://echo.example.com/ws".into();
            tb.ws.input = "Hello from 数镜".into();
        }
        _ => {}
    }
}

/// 测试入口:直接调用转换纯函数(渲染层每帧算,这里给行为测试用)
#[cfg(test)]
pub fn toolbox_codec_convert_for_test(mode: usize, input: &str) -> String {
    codec_convert(mode, input).unwrap_or_default()
}

#[cfg(test)]
pub fn toolbox_timestamp_for_test(v: i64) -> String {
    shujing_core::ts_tool::local_string(if v > 1_000_000_000_000 { v } else { v * 1000 })
}

#[cfg(test)]
pub fn toolbox_hmac_for_test(algo: usize, key: &str, data: &str, fmt: usize) -> String {
    hmac_out(algo, key, data, fmt)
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

// ---------------------------------------------------------------- 走秒空转帧(内存)

#[cfg(test)]
mod ts_wake_tests {
    use super::*;

    /// 失焦/最小化要冻结走秒:每秒一次的 GPU 提交会把 Metal 驱动池(~90MB)钉在峰值
    #[test]
    fn ts_tick_hidden_flags() {
        let mut vp = egui::ViewportInfo::default();
        assert!(!ts_tick_hidden(&vp), "默认(前台)不冻结");
        vp.focused = Some(false);
        assert!(ts_tick_hidden(&vp), "失焦要冻结");
        vp.focused = Some(true);
        assert!(!ts_tick_hidden(&vp), "聚焦不冻结");
        vp.minimized = Some(true);
        assert!(ts_tick_hidden(&vp), "最小化要冻结");
        vp.minimized = Some(false);
        assert!(!ts_tick_hidden(&vp));
    }

    /// 端到端:失焦帧里 ts_now_bar 不再请求定时重绘,前台帧要请求。
    /// 用裸 egui Context(kittest 不暴露 RawInput 的 viewport/focused 注入口);
    /// repaint_causes 反映上一帧的请求,每种状态连跑 2 帧后断言
    #[test]
    fn ts_now_bar_skips_scheduled_repaint_when_unfocused() {
        let ctx = egui::Context::default();
        let mut t = TsTool::default();
        let mut run_two = |focused: bool| {
            for _ in 0..2 {
                let mut raw = egui::RawInput::default();
                raw.time = Some(1.0);
                raw.viewports.insert(
                    egui::ViewportId::ROOT,
                    egui::ViewportInfo { focused: Some(focused), ..Default::default() },
                );
                let _ = ctx.run(raw, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ts_now_bar(ui, &mut t, 1_700_000_000_000, &mut Vec::new());
                    });
                });
            }
            ctx.repaint_causes().iter().any(|c| c.file.ends_with("toolbox.rs"))
        };
        assert!(!run_two(false), "失焦帧不该请求定时重绘");
        assert!(run_two(true), "前台帧要请求定时重绘(数字走秒)");
        assert!(!run_two(false), "回到失焦后要停止请求");
    }
}

#[cfg(test)]
mod regex_tests {
    use super::*;

    /// 替换串也要进缓存键:此前键漏了 replacement,只改「替换为」时
    /// 替换预览永远停在旧值
    #[test]
    fn refresh_reacts_to_replacement_change() {
        let mut t = RegexTool::default();
        t.pattern = "a+".into();
        t.text = "aaa".into();
        t.replacement = "x".into();
        t.refresh();
        let first = match t.result.as_ref().unwrap() {
            Ok(r) => r.replaced.clone(),
            Err(e) => panic!("应编译成功: {e}"),
        };
        assert_eq!(first, "x");
        // 只改替换串:pattern/text/flags 都没动,refresh 仍要重跑
        t.replacement = "y".into();
        t.refresh();
        let second = match t.result.as_ref().unwrap() {
            Ok(r) => r.replaced.clone(),
            Err(e) => panic!("应编译成功: {e}"),
        };
        assert_eq!(second, "y", "只改替换串也必须更新替换预览");
    }
}
