//! 数镜设计令牌(色板取自 CPUI 的 Zinc 灰阶,Apache-2.0):
//!
//! | 令牌 | 深色 | 浅色 |
//! | --- | --- | --- |
//! | 内容区 bg | `#18181B` | `#FFFFFF` |
//! | 侧栏 panel / 外框 chrome(标签栏/顶栏) | `#1C1C20` | `#F4F4F5` |
//! | surface:输入框/弹层 | `#1F1F23` | `#FFFFFF` |
//! | 网格列头 header | `#232327` | `#EEEEF0` |
//! | 悬停 hover | `#27272A` | `#F4F4F5` |
//! | 斑马纹 stripe | `#1C1C1F` | `#FAFAFA` |
//! | 分隔 border | `#2E2E33` | `#E4E4E7` |
//! | 实描边 [`border_strong()`](fn.border_strong.html)(派生) | `#48484F` | `#BCBCC1` |
//! | 主文字 text | `#F4F4F5` | `#18181B` |
//! | 次文字 text2 | `#A1A1AA` | `#71717A` |
//! | 占位/禁用 muted | `#85858E` | `#8E8E97` |
//! | 强调(主按钮/选中/焦点) | `#3B82F6` | `#2563EB` |
//! | 成功 | `#22C55E` | `#16A34A` |
//! | 警告 | `#F59E0B` | `#D97706` |
//! | 危险 | `#EF4444` | `#DC2626` |
//!
//! 主按钮 = 强调色实心白字(CPUI Primary);次要按钮 = 比悬停再浮起的灰底、无边框
//! (Secondary);提示气泡反色。官方只有"主文字/次文字"两级,这里的 muted 是为占位与
//! 禁用留的第三级。
//!
//! 排版:表名 15 / 连接 14 / 树 14 / 标签 12 / 列头 13 粗 + 类型 10 / 数据格 13 / 辅助 11。
//! 字号用法:结构性文字(列头/树/标签/数据格/辅助说明)用对应 `fs_*()` 槽;
//! 长尾小字(徽章/时间戳/占位提示)直接 `fs_px(9.5~12.5)` 保真,不强行归档
//! (13 档并 7 档会让全站文字肉眼变样,收益不抵回归风险)。
//! 节奏:行高 34、工具条 50、标签栏 51、通用列头 36、数据列头 48、状态栏 36。圆角 6/8。
//!
//! # 皮肤系统:色彩预设(Palette)× 密度(Metrics)
//!
//! 皮肤由两个正交维度组成,用户在设置弹窗切换,持久化在 settings.json
//! (preset / accent / density):
//!
//! - **色彩**:PRESETS 表(9 个,深色继承 DARK_BASE，浅色继承 LIGHT)。
//!   加一个色彩预设 = 写一个 `Palette` 字面量加进 PRESETS;
//! - **度量**:DENSITIES 表(标准 STANDARD / 紧凑 COMPACT)。
//!   加一个密度皮肤 = 写一个 `Metrics` 字面量加进 DENSITIES。
//!
//! 取值一律走函数不写字面量:颜色 `c().字段`(强调色每帧覆盖)、度量
//! `row_h()/radius_ctrl()/fs_aux()…`(统一乘 font_scale)、任意字号
//! `fs_px(n)`、字体 `bold(n)/mono(n)`(内部缩放)。切换密度后需 `apply(ctx)`
//! 重写 egui style;`c()/m()` 每帧取值,即时生效。

use egui::{style::Selection, Color32, FontFamily, FontId, RichText, Stroke, TextStyle};

/// 粗体家族(标题/连接名/表单标签;按钮已改常规字重,CPUI 同款)
pub const BOLD: &str = "bold";
/// 等宽粗体家族(表头等)
pub const MONO_BOLD: &str = "mono-bold";

// ---------------------------------------------------------------- 排版节奏

/// 度量 token 集:字号槽与整体缩放、结构高度、控件高度、圆角、表单与全局间距。
/// 皮肤 = 色彩预设(Palette,PRESETS 表)× 密度(Metrics,本表);字段值是
/// 缩放 1.0 时的基准值,取值函数(fs_aux() 等)与 bold()/mono()/fs_px() 会
/// 统一乘 font_scale——紧凑皮肤只调 font_scale 和高度,不动字号槽。
/// 加一个密度皮肤 = 在 DENSITIES 里加一项;加一个色彩预设 = 在 PRESETS 里加一项。
#[derive(Clone, Copy)]
pub struct Metrics {
    pub font_scale: f32,
    // 字号槽(基准值,经 font_scale 缩放后生效)
    pub fs_table_title: f32,
    pub fs_tab: f32,
    pub fs_header: f32,
    pub fs_type: f32,
    pub fs_data: f32,
    pub fs_aux: f32,
    // 结构高度
    pub tabbar_h: f32,
    pub toolbar_h: f32,
    /// 单行列头(只有列名):结构页的字段/索引表在用。
    /// 注意与 data_header_h 的区别——名字相近,曾把两行列头的结果网格误设成这个值
    pub header_h: f32,
    /// 两行列头(名称 + 类型小字):数据页与结果网格(查询结果 / 执行计划 /
    /// Parquet 预览 / Kafka 消息)共用,二者必须同高。
    /// render_test::result_grid_header_matches_data_page_header 量像素锁住
    pub data_header_h: f32,
    /// 表页内容头(面包屑 + 动作)
    pub content_head_h: f32,
    pub querybar_h: f32,
    /// 数据行高
    pub row_h: f32,
    pub tree_row_h: f32,
    pub footer_h: f32,
    // 控件高度
    pub field_h: f32,
    pub ctrl_h: f32,
    pub chip_h: f32,
    pub mini_h: f32,
    // 圆角
    pub radius_ctrl: f32,
    pub radius_card: f32,
    pub radius_pill: f32,
    pub radius_small: f32,
    // 表单
    pub form_label_w: f32,
    pub form_gap: f32,
    pub form_row_min_w: f32,
    // egui 全局间距(apply 用)
    pub item_gap: egui::Vec2,
    pub button_padding: egui::Vec2,
    pub interact_h: f32,
}

/// 标准工作台密度
pub const STANDARD: Metrics = Metrics {
    font_scale: 1.0,
    fs_table_title: 15.0,
    fs_tab: 13.0,
    fs_header: 13.0,
    fs_type: 11.0,
    fs_data: 13.0,
    fs_aux: 11.0,
    tabbar_h: 51.0,
    toolbar_h: 50.0,
    header_h: 36.0,
    data_header_h: 48.0,
    content_head_h: 34.0,
    querybar_h: 50.0,
    row_h: 34.0,
    tree_row_h: 34.0,
    footer_h: 36.0,
    field_h: 30.0,
    ctrl_h: 26.0,
    chip_h: 22.0,
    mini_h: 18.0,
    radius_ctrl: 6.0,
    radius_card: 8.0,
    radius_pill: 11.0,
    radius_small: 4.0,
    form_label_w: 104.0,
    form_gap: 10.0,
    form_row_min_w: 284.0,
    item_gap: egui::Vec2::new(8.0, 6.0),
    button_padding: egui::Vec2::new(10.0, 5.0),
    interact_h: 26.0,
};

/// 紧凑:结构高度收一档、字号整体 ×0.94、圆角收小(行高 27)
pub const COMPACT: Metrics = Metrics {
    font_scale: 0.94,
    fs_table_title: 15.0,
    fs_tab: 13.0,
    fs_header: 13.0,
    fs_type: 11.0,
    fs_data: 13.0,
    fs_aux: 11.0,
    tabbar_h: 45.0,
    toolbar_h: 42.0,
    header_h: 32.0,
    data_header_h: 44.0,
    content_head_h: 30.0,
    querybar_h: 42.0,
    row_h: 27.0,
    tree_row_h: 30.0,
    footer_h: 30.0,
    field_h: 26.0,
    ctrl_h: 24.0,
    chip_h: 20.0,
    mini_h: 16.0,
    radius_ctrl: 5.0,
    radius_card: 7.0,
    radius_pill: 10.0,
    radius_small: 3.0,
    form_label_w: 96.0,
    form_gap: 8.0,
    form_row_min_w: 264.0,
    item_gap: egui::Vec2::new(6.0, 4.0),
    button_padding: egui::Vec2::new(8.0, 4.0),
    interact_h: 22.0,
};

/// 密度皮肤表(下标即持久化 id;切换后需 theme::apply 重写 egui style)
pub const DENSITIES: [(&str, &str, Metrics); 2] =
    [("Standard", "标准", STANDARD), ("Compact", "紧凑", COMPACT)];

static DENSITY_IDX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 切换密度皮肤(越界钳制;切换后调用方需 theme::apply 重写 egui style)
pub fn set_density(idx: usize) {
    DENSITY_IDX.store(idx.min(DENSITIES.len() - 1), std::sync::atomic::Ordering::Relaxed);
}

pub fn density_idx() -> usize {
    DENSITY_IDX.load(std::sync::atomic::Ordering::Relaxed)
}

/// 当前密度皮肤的度量 token(每帧取,按值返回,与 c() 同风格)
pub fn m() -> Metrics {
    DENSITIES[density_idx()].2
}

/// 度量取值函数:读当前密度并统一乘 font_scale(原同名常量已移入 Metrics)
pub fn fs_table_title() -> f32 { m().fs_table_title * m().font_scale }
pub fn fs_tab() -> f32 { m().fs_tab * m().font_scale }
pub fn fs_header() -> f32 { m().fs_header * m().font_scale }
pub fn fs_type() -> f32 { m().fs_type * m().font_scale }
pub fn fs_data() -> f32 { m().fs_data * m().font_scale }
pub fn fs_aux() -> f32 { m().fs_aux * m().font_scale }
pub fn tabbar_h() -> f32 { m().tabbar_h }
pub fn toolbar_h() -> f32 { m().toolbar_h }
/// 单行列头高度(结构页)。两行列头请用 [`data_header_h`]
pub fn header_h() -> f32 { m().header_h }
pub fn data_header_h() -> f32 { m().data_header_h }
pub fn content_head_h() -> f32 { m().content_head_h }
pub fn querybar_h() -> f32 { m().querybar_h }
pub fn row_h() -> f32 { m().row_h }
pub fn tree_row_h() -> f32 { m().tree_row_h }
pub fn footer_h() -> f32 { m().footer_h }
pub fn field_h() -> f32 { m().field_h }
pub fn ctrl_h() -> f32 { m().ctrl_h }
pub fn chip_h() -> f32 { m().chip_h }
pub fn mini_h() -> f32 { m().mini_h }
pub fn radius_ctrl() -> f32 { m().radius_ctrl }
pub fn radius_card() -> f32 { m().radius_card }
pub fn radius_pill() -> f32 { m().radius_pill }
pub fn radius_small() -> f32 { m().radius_small }
pub fn form_label_w() -> f32 { m().form_label_w }
pub fn form_gap() -> f32 { m().form_gap }
pub fn form_row_min_w() -> f32 { m().form_row_min_w }

/// 任意字号按当前密度缩放(RichText .size(theme::fs_px(n)) 用)
pub fn fs_px(n: f32) -> f32 { n * m().font_scale }

/// 中文字形相对拉丁基线的视觉偏移系数(冬青黑体回退时整体偏高)
pub const CJK_BASELINE_FACTOR: f32 = 0.25;

#[derive(Clone, Copy)]
pub struct Palette {
    // 表面
    pub bg: Color32,
    pub panel: Color32,
    /// 外框色:标签栏/顶部工具栏(比侧栏略浮起一档)
    pub chrome: Color32,
    /// 网格列头底色
    pub header: Color32,
    pub elevated: Color32,
    pub hover: Color32,
    pub border: Color32,
    pub row_line: Color32,
    // 文字
    pub text: Color32,
    pub text2: Color32,
    pub muted: Color32,
    pub cell_text: Color32,
    pub null_text: Color32,
    // 语义
    pub accent: Color32,
    pub green: Color32,
    pub orange: Color32,
    pub red: Color32,
    // 主按钮:强调色实心(CPUI Primary)
    pub primary_bg: Color32,
    pub primary_fg: Color32,
    // 行状态(已按原型透明度预乘到背景)
    pub row_hover: Color32,
    pub active_row: Color32,
    pub selected_row: Color32,
    // 其它
    pub change_bg: Color32,
    pub change_fg: Color32,
    pub dot_off: Color32,
    pub stripe: Color32,
    pub input_bg: Color32,
    pub overlay: Color32,
    pub shadow: Color32,
    pub sql_keyword: Color32,
    pub sql_string: Color32,
    pub sql_number: Color32,
    pub sql_comment: Color32,
}

// 彩色暗色预设保留原有的强调色和文本色。
const DARK_BASE: Palette = Palette {
    bg: Color32::from_rgb(0x17, 0x1a, 0x22),
    panel: Color32::from_rgb(0x13, 0x16, 0x1d),
    chrome: Color32::from_rgb(0x13, 0x16, 0x1d),
    header: Color32::from_rgb(0x1c, 0x20, 0x2a),
    elevated: Color32::from_rgb(0x20, 0x25, 0x30),
    hover: Color32::from_rgb(0x23, 0x29, 0x35),
    border: Color32::from_rgb(0x31, 0x36, 0x43),
    row_line: Color32::from_rgb(0x29, 0x2e, 0x3a),
    text: Color32::from_rgb(0xe6, 0xe9, 0xf1),
    text2: Color32::from_rgb(0xbd, 0xc5, 0xd6),
    muted: Color32::from_rgb(0x96, 0x9f, 0xb4),
    cell_text: Color32::from_rgb(0xe6, 0xe9, 0xf1),
    null_text: Color32::from_rgb(0x89, 0x94, 0xaa),
    accent: Color32::from_rgb(0xaf, 0xb6, 0xff),
    orange: Color32::from_rgb(0xff, 0xa9, 0x52),
    green: Color32::from_rgb(0x4e, 0xce, 0xa5),
    red: Color32::from_rgb(0xff, 0x83, 0x8b),
    primary_bg: Color32::from_rgb(0x56, 0x5c, 0xdf),
    primary_fg: Color32::WHITE,
    row_hover: Color32::from_rgba_premultiplied(14, 14, 14, 14),
    active_row: Color32::from_rgb(0x2c, 0x34, 0x56),
    selected_row: Color32::from_rgb(0x26, 0x2e, 0x47),
    change_bg: Color32::from_rgb(0x39, 0x2e, 0x20),
    change_fg: Color32::from_rgb(0xff, 0xb8, 0x59),
    dot_off: Color32::from_rgb(0x80, 0x8b, 0xa2),
    stripe: Color32::from_rgb(0x17, 0x1a, 0x22),
    input_bg: Color32::from_rgb(0x20, 0x25, 0x30),
    overlay: Color32::from_black_alpha(153),
    shadow: Color32::from_black_alpha(180),
    sql_keyword: Color32::from_rgb(0xa7, 0xa7, 0xff),
    sql_string: Color32::from_rgb(0x68, 0xd4, 0xb1),
    sql_number: Color32::from_rgb(0xf4, 0xb4, 0x7b),
    sql_comment: Color32::from_rgb(0x93, 0x9e, 0xb4),
};

/// 石墨灰。中性的工作区只在选中、焦点和主操作上使用蓝色。
pub const DARK: Palette = Palette {
    bg: Color32::from_rgb(0x1c, 0x1d, 0x1f),
    panel: Color32::from_rgb(0x17, 0x18, 0x1a),
    chrome: Color32::from_rgb(0x17, 0x18, 0x1a),
    header: Color32::from_rgb(0x22, 0x23, 0x25),
    elevated: Color32::from_rgb(0x28, 0x29, 0x2c),
    hover: Color32::from_rgb(0x2c, 0x2d, 0x30),
    border: Color32::from_rgb(0x34, 0x35, 0x38),
    row_line: Color32::from_rgb(0x26, 0x27, 0x29),
    text: Color32::from_rgb(0xe8, 0xe9, 0xeb),
    text2: Color32::from_rgb(0xbf, 0xc1, 0xc5),
    muted: Color32::from_rgb(0x98, 0x9b, 0xa2),
    cell_text: Color32::from_rgb(0xdc, 0xdd, 0xdf),
    null_text: Color32::from_rgb(0x92, 0x95, 0x9c),
    accent: Color32::from_rgb(0x92, 0xbb, 0xeb),
    primary_bg: Color32::from_rgb(0x36, 0x5e, 0x89),
    active_row: Color32::from_rgb(0x29, 0x36, 0x45),
    selected_row: Color32::from_rgb(0x2b, 0x2e, 0x32),
    dot_off: Color32::from_rgb(0x72, 0x75, 0x7a),
    stripe: Color32::from_rgb(0x1d, 0x1e, 0x20),
    input_bg: Color32::from_rgb(0x24, 0x25, 0x28),
    green: Color32::from_rgb(0x6e, 0xb8, 0xa1),
    orange: Color32::from_rgb(0xe0, 0xa3, 0x65),
    red: Color32::from_rgb(0xef, 0x8a, 0x87),
    sql_keyword: Color32::from_rgb(0x96, 0xbc, 0xee),
    sql_string: Color32::from_rgb(0x84, 0xc6, 0xac),
    sql_number: Color32::from_rgb(0xe2, 0xad, 0x7e),
    sql_comment: Color32::from_rgb(0x91, 0x96, 0x9f),
    ..DARK_BASE
};

pub const LIGHT: Palette = Palette {
    bg: Color32::from_rgb(0xff, 0xff, 0xff),
    panel: Color32::from_rgb(0xf5, 0xf6, 0xfa),
    chrome: Color32::from_rgb(0xf5, 0xf6, 0xfa),
    header: Color32::from_rgb(0xf7, 0xf8, 0xfb),
    elevated: Color32::from_rgb(0xff, 0xff, 0xff),
    hover: Color32::from_rgb(0xec, 0xef, 0xf6),
    border: Color32::from_rgb(0xdf, 0xe3, 0xed),
    row_line: Color32::from_rgb(0xe9, 0xec, 0xf3),
    text: Color32::from_rgb(0x20, 0x25, 0x34),
    text2: Color32::from_rgb(0x46, 0x4f, 0x64),
    muted: Color32::from_rgb(0x64, 0x70, 0x87),
    cell_text: Color32::from_rgb(0x20, 0x25, 0x34),
    null_text: Color32::from_rgb(0x7b, 0x85, 0x9a),
    accent: Color32::from_rgb(0x41, 0x49, 0xce),
    orange: Color32::from_rgb(0xbc, 0x74, 0x1f),
    green: Color32::from_rgb(0x15, 0x86, 0x67),
    red: Color32::from_rgb(0xbd, 0x53, 0x58),
    primary_bg: Color32::from_rgb(0x50, 0x56, 0xdc),
    primary_fg: Color32::WHITE,
    row_hover: Color32::from_rgba_premultiplied(0, 0, 0, 9),
    active_row: Color32::from_rgb(0xe2, 0xe8, 0xff),
    selected_row: Color32::from_rgb(0xf0, 0xf2, 0xf4),
    change_bg: Color32::from_rgb(0xff, 0xf6, 0xe2),
    change_fg: Color32::from_rgb(0x98, 0x59, 0x05),
    dot_off: Color32::from_rgb(0x97, 0xa2, 0xb5),
    stripe: Color32::from_rgb(0xff, 0xff, 0xff),
    input_bg: Color32::from_rgb(0xff, 0xff, 0xff),
    overlay: Color32::from_black_alpha(82),
    shadow: Color32::from_black_alpha(45),
    sql_keyword: Color32::from_rgb(0x51, 0x56, 0xd6),
    sql_string: Color32::from_rgb(0x08, 0x7f, 0x65),
    sql_number: Color32::from_rgb(0xae, 0x62, 0x14),
    sql_comment: Color32::from_rgb(0x70, 0x7e, 0x98),
};

/// 主题预设:每个 = 明暗基调 + 表面配色(文字/语义色随基底派生)。
/// 0/1 是历史默认(石墨灰/雾白);☀/☾ 手动切换在两个基调的默认预设间往返
pub struct ThemePreset {
    pub name_en: &'static str,
    pub name_zh: &'static str,
    pub dark: bool,
    pub palette: Palette,
}

const AMOLED: Palette = Palette {
    bg: Color32::from_rgb(0x00, 0x00, 0x00),
    panel: Color32::from_rgb(0x0b, 0x0d, 0x10),
    chrome: Color32::from_rgb(0x11, 0x11, 0x13),
    header: Color32::from_rgb(0x1a, 0x1a, 0x1c),
    elevated: Color32::from_rgb(0x15, 0x17, 0x1b),
    hover: Color32::from_rgb(0x1b, 0x1e, 0x23),
    border: Color32::from_rgb(0x20, 0x24, 0x29),
    row_line: Color32::from_rgb(0x0e, 0x10, 0x13),
    stripe: Color32::from_rgb(0x05, 0x06, 0x08),
    input_bg: Color32::from_rgb(0x0b, 0x0d, 0x10),
    active_row: Color32::from_rgb(0x0e, 0x1a, 0x2a),
    selected_row: Color32::from_rgb(0x0c, 0x14, 0x20),
    change_bg: Color32::from_rgb(0x06, 0x1a, 0x10),
    ..DARK_BASE
};

const JADE: Palette = Palette {
    bg: Color32::from_rgb(0x0a, 0x0f, 0x0c),
    panel: Color32::from_rgb(0x12, 0x1a, 0x15),
    chrome: Color32::from_rgb(0x15, 0x20, 0x1a),
    header: Color32::from_rgb(0x1c, 0x28, 0x21),
    elevated: Color32::from_rgb(0x1a, 0x24, 0x1d),
    hover: Color32::from_rgb(0x20, 0x2c, 0x25),
    border: Color32::from_rgb(0x25, 0x30, 0x28),
    row_line: Color32::from_rgb(0x0f, 0x17, 0x12),
    stripe: Color32::from_rgb(0x0c, 0x12, 0x0e),
    active_row: Color32::from_rgb(0x12, 0x27, 0x1b),
    selected_row: Color32::from_rgb(0x0f, 0x1f, 0x16),
    change_bg: Color32::from_rgb(0x0f, 0x24, 0x18),
    ..DARK_BASE
};

const OCEAN: Palette = Palette {
    bg: Color32::from_rgb(0x0a, 0x0e, 0x14),
    panel: Color32::from_rgb(0x10, 0x17, 0x20),
    chrome: Color32::from_rgb(0x13, 0x1b, 0x26),
    header: Color32::from_rgb(0x1a, 0x24, 0x30),
    elevated: Color32::from_rgb(0x18, 0x22, 0x2e),
    hover: Color32::from_rgb(0x1e, 0x2a, 0x37),
    border: Color32::from_rgb(0x23, 0x2f, 0x3c),
    row_line: Color32::from_rgb(0x0f, 0x15, 0x1d),
    stripe: Color32::from_rgb(0x0c, 0x11, 0x18),
    active_row: Color32::from_rgb(0x0e, 0x21, 0x30),
    selected_row: Color32::from_rgb(0x0c, 0x1a, 0x27),
    ..DARK_BASE
};

const WINE: Palette = Palette {
    bg: Color32::from_rgb(0x0f, 0x0b, 0x10),
    panel: Color32::from_rgb(0x17, 0x12, 0x1b),
    chrome: Color32::from_rgb(0x1a, 0x15, 0x20),
    header: Color32::from_rgb(0x22, 0x1b, 0x2b),
    elevated: Color32::from_rgb(0x1f, 0x19, 0x26),
    hover: Color32::from_rgb(0x26, 0x1f, 0x2e),
    border: Color32::from_rgb(0x2b, 0x23, 0x34),
    row_line: Color32::from_rgb(0x14, 0x0f, 0x18),
    stripe: Color32::from_rgb(0x0e, 0x0a, 0x12),
    active_row: Color32::from_rgb(0x22, 0x15, 0x30),
    selected_row: Color32::from_rgb(0x1a, 0x11, 0x23),
    ..DARK_BASE
};

const WARM_SAND: Palette = Palette {
    bg: Color32::from_rgb(0xf6, 0xf3, 0xee),
    panel: Color32::from_rgb(0xff, 0xff, 0xff),
    chrome: Color32::from_rgb(0xf2, 0xee, 0xe8),
    header: Color32::from_rgb(0xef, 0xe9, 0xe0),
    elevated: Color32::from_rgb(0xef, 0xe9, 0xe0),
    hover: Color32::from_rgb(0xe7, 0xe0, 0xd5),
    border: Color32::from_rgb(0xde, 0xd6, 0xc9),
    row_line: Color32::from_rgb(0xec, 0xe6, 0xdc),
    stripe: Color32::from_rgb(0xf1, 0xec, 0xe4),
    input_bg: Color32::from_rgb(0xff, 0xff, 0xff),
    active_row: Color32::from_rgb(0xf2, 0xe7, 0xd6),
    selected_row: Color32::from_rgb(0xf7, 0xef, 0xe3),
    ..LIGHT
};

const ROSE_GRAY: Palette = Palette {
    bg: Color32::from_rgb(0xf3, 0xf2, 0xf5),
    panel: Color32::from_rgb(0xff, 0xff, 0xff),
    chrome: Color32::from_rgb(0xef, 0xee, 0xf1),
    header: Color32::from_rgb(0xea, 0xe9, 0xed),
    elevated: Color32::from_rgb(0xe9, 0xe8, 0xee),
    hover: Color32::from_rgb(0xe0, 0xdf, 0xe6),
    border: Color32::from_rgb(0xd8, 0xd6, 0xe0),
    row_line: Color32::from_rgb(0xe6, 0xe5, 0xec),
    stripe: Color32::from_rgb(0xef, 0xed, 0xf3),
    active_row: Color32::from_rgb(0xe6, 0xe0, 0xf5),
    selected_row: Color32::from_rgb(0xef, 0xea, 0xf7),
    ..LIGHT
};

const MINT: Palette = Palette {
    bg: Color32::from_rgb(0xf0, 0xf5, 0xf3),
    panel: Color32::from_rgb(0xff, 0xff, 0xff),
    chrome: Color32::from_rgb(0xec, 0xf2, 0xef),
    header: Color32::from_rgb(0xe5, 0xee, 0xea),
    elevated: Color32::from_rgb(0xe2, 0xec, 0xe8),
    hover: Color32::from_rgb(0xd8, 0xe5, 0xe0),
    border: Color32::from_rgb(0xcd, 0xdb, 0xd6),
    row_line: Color32::from_rgb(0xe1, 0xeb, 0xe7),
    stripe: Color32::from_rgb(0xea, 0xf2, 0xef),
    active_row: Color32::from_rgb(0xd8, 0xec, 0xdf),
    selected_row: Color32::from_rgb(0xe6, 0xf3, 0xea),
    ..LIGHT
};

/// 主题预设表(index 即持久化 id;0=石墨灰深 1=雾白浅 为历史默认)
pub const PRESETS: [ThemePreset; 9] = [
    ThemePreset { name_en: "Graphite", name_zh: "石墨灰", dark: true, palette: DARK },
    ThemePreset { name_en: "Fog White", name_zh: "雾白", dark: false, palette: LIGHT },
    ThemePreset { name_en: "AMOLED Black", name_zh: "纯黑", dark: true, palette: AMOLED },
    ThemePreset { name_en: "Jade", name_zh: "墨玉", dark: true, palette: JADE },
    ThemePreset { name_en: "Deep Ocean", name_zh: "深海", dark: true, palette: OCEAN },
    ThemePreset { name_en: "Wine", name_zh: "绛紫", dark: true, palette: WINE },
    ThemePreset { name_en: "Warm Sand", name_zh: "暖沙", dark: false, palette: WARM_SAND },
    ThemePreset { name_en: "Rose Gray", name_zh: "玫瑰灰", dark: false, palette: ROSE_GRAY },
    ThemePreset { name_en: "Mint", name_zh: "薄荷", dark: false, palette: MINT },
];

static PRESET_IDX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static ACCENT_IDX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 强调色板(与 dbclient 外观设置一致;index 0 = 默认)
pub const ACCENTS: &[&str] = &["Indigo", "Violet", "Cyan", "Emerald", "Amber", "Rose"];
const ACCENT_DARK: [Color32; 6] = [
    DARK.accent,
    Color32::from_rgb(0xA7, 0x8B, 0xFA),
    Color32::from_rgb(0x4D, 0xD0, 0xE1),
    Color32::from_rgb(0x4E, 0xC9, 0x8A),
    Color32::from_rgb(0xEE, 0xC1, 0x7E),
    Color32::from_rgb(0xF2, 0x77, 0x8C),
];
const ACCENT_LIGHT: [Color32; 6] = [
    LIGHT.accent,
    Color32::from_rgb(0x7C, 0x5C, 0xE0),
    Color32::from_rgb(0x08, 0x91, 0xB2),
    Color32::from_rgb(0x16, 0x80, 0x3F),
    Color32::from_rgb(0xB4, 0x5A, 0x09),
    Color32::from_rgb(0xD8, 0x3B, 0x54),
];

/// 切换预设(index 越界取模保护);持久化 id 即 PRESETS 下标
pub fn set_preset(i: usize) {
    PRESET_IDX.store(i.min(PRESETS.len() - 1), std::sync::atomic::Ordering::Relaxed);
}

pub fn preset_idx() -> usize {
    PRESET_IDX.load(std::sync::atomic::Ordering::Relaxed)
}

/// ☀/☾ 语义的明暗切换:目标基调与其当前预设不符时,切到该基调的默认预设
/// (0=石墨灰深 / 1=雾白浅)。预设不换基调时是 no-op
pub fn set_dark(dark: bool) {
    let cur = PRESETS[preset_idx()].dark;
    if cur != dark {
        set_preset(if dark { 0 } else { 1 });
    }
}

/// 石墨灰下隐藏静止控件的多余描边，其它预设保留原有外观。
pub fn is_graphite() -> bool {
    preset_idx() == 0
}

pub fn is_dark() -> bool {
    PRESETS[preset_idx()].dark
}

pub fn accent_color_dark(i: usize) -> Color32 {
    ACCENT_DARK[i.min(ACCENT_DARK.len() - 1)]
}

pub fn accent_color_light(i: usize) -> Color32 {
    ACCENT_LIGHT[i.min(ACCENT_LIGHT.len() - 1)]
}

pub fn set_accent(idx: usize) {
    ACCENT_IDX.store(
        idx.min(ACCENTS.len() - 1),
        std::sync::atomic::Ordering::Relaxed,
    );
}

pub fn accent_idx() -> usize {
    ACCENT_IDX.load(std::sync::atomic::Ordering::Relaxed)
}

/// 当前调色板(即时模式每帧读取,切换即时生效;按值返回以支持强调色替换)
pub fn c() -> Palette {
    let mut pal = PRESETS[preset_idx()].palette;
    let idx = ACCENT_IDX.load(std::sync::atomic::Ordering::Relaxed);
    if idx > 0 {
        pal.accent = if is_dark() {
            ACCENT_DARK[idx.min(ACCENT_DARK.len() - 1)]
        } else {
            ACCENT_LIGHT[idx.min(ACCENT_LIGHT.len() - 1)]
        };
    }
    pal
}

/// 语义色淡底(徽章/选中);保持与原型一致的 16~20% 透明度
pub fn tint(color: Color32, alpha: u8) -> Color32 {
    // 按 sRGB 预乘(与调色板常量一致):egui 的线性混合下不会把 16% 淡底放大成高饱和色
    let a = alpha as u16;
    let scale = |v: u8| ((v as u16 * a) / 255) as u8;
    Color32::from_rgba_premultiplied(scale(color.r()), scale(color.g()), scale(color.b()), alpha)
}

// ---------------------------------------------------------------- 派生色(随预设走,不进调色板常量)

/// 比分隔线更实的描边:描边按钮/复选框/下拉箭头用(CPUI border_strong)。
/// = 分隔线色掺 20% 主文字,深浅两套和官方值(Zinc 46464E / C4C4CC)都在 2 档以内;
/// 墨玉/深海这类带色相的预设跟着自己的分隔线走,不会冒出一圈中性灰
pub fn border_strong() -> Color32 {
    let p = c();
    mix(p.border, p.text, 0.2)
}

/// 次要按钮底色(CPUI secondary):比悬停色再浮起一点——深色掺 7% 白,浅色掺 4.5% 黑
pub fn secondary_bg() -> Color32 {
    let p = c();
    if is_dark() {
        mix(p.hover, Color32::WHITE, 0.07)
    } else {
        mix(p.hover, Color32::BLACK, 0.045)
    }
}

/// 聚焦外圈(CPUI ring):强调色 40% 透明(浅色 28%),贴在输入框外侧一圈
pub fn ring_color() -> Color32 {
    tint(c().accent, if is_dark() { 102 } else { 71 })
}

/// 提示气泡反色(CPUI tooltip):底取主文字色、字取底色——深色主题里是浅底深字
pub fn tooltip_bg() -> Color32 {
    c().text
}

/// 提示气泡文字色,见 [`tooltip_bg`]
pub fn tooltip_fg() -> Color32 {
    c().bg
}

/// 悬停提示气泡(CPUI 反色:底=文字色,字=底色,无边框)。
/// egui 0.31 的 tooltip 与弹层共用 `Frame::popup`,没有独立样式入口,所以闭包里
/// 把弹层自带的底色描边盖掉再画反色底。trait 方法名不能与固有方法 `on_hover_text`
/// 同名(同名会被固有方法盖住),故叫 `tip`:
/// `resp.tip("说明文字")`
pub trait RespTip {
    fn tip(self, text: impl Into<String>) -> egui::Response;
}

impl RespTip for egui::Response {
    fn tip(self, text: impl Into<String>) -> egui::Response {
        self.on_hover_ui(|ui| {
            let margin = ui.style().spacing.menu_margin.left.max(1) as f32;
            let frame = ui.max_rect().expand(margin);
            ui.painter()
                .rect_filled(frame, ui.style().visuals.menu_corner_radius, tooltip_bg());
            ui.add(
                egui::Label::new(RichText::new(text.into()).color(tooltip_fg()).size(fs_px(12.0)))
                    .wrap(),
            );
        })
    }
}

// ---------------------------------------------------------------- 列类型分类着色

/// 列类型类别:列头的类型小字按类别着色(DBX 同款九类)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TypeKind {
    Integer,
    Numeric,
    String,
    Bool,
    Temporal,
    /// 半结构化:JSON/XML/数组/几何…
    Structured,
    /// 标识符:UUID
    Identifier,
    Binary,
    Other,
}

/// 把驱动上报的列类型(可带参数或修饰,如 `varchar(128)`、`int unsigned`、
/// `timestamp with time zone`)归入类别:取首个字母数字词(自然去掉长度/精度括号),
/// 再按关键字匹配。只是换个包装的类型(ClickHouse 的 `Nullable(String)`、
/// `LowCardinality(Int32)`)按里面那个归类
pub fn classify_type(ty: &str) -> TypeKind {
    let mut t = ty.trim();
    loop {
        let head: String = t
            .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(head.as_str(), "nullable" | "lowcardinality") {
            if let Some(open) = t.find('(') {
                if let Some(inner) = t[open + 1..].strip_suffix(')') {
                    t = inner.trim();
                    continue;
                }
            }
        }
        // Decimal 在各库位数后缀不一(decimal / decimal128 / decimal(18, 2)),按前缀认
        if head.starts_with("decimal") {
            return TypeKind::Numeric;
        }
        return match head.as_str() {
            "int" | "integer" | "tinyint" | "smallint" | "mediumint" | "bigint" | "int2" | "int4"
            | "int8" | "int16" | "int32" | "int64" | "int128" | "uint" | "uint8" | "uint16"
            | "uint32" | "uint64" | "uint128" | "uint256" | "ushort" | "usmallint" | "ubigint"
            | "ulong" | "uinteger" | "serial" | "bigserial" | "smallserial" | "identity" => {
                TypeKind::Integer
            }
            "bool" | "boolean" | "logical" => TypeKind::Bool,
            "numeric" | "dec" | "number" | "float" | "float4" | "float8" | "float32"
            | "float64" | "double" | "real" | "money" | "smallmoney" => TypeKind::Numeric,
            "date" | "date32" | "datetime" | "datetime2" | "datetime64" | "timestamp"
            | "timestamptz" | "datetimetz" | "time" | "timetz" | "year" | "interval"
            | "smalldatetime" | "datetimeoffset" => TypeKind::Temporal,
            "char" | "varchar" | "nchar" | "nvarchar" | "text" | "tinytext" | "mediumtext"
            | "longtext" | "long" | "clob" | "nclob" | "ntext" | "string" | "fixedstring"
            | "character" | "varchar2" | "nvarchar2" | "memo" => TypeKind::String,
            "json" | "jsonb" | "object" | "variant" | "xml" | "array" | "hstore" | "struct"
            | "map" | "nested" | "tuple" | "set" | "enum" | "enum8" | "enum16" | "sql_variant"
            | "aggregatefunction" | "simpleaggregatefunction" | "geometry" | "geography"
            | "point" | "linestring" | "polygon" => TypeKind::Structured,
            "uuid" | "uniqueidentifier" | "inet" | "ipv4" | "ipv6" | "cidr" | "macaddr" | "oid"
            | "rowid" | "xid" => TypeKind::Identifier,
            "binary" | "varbinary" | "blob" | "bytea" | "image" | "bit" | "raw" | "longblob"
            | "mediumblob" | "tinyblob" | "bytes" | "byte" | "varbyte" => TypeKind::Binary,
            _ => TypeKind::Other,
        };
    }
}

/// 类别对应的类型小字颜色(DBX 明暗两套色板:浅色深而饱和,深色主题换亮阶)
pub fn type_color(kind: TypeKind) -> Color32 {
    let pairs: [(TypeKind, (u8, u8, u8), (u8, u8, u8)); 8] = [
        (TypeKind::Integer, (0x1d, 0x4e, 0xd8), (0x93, 0xc5, 0xfd)),
        (TypeKind::Numeric, (0x0e, 0x74, 0x90), (0x67, 0xe8, 0xf9)),
        (TypeKind::String, (0x16, 0x65, 0x34), (0x86, 0xef, 0xac)),
        (TypeKind::Bool, (0xc2, 0x41, 0x0c), (0xfd, 0xba, 0x74)),
        (TypeKind::Temporal, (0x7e, 0x22, 0xce), (0xd8, 0xb4, 0xfe)),
        (TypeKind::Structured, (0xbe, 0x18, 0x5d), (0xf9, 0xa8, 0xd4)),
        (TypeKind::Identifier, (0x92, 0x40, 0x0e), (0xfc, 0xd3, 0x4d)),
        (TypeKind::Binary, (0xb9, 0x1c, 0x1c), (0xfc, 0xa5, 0xa5)),
    ];
    for (k, light, dark) in pairs {
        if k == kind {
            let (r, g, b) = if is_dark() { dark } else { light };
            return Color32::from_rgb(r, g, b);
        }
    }
    c().text2
}

/// 查询栏 WHERE 芯片文字(DBX 蓝)
pub fn where_color() -> Color32 {
    if is_dark() {
        Color32::from_rgb(0x60, 0xa5, 0xfa)
    } else {
        Color32::from_rgb(0x25, 0x63, 0xeb)
    }
}

/// 查询栏 ORDER BY 芯片文字(DBX 橙)
pub fn order_color() -> Color32 {
    if is_dark() {
        Color32::from_rgb(0xfb, 0x92, 0x3c)
    } else {
        Color32::from_rgb(0xea, 0x58, 0x0c)
    }
}

/// 激活标签的薄荷绿淡底(DBX:青绿 16~24% 叠在外框色上,这里直接取叠加后的实色)
pub fn tab_active_bg() -> Color32 {
    if is_dark() {
        Color32::from_rgb(0x20, 0x48, 0x42)
    } else {
        Color32::from_rgb(0xd5, 0xed, 0xe8)
    }
}

/// 主键钥匙图标(DBX 橙)
pub fn pk_key_color() -> Color32 {
    if is_dark() {
        Color32::from_rgb(0xfb, 0x92, 0x3c)
    } else {
        Color32::from_rgb(0xf0, 0x84, 0x25)
    }
}

/// sRGB 线性混合:t=0 取 a,t=1 取 b(标签描边 = 文字色按比例掺进边框色)
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

// ---------------------------------------------------------------- 字体

pub fn bold(size: f32) -> FontId {
    FontId::new(size * m().font_scale, FontFamily::Name(BOLD.into()))
}


pub fn mono(size: f32) -> FontId {
    FontId::monospace(size * m().font_scale)
}

/// 粗体标签(原型里的标题/连接名/按钮)
pub fn strong(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(bold(size))
}

/// 兜底字体安装:把库用到的 "bold"/"mono-bold" 族绑到 egui 内置字体。
/// 宿主应用通常安装自己的字体(中文/等宽)并覆盖之;不装也能先跑起来
/// (没装时 strong/bold 会 panic:FontFamily::Name("bold") is not bound)
pub fn install_fallback_fonts(ctx: &egui::Context) {
    let mut fd = egui::FontDefinitions::default();
    let prop = fd
        .families
        .get(&egui::FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mono = fd
        .families
        .get(&egui::FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();
    fd.families.insert(egui::FontFamily::Name(BOLD.into()), prop);
    fd.families
        .insert(egui::FontFamily::Name(MONO_BOLD.into()), mono);
    ctx.set_fonts(fd);
}

/// 每个窗口单独记录已安装的样式。只有换肤、切密度或 egui 替换样式后才重建。
/// 弱引用不会让旧 Style 常驻，也能识别系统主题切换时 egui 选中的另一份 Style。
pub fn apply_if_needed(ctx: &egui::Context) {
    use std::sync::{Arc, Weak};
    type Installed = ((usize, usize, usize), Weak<egui::Style>);
    let id = egui::Id::new("ui-kit-installed-style");
    let key = (preset_idx(), accent_idx(), density_idx());
    let style = ctx.style();
    let installed = ctx.data(|data| data.get_temp::<Installed>(id));
    if installed.is_some_and(|(old, style_ref)| {
        old == key && style_ref.ptr_eq(&Arc::downgrade(&style))
    }) {
        return;
    }
    apply(ctx);
    let installed = (key, Arc::downgrade(&ctx.style()));
    ctx.data_mut(|data| data.insert_temp(id, installed));
}

pub fn apply(ctx: &egui::Context) {
    // 点击位移容忍:egui 默认 6 逻辑px,点按带轻微滑动(触控板/魔术鼠标很常见)
    // 就被判 drag、release 不算 click → 全应用"点了没反应"。
    // 20px 覆盖手抖;不影响拖拽排序(阈值 48px)与拖选(用 primary_pressed/down)
    // 手抖容忍:位移>20px 才不算点击;按住 3s 内释放仍算点击(默认 0.8s 对
    // 慢点击/犹豫点击太苛刻,点 tab"没反应"的另一根源)
    ctx.options_mut(|o| {
        o.input_options.max_click_dist = 20.0;
        o.input_options.max_click_duration = 3.0;
    });
    let p = c();
    let mut style = (*ctx.style()).clone();
    let v = &mut style.visuals;
    v.dark_mode = is_dark();
    v.panel_fill = p.bg;
    v.faint_bg_color = p.stripe;
    v.extreme_bg_color = p.input_bg;
    v.window_fill = p.elevated;
    v.override_text_color = Some(p.text);
    v.window_stroke = Stroke::new(1.0, p.border);
    v.hyperlink_color = p.accent;
    v.warn_fg_color = Color32::from_rgb(0xff, 0xd6, 0x0a);
    v.error_fg_color = p.red;
    // 文本选区 = 强调色 38%(浅色 22%)透明
    v.selection = Selection {
        bg_fill: tint(p.accent, if is_dark() { 97 } else { 56 }),
        stroke: Stroke::NONE,
    };
    v.window_corner_radius = egui::CornerRadius::same(radius_card() as u8);
    v.menu_corner_radius = egui::CornerRadius::same(radius_ctrl() as u8);
    v.window_shadow = egui::epaint::Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: p.shadow,
    };
    v.popup_shadow = egui::epaint::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: p.shadow,
    };

    let m = m();
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.panel;
    w.noninteractive.weak_bg_fill = p.panel;
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text2);
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.corner_radius = egui::CornerRadius::same(radius_ctrl() as u8);
    w.inactive.bg_fill = Color32::TRANSPARENT;
    w.inactive.weak_bg_fill = Color32::TRANSPARENT;
    w.inactive.fg_stroke = Stroke::new(1.0, p.text2);
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.corner_radius = egui::CornerRadius::same(radius_ctrl() as u8);
    w.hovered.bg_fill = p.hover;
    w.hovered.weak_bg_fill = p.hover;
    w.hovered.fg_stroke = Stroke::new(1.0, p.text);
    w.hovered.bg_stroke = Stroke::NONE;
    w.hovered.corner_radius = egui::CornerRadius::same(radius_ctrl() as u8);
    // CPUI 按下态 = 向悬停色再暗一点,不用强调色底
    w.active.bg_fill = p.hover;
    w.active.weak_bg_fill = p.hover;
    w.active.fg_stroke = Stroke::new(1.0, p.text);
    w.active.bg_stroke = Stroke::NONE;
    w.active.corner_radius = egui::CornerRadius::same(radius_ctrl() as u8);
    w.open.bg_fill = p.elevated;
    w.open.weak_bg_fill = p.elevated;
    w.open.fg_stroke = Stroke::new(1.0, p.text);
    w.open.bg_stroke = Stroke::new(1.0, p.border);
    w.open.corner_radius = egui::CornerRadius::same(radius_ctrl() as u8);

    style.spacing.item_spacing = m.item_gap;
    style.spacing.button_padding = m.button_padding;
    style.spacing.menu_margin = egui::Margin::same(4);
    style.spacing.interact_size.y = m.interact_h;
    style.spacing.scroll = thin_scroll(&p);
    style.spacing.text_edit_width = 220.0;

    style.text_styles = [
        (TextStyle::Heading, bold(15.0)),
        (TextStyle::Body, FontId::proportional(fs_px(13.0))),
        (TextStyle::Button, FontId::proportional(fs_px(13.0))),
        (TextStyle::Small, FontId::proportional(fs_px(11.0))),
        (TextStyle::Monospace, mono(12.0)),
    ]
    .into();

    ctx.set_style(style);
}

fn thin_scroll(p: &Palette) -> egui::style::ScrollStyle {
    let mut s = egui::style::ScrollStyle::thin();
    s.floating = true;
    s.bar_width = 8.0;
    // CPUI 滚动条:文字色、6px 覆盖式,静止低透明可见,悬停加深
    s.floating_width = 6.0;
    s.handle_min_length = 24.0;
    s.bar_inner_margin = 3.0;
    s.bar_outer_margin = 0.0;
    s.floating_allocated_width = 0.0;
    s.foreground_color = true;
    s.dormant_handle_opacity = 0.28;
    s.dormant_background_opacity = 0.0;
    s.active_handle_opacity = 0.5;
    s.active_background_opacity = 0.12;
    s.interact_handle_opacity = 0.5;
    s.interact_background_opacity = 0.12;
    let _ = p;
    s
}

// ---------------------------------------------------------------- 发丝线

/// 发丝分隔线:画在当前 ui 底边,横向铺满
pub fn hairline_bottom(ui: &egui::Ui) {
    let r = ui.max_rect();
    ui.painter().line_segment(
        [
            egui::pos2(r.left(), r.bottom() - 0.5),
            egui::pos2(r.right(), r.bottom() - 0.5),
        ],
        Stroke::new(1.0, c().border),
    );
}

/// 发丝分隔线:画在当前光标处(弹窗标题/底栏用;避免 max_rect 被拉伸时跑位)
pub fn hairline_at_cursor(ui: &egui::Ui) {
    let r = ui.max_rect();
    let y = ui.cursor().top() - 0.5;
    ui.painter().line_segment(
        [egui::pos2(r.left(), y), egui::pos2(r.right(), y)],
        Stroke::new(1.0, c().border),
    );
}

/// 发丝分隔线:画在当前 ui 顶边
pub fn hairline_top(ui: &egui::Ui) {
    let r = ui.max_rect();
    ui.painter().line_segment(
        [
            egui::pos2(r.left(), r.top() + 0.5),
            egui::pos2(r.right(), r.top() + 0.5),
        ],
        Stroke::new(1.0, c().border),
    );
}

// ---------------------------------------------------------------- 按钮

#[derive(Clone, Copy, PartialEq)]
pub enum BtnKind {
    /// 强调色实心(主操作:运行/保存;与选中、激活标签同一强调色)
    Primary,
    /// 系统绿填充(保存)
    Success,
    /// 系统红填充(危险操作)
    Danger,
    /// 次要操作(CPUI Secondary:灰底无边框,如"刷新")
    Secondary,
    /// 轮廓按钮(CPUI Outline:透明底 + border_strong 描边),与 Secondary 同级,
    /// 灰底按钮成排时用它错开层次(复制 / 随机 / 添加)
    Outline,
    /// 幽灵按钮(CPUI Ghost:透明底无边框,次文字色),行内第三优先级的动作
    /// (块标题右侧的"复制"/"拿去解密");悬停才垫底
    Ghost,
}

impl BtnKind {
    /// (底色, 字色, 描边色)。CPUI 按钮:Primary/Secondary 无边框,
    /// Outline 一道 border_strong,Ghost 透明无边框
    fn colors(self) -> (Color32, Color32, Option<Color32>) {
        let p = c();
        match self {
            BtnKind::Primary => (p.primary_bg, p.primary_fg, None),
            BtnKind::Success => {
                if is_dark() {
                    (p.green, Color32::from_rgb(0x04, 0x1f, 0x14), None)
                } else {
                    (p.green, Color32::WHITE, None)
                }
            }
            BtnKind::Danger => (p.red, Color32::WHITE, None),
            BtnKind::Secondary => (secondary_bg(), p.text, None),
            BtnKind::Outline => (Color32::TRANSPARENT, p.text, Some(border_strong())),
            BtnKind::Ghost => (Color32::TRANSPARENT, p.text2, None),
        }
    }
}

/// 按钮:主文字 + 可选快捷键副符号(如 "保存"+"⌘S")。
/// 自绘保证文字/符号同一基线,返回响应(点击即触发)。
pub fn button(ui: &mut egui::Ui, label: &str, kind: BtnKind) -> egui::Response {
    button_ex(ui, label, None, kind, 28.0, None)
}

/// 带快捷键的按钮
pub fn button_shortcut(
    ui: &mut egui::Ui,
    label: &str,
    shortcut: &str,
    kind: BtnKind,
) -> egui::Response {
    button_ex(ui, label, Some(shortcut), kind, 28.0, None)
}

/// 指定高度/最小宽度的按钮(工具栏用)
pub fn button_ex(
    ui: &mut egui::Ui,
    label: &str,
    shortcut: Option<&str>,
    kind: BtnKind,
    height: f32,
    min_width: Option<f32>,
) -> egui::Response {
    let (fill, fg, stroke) = kind.colors();
    let p = c();
    // CPUI 按钮是常规字重,不是粗体
    let main_font = FontId::proportional(fs_px(13.0));
    let sub_font = FontId::proportional(fs_px(11.0));
    let sub_color = match kind {
        BtnKind::Primary => tint(p.primary_fg, 150),
        BtnKind::Danger => tint(Color32::WHITE, 170),
        BtnKind::Success => {
            if is_dark() {
                tint(Color32::BLACK, 130)
            } else {
                tint(Color32::WHITE, 170)
            }
        }
        _ => p.muted,
    };
    // Ghost/Outline 悬停时文字升到主文字色
    let hot_fg = if matches!(kind, BtnKind::Ghost) { p.text } else { fg };
    let main_g =
        ui.painter()
            .layout_no_wrap(label.to_owned(), main_font.clone(), Color32::PLACEHOLDER);
    let sub_g = shortcut.map(|s| {
        ui.painter()
            .layout_no_wrap(s.to_owned(), sub_font.clone(), Color32::PLACEHOLDER)
    });
    let pad_x = 13.0;
    let mut w = pad_x * 2.0 + main_g.size().x;
    if let Some(g) = &sub_g {
        w += 8.0 + g.size().x;
    }
    if let Some(mw) = min_width {
        w = w.max(mw);
    }
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, height), egui::Sense::click());
    // 手绘按钮没有 egui 原生按钮自带的控件信息:补上无障碍标签,
    // 读屏器读得出按钮名,kittest 渲染测试也能按标签找按钮点按钮
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let painter = ui.painter();
    let enabled = ui.is_enabled();
    let hovered = resp.hovered() && enabled;
    let pressed = resp.is_pointer_button_down_on() && enabled;
    // CPUI:悬停往亮(深色)/往暗(浅色)推 16%,按下再暗一档;禁用整颗向背景退 50%。
    // 透明底的 Outline/Ghost 悬停垫 hover 底,按下再压深一档
    let drift = if is_dark() { Color32::WHITE } else { Color32::BLACK };
    let fill_now = if !enabled {
        mix(fill, p.bg, 0.5)
    } else if pressed {
        if fill == Color32::TRANSPARENT {
            mix(p.hover, Color32::BLACK, 0.12)
        } else {
            mix(fill, Color32::BLACK, 0.24)
        }
    } else if hovered {
        if fill == Color32::TRANSPARENT {
            p.hover
        } else {
            mix(fill, drift, 0.16)
        }
    } else {
        fill
    };
    let radius = egui::CornerRadius::same(radius_ctrl() as u8);
    painter.rect_filled(rect, radius, fill_now);
    if let Some(sc) = stroke {
        // 悬停描边再提一档(向主文字色混 35%);禁用时随按钮一起退
        let sc = if !enabled {
            mix(sc, p.bg, 0.5)
        } else if hovered {
            mix(sc, p.text, 0.35)
        } else {
            sc
        };
        painter.rect_stroke(rect, radius, Stroke::new(1.0, sc), egui::StrokeKind::Inside);
    }
    let cy = rect.center().y;
    let mut x = rect.left() + pad_x;
    let fg_now = if enabled { if hovered { hot_fg } else { fg } } else { mix(fg, p.bg, 0.5) };
    painter.galley(
        egui::pos2(x, cy - main_g.size().y / 2.0),
        main_g.clone(),
        fg_now,
    );
    x += main_g.size().x;
    if let (Some(g), Some(s)) = (&sub_g, shortcut) {
        x += 8.0;
        painter.galley(egui::pos2(x, cy - g.size().y / 2.0), g.clone(), sub_color);
        let _ = s;
    }
    resp
}

/// 自绘复选框:当前主题把通用按钮的描边关掉了,egui 默认 Checkbox 的方框会不可见
pub fn checkbox(ui: &mut egui::Ui, checked: &mut bool, label: &str) -> egui::Response {
    checkbox_named(ui, checked, label, label)
}

/// checkbox 的带名版:`a11y` 是读屏器/测试用的名字(文字标签为空的开关——如表格行里
/// 的"唯一"列,名字得另给)。自绘控件的 CheckBox 角色与选中态靠 WidgetInfo 补,
/// 不补的话无障碍节点是个无名按钮
pub fn checkbox_named(
    ui: &mut egui::Ui,
    checked: &mut bool,
    label: &str,
    a11y: &str,
) -> egui::Response {
    let p = c();
    let enabled = ui.is_enabled();
    let font = egui::FontId::proportional(fs_px(11.5));
    let g = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), Color32::PLACEHOLDER);
    let label_w = if label.is_empty() {
        0.0
    } else {
        8.0 + g.size().x
    };
    let (rect, mut resp) =
        ui.allocate_exact_size(egui::vec2(15.0 + label_w, 18.0), egui::Sense::click());
    let box_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 7.5, rect.center().y),
        egui::Vec2::splat(15.0),
    );
    let (fill, stroke, fg) = if !enabled {
        (p.input_bg, p.border, p.muted)
    } else if *checked {
        (p.accent, p.accent, Color32::WHITE)
    } else {
        (
            // CPUI:未选中的框 = surface 底 + border_strong 描边,悬停向次文字色混一半
            p.input_bg,
            if resp.hovered() {
                mix(border_strong(), p.text2, 0.5)
            } else {
                border_strong()
            },
            p.text2,
        )
    };
    ui.painter()
        .rect_filled(box_rect, egui::CornerRadius::same(radius_small() as u8), fill);
    ui.painter().rect_stroke(
        box_rect,
        egui::CornerRadius::same(radius_small() as u8),
        egui::Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    if *checked {
        let c = box_rect.center();
        let st = egui::Stroke::new(1.8, fg);
        ui.painter().line_segment(
            [egui::pos2(c.x - 3.4, c.y), egui::pos2(c.x - 0.8, c.y + 2.6)],
            st,
        );
        ui.painter().line_segment(
            [
                egui::pos2(c.x - 0.8, c.y + 2.6),
                egui::pos2(c.x + 3.6, c.y - 2.9),
            ],
            st,
        );
    }
    if !label.is_empty() {
        ui.painter().text(
            egui::pos2(box_rect.right() + 8.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            font,
            if !enabled {
                p.muted
            } else if resp.hovered() {
                p.text
            } else {
                p.text2
            },
        );
    }
    if enabled && resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    resp.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::WidgetType::Checkbox, enabled, a11y);
        info.selected = Some(*checked);
        info
    });
    resp
}

/// 次级小文字按钮(悬停行操作),带语义色;返回 (是否点击, 响应)
pub fn mini_text_button(ui: &mut egui::Ui, label: &str, color: Color32) -> (bool, egui::Response) {
    let r = ui.add(
        egui::Button::new(RichText::new(label).size(fs_px(11.0)).color(color))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .min_size(egui::vec2(0.0, 20.0)),
    );
    (r.clicked(), r)
}

// ---------------------------------------------------------------- 输入框

// ---------------------------------------------------------------- 表单

/// 宽度语义:调用方给的 width ≥ 可用宽 = "占满";否则按给定宽
pub fn fit_width(width: f32, avail: f32) -> f32 {
    if width >= avail - 1.0 {
        avail
    } else {
        width.min(avail).max(60.0)
    }
}

/// 横排表单行:左侧标签列(定宽,长标签折行)+ 右侧控件区。标签对齐到第一行控件
/// (控件比一行高时,如带说明文字/多行输入,标签仍与首行居中)。返回控件的返回值
pub fn form_row<R>(
    ui: &mut egui::Ui,
    label: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let p = c();
    let avail = ui.available_rect_before_wrap();
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(
                avail.min,
                egui::vec2(avail.width(), field_h() + 8.0),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            let row = ui.max_rect();
            let ctrl_left = row.left() + form_label_w() + form_gap();
            let mut ctrl = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(egui::Rect::from_min_max(
                        egui::pos2(ctrl_left, row.top()),
                        row.max,
                    ))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            // 控件区间距是 form_row 的布局规则,不是调用方的事:
            // 横向 12px(输入框+按钮是两个带边框盒子,8px 视觉上贴死),纵向 0(单行)
            ctrl.spacing_mut().item_spacing.x = 12.0;
            let out = add(&mut ctrl);
            let h = ctrl.min_rect().height().max(field_h());
            // 底部空隙收进行内(输入框和下面的组件之间永远 ≥8px,叠加全局行距 6 后 ≥14px):
            // 此前行与行只隔全局 6px,两个带边框的输入框上下贴死
            let _ = ui.allocate_exact_size(egui::vec2(row.width(), h + 8.0), egui::Sense::hover());
            let mut job = egui::text::LayoutJob::simple_singleline(
                label.to_owned(),
                egui::FontId::proportional(fs_px(13.0)),
                p.text,
            );
            job.wrap.max_width = form_label_w();
            job.wrap.max_rows = 2;
            job.wrap.break_anywhere = true;
            job.wrap.overflow_character = Some('…');
            let g = ui.painter().layout_job(job);
            ui.painter().galley(
                egui::pos2(
                    row.left(),
                    row.top() + h.min(field_h()) / 2.0 - g.size().y / 2.0,
                ),
                g,
                p.text,
            );
            out
        },
    )
    .inner
}

/// 表单分区 tab(CPUI 分段式:muted 井 + 浮起的 surface 卡)。返回当前选中的下标
pub fn form_tabs(ui: &mut egui::Ui, tabs: &[&str], selected: &mut usize) -> usize {
    let p = c();
    // 必须给定矩形:不给的话子区域会吃掉父区域的全部可用高度,把弹窗撑成整屏高
    let avail = ui.available_rect_before_wrap();
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(
                avail.min,
                egui::vec2(avail.width(), ctrl_h()),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            // 先量各段宽,再整行一次分配;交互用 ui.interact 补(卡比井小 3px)
            let widths: Vec<f32> = tabs
                .iter()
                .map(|t| {
                    ui.painter()
                        .layout_no_wrap(
                            (*t).to_owned(),
                            egui::FontId::proportional(fs_px(12.5)),
                            Color32::PLACEHOLDER,
                        )
                        .size()
                        .x
                        + 20.0
                })
                .collect();
            let well_pad = 3.0;
            let gap = 4.0;
            let total = widths.iter().sum::<f32>()
                + gap * tabs.len().saturating_sub(1) as f32
                + well_pad * 2.0;
            let (row, _) = ui.allocate_exact_size(egui::vec2(total, ctrl_h()), egui::Sense::hover());
            ui.painter()
                .rect_filled(row, egui::CornerRadius::same(radius_small() as u8), p.hover);
            let mut x = row.left() + well_pad;
            for (i, t) in tabs.iter().enumerate() {
                let on = i == *selected;
                let rect = egui::Rect::from_min_size(
                    egui::pos2(x, row.top() + well_pad),
                    egui::vec2(widths[i], ctrl_h() - well_pad * 2.0),
                );
                x += widths[i] + gap;
                let r = ui.interact(rect, egui::Id::new(("form-tab", i, *t)), egui::Sense::click());
                // 手绘分段补无障碍标签:读屏器可读,kittest 可按标签点分段
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, t));
                if on {
                    ui.painter().rect_filled(
                        rect,
                        egui::CornerRadius::same(radius_small() as u8),
                        p.elevated,
                    );
                }
                let color = if on || r.hovered() { p.text } else { p.text2 };
                let g = ui.painter().layout_no_wrap(
                    (*t).to_owned(),
                    egui::FontId::proportional(fs_px(12.5)),
                    color,
                );
                ui.painter().galley(
                    egui::pos2(rect.left() + 10.0, rect.center().y - g.size().y / 2.0),
                    g,
                    color,
                );
                if r.clicked() && !on {
                    *selected = i;
                }
            }
        },
    );
    *selected
}

/// 表单输入框:30pt 高、6pt 圆角描边;聚焦时强调色描边 + 外圈光圈。
/// 密码框右侧带"显示/隐藏"眼睛
pub fn field(
    ui: &mut egui::Ui,
    id_salt: &str,
    text: &mut String,
    width: f32,
    pwd: bool,
) -> egui::Response {
    field_hint(ui, id_salt, text, width, pwd, "")
}

/// 带占位提示的表单输入框
#[allow(clippy::too_many_arguments)]
pub fn field_hint(
    ui: &mut egui::Ui,
    id_salt: &str,
    text: &mut String,
    width: f32,
    pwd: bool,
    hint: &str,
) -> egui::Response {
    field_hint_en(ui, id_salt, text, width, pwd, hint, true)
}

/// field_hint 的禁用态版本:enabled=false 画同款框但置灰文本、不可编辑
#[allow(clippy::too_many_arguments)]
pub fn field_hint_en(
    ui: &mut egui::Ui,
    id_salt: &str,
    text: &mut String,
    width: f32,
    pwd: bool,
    hint: &str,
    enabled: bool,
) -> egui::Response {
    let p = c();
    if !enabled {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, field_h()), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(radius_ctrl() as u8), p.input_bg);
        ui.painter().rect_stroke(
            rect,
            egui::CornerRadius::same(radius_ctrl() as u8),
            Stroke::new(1.0, p.border),
            egui::StrokeKind::Inside,
        );
        let shown = if text.is_empty() { hint } else { text };
        ui.painter().text(
            egui::pos2(rect.left() + 10.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            shown,
            egui::FontId::proportional(fs_px(13.0)),
            p.muted,
        );
        return ui.interact(rect, egui::Id::new(id_salt), egui::Sense::hover());
    }
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, field_h()), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(radius_ctrl() as u8), p.input_bg);
    let show_id = egui::Id::new((id_salt, "field-show"));
    let mut show = pwd
        && ui.memory(|m| m.data.get_temp::<bool>(show_id))
            .unwrap_or(false);
    let eye_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 15.0, rect.center().y),
        egui::vec2(22.0, 22.0),
    );
    // 内容子区用整框 rect 作 max_rect,内边距移进 TextEdit 的 margin:
    // 若子区用内缩矩形,allocate_new_ui 结束会把父 cursor 拉回 inner.max+spacing
    // (比框右缘左 10px),框后的控件会左移压到框线上
    let resp = ui
        .allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                let mut te = egui::TextEdit::singleline(text)
                    .id(egui::Id::new(id_salt))
                    .frame(false)
                    .margin(egui::Margin::symmetric(10, 3))
                    .font(egui::FontId::proportional(fs_px(13.0)))
                    .desired_width(rect.width() - if pwd { 42.0 } else { 20.0 });
                if pwd && !show {
                    te = te.password(true);
                }
                if !hint.is_empty() {
                    te = te.hint_text(RichText::new(hint).size(fs_px(12.5)).color(p.muted));
                }
                ui.add(te)
            },
        )
        .inner;
    if pwd {
        let er = ui.interact(eye_rect, show_id.with("eye"), egui::Sense::click());
        let ec = if er.hovered() { p.text } else { p.muted };
        if show {
            crate::icons::eye_glyph(ui.painter(), eye_rect.center(), ec);
        } else {
            crate::icons::eye_off_glyph(ui.painter(), eye_rect.center(), ec);
        }
        if er.clicked() {
            show = !show;
            ui.memory_mut(|m| m.data.insert_temp(show_id, show));
        }
        er.tip(if show {
            crate::t!("Hide password", "隐藏密码")
        } else {
            crate::t!("Show password", "显示密码")
        });
    }
    if resp.has_focus() {
        // 聚焦态(CPUI):1px 强调色描边 + 贴框外侧一圈 ring。ring 曾用 3px@40%,
        // 被当成报错框瘦身到 2px;这里保持 2px,颜色用 ring_color(强调色 40%/28%)
        ui.painter().rect_stroke(
            rect.expand(2.0),
            egui::CornerRadius::same(radius_ctrl() as u8 + 2),
            Stroke::new(2.0, ring_color()),
            egui::StrokeKind::Inside,
        );
        ui.painter().rect_stroke(
            rect,
            egui::CornerRadius::same(radius_ctrl() as u8),
            Stroke::new(1.0, p.accent),
            egui::StrokeKind::Inside,
        );
    } else {
        let bc = if ui.rect_contains_pointer(rect) {
            border_strong()
        } else {
            p.border
        };
        ui.painter().rect_stroke(
            rect,
            egui::CornerRadius::same(radius_ctrl() as u8),
            Stroke::new(1.0, bc),
            egui::StrokeKind::Inside,
        );
    }
    resp
}

/// 多行表单输入框的控件部分(标签由 form_field_multiline 负责)
fn multiline_box(
    ui: &mut egui::Ui,
    id_salt: &str,
    text: &mut String,
    width: f32,
    rows: usize,
) -> egui::Response {
    multiline_box_hinted(ui, id_salt, text, width, rows, "")
}

/// 多行输入框带占位提示(空态引导;工具页输出区用)
pub fn multiline_box_hinted(
    ui: &mut egui::Ui,
    id_salt: &str,
    text: &mut String,
    width: f32,
    rows: usize,
    hint: &str,
) -> egui::Response {
    let p = c();
    let h = (rows.max(2) as f32 * 17.0 + 12.0).min(260.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, h), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(radius_ctrl() as u8), p.input_bg);
    // 多行 TextEdit 的高度是 max(内容高, desired_rows 行高),会随内容无限撑大:
    // 套限高滚动区,内容超出预留框时在框内滚动(此前 add_sized"钉尺寸"给的是
    // 下限,内容照样越过框画到外面)。
    // 内容子区域用整框 rect 作 max_rect:若用内缩后的矩形,allocate_new_ui 会把
    // 父 cursor 拉回 inner.max+spacing,吃掉框与下一控件的间距(实测);
    // 内边距移进 TextEdit 的 margin,裁剪显式收到框内
    let resp = ui
        .allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::TOP)),
            |ui| {
                ui.set_clip_rect(rect);
                egui::ScrollArea::vertical()
                    .id_salt(id_salt)
                    .max_height(rect.height())
                    // 默认 min_scrolled_size=64×64 会把矮框撑到 64 高:归零
                    .min_scrolled_height(0.0)
                    .auto_shrink([false, false])
                    .animated(false)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(text)
                                .id(egui::Id::new(id_salt))
                                .frame(false)
                                .margin(egui::Margin::symmetric(10, 6))
                                .font(egui::FontId::proportional(fs_px(13.0)))
                                .hint_text(hint)
                                .desired_width(rect.width() - 20.0)
                                .desired_rows(rows),
                        )
                    })
                    .inner
            },
        )
        .inner;
    let (st, ring) = if resp.has_focus() {
        (Stroke::new(1.0, p.accent), true)
    } else if ui.rect_contains_pointer(rect) {
        (Stroke::new(1.0, border_strong()), false)
    } else {
        (Stroke::new(1.0, p.border), false)
    };
    if ring {
        // 聚焦圈:贴框外侧 2px ring(同 field_hint_en;3px 曾被当成报错框)
        ui.painter().rect_stroke(
            rect.expand(2.0),
            egui::CornerRadius::same(radius_ctrl() as u8 + 2),
            Stroke::new(2.0, ring_color()),
            egui::StrokeKind::Inside,
        );
    }
    ui.painter().rect_stroke(
        rect,
        egui::CornerRadius::same(radius_ctrl() as u8),
        st,
        egui::StrokeKind::Inside,
    );
    resp
}

/// 代码/长内容编辑框(mono 字体):Redis 值、SQL 列定义等。
/// 骨架与 multiline_box 同款(input_bg 填充 + 描边 + 聚焦强调色)
pub fn code_box(
    ui: &mut egui::Ui,
    id_salt: &str,
    text: &mut String,
    width: f32,
    rows: usize,
    hint: &str,
) -> egui::Response {
    let p = c();
    let h = (rows.max(2) as f32 * 17.0 + 12.0).min(400.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, h), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(radius_ctrl() as u8), p.input_bg);
    // 内容子区域用整框 rect 作 max_rect(同 multiline_box:用内缩矩形会被
    // allocate_new_ui 把父 cursor 拉回,吃掉框与下一控件的间距);
    // 内边距移进 TextEdit 的 margin,裁剪显式收到框内
    let resp = ui
        .allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::TOP)),
            |ui| {
                ui.set_clip_rect(rect);
                let mut te = egui::TextEdit::multiline(text)
                    .id(egui::Id::new(id_salt))
                    .code_editor()
                    .frame(false)
                    .margin(egui::Margin::symmetric(10, 6))
                    .font(FontId::monospace(fs_px(12.5)))
                    .desired_width(rect.width() - 20.0)
                    .desired_rows(rows);
                if !hint.is_empty() {
                    te = te.hint_text(RichText::new(hint).font(FontId::monospace(fs_px(12.0))).color(p.muted));
                }
                // 限高滚动区:内容超出预留行数时在框内滚动,不越过框(同 multiline_box)
                egui::ScrollArea::vertical()
                    .id_salt(id_salt)
                    .max_height(rect.height())
                    // 默认 min_scrolled_size=64×64 会把矮框撑到 64 高:归零
                    .min_scrolled_height(0.0)
                    .auto_shrink([false, false])
                    .animated(false)
                    .show(ui, |ui| ui.add(te))
                    .inner
            },
        )
        .inner;
    let (st, ring) = if resp.has_focus() {
        (Stroke::new(1.0, p.accent), true)
    } else if ui.rect_contains_pointer(rect) {
        (Stroke::new(1.0, border_strong()), false)
    } else {
        (Stroke::new(1.0, p.border), false)
    };
    if ring {
        // 聚焦圈:贴框外侧 2px ring(同 field_hint_en;3px 曾被当成报错框)
        ui.painter().rect_stroke(
            rect.expand(2.0),
            egui::CornerRadius::same(radius_ctrl() as u8 + 2),
            Stroke::new(2.0, ring_color()),
            egui::StrokeKind::Inside,
        );
    }
    ui.painter().rect_stroke(
        rect,
        egui::CornerRadius::same(radius_ctrl() as u8),
        st,
        egui::StrokeKind::Inside,
    );
    resp
}

/// 多行表单输入框(带标签):整行宽度时标签在左;并排窄列里退回标签在上
pub fn form_field_multiline(
    ui: &mut egui::Ui,
    label: &str,
    id_salt: &str,
    text: &mut String,
    width: f32,
    rows: usize,
) -> egui::Response {
    if ui.available_width() >= form_row_min_w() {
        form_row(ui, label, |ui| {
            multiline_box(ui, id_salt, text, fit_width(width, ui.available_width()), rows)
        })
    } else {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.label(RichText::new(label).size(fs_px(11.5)).color(c().muted));
            multiline_box(ui, id_salt, text, fit_width(width, ui.available_width()), rows)
        })
        .inner
    }
}

/// 表单输入框(带标签)。整行宽度时标签在左(DBX 式横排);并排窄列里退回标签在上
pub fn form_field(
    ui: &mut egui::Ui,
    label: &str,
    id_salt: &str,
    text: &mut String,
    width: f32,
    pwd: bool,
) -> egui::Response {
    if ui.available_width() >= form_row_min_w() {
        form_row(ui, label, |ui| {
            field(ui, id_salt, text, fit_width(width, ui.available_width()), pwd)
        })
    } else {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.label(RichText::new(label).size(fs_px(11.5)).color(c().muted));
            field(ui, id_salt, text, fit_width(width, ui.available_width()), pwd)
        })
        .inner
    }
}

/// 侧栏/表格搜索框:卡片底 + 放大镜 + 无框输入
pub fn search_box(
    ui: &mut egui::Ui,
    id_salt: &str,
    text: &mut String,
    hint: &str,
    width: f32,
) -> egui::Response {
    input_with_icon(
        ui,
        id_salt,
        text,
        hint,
        width,
        28.0,
        InputIcon::Search,
        true,
    )
}

/// 工具栏筛选框:背景底 + 漏斗 + 无框输入(原型"筛选行")
pub fn filter_box(
    ui: &mut egui::Ui,
    id_salt: &str,
    text: &mut String,
    hint: &str,
    width: f32,
) -> egui::Response {
    input_with_icon(
        ui,
        id_salt,
        text,
        hint,
        width,
        28.0,
        InputIcon::Funnel,
        false,
    )
}

#[derive(Clone, Copy)]
enum InputIcon {
    Search,
    Funnel,
}

fn input_with_icon(
    ui: &mut egui::Ui,
    id_salt: &str,
    text: &mut String,
    hint: &str,
    width: f32,
    height: f32,
    icon: InputIcon,
    card: bool,
) -> egui::Response {
    let p = c();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let fill = if card { p.input_bg } else { p.bg };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(radius_ctrl() as u8), fill);
    match icon {
        InputIcon::Search => crate::icons::magnifier(
            ui.painter(),
            egui::pos2(rect.left() + 14.0, rect.center().y),
            p.muted,
        ),
        InputIcon::Funnel => crate::icons::funnel_glyph(
            ui.painter(),
            egui::pos2(rect.left() + 14.0, rect.center().y),
            p.muted,
        ),
    }
    // 只在即时搜索框内提供清空操作。筛选框需回车提交，保留原有交互。
    let clearable = matches!(icon, InputIcon::Search) && !text.is_empty() && width >= 96.0;
    let right = if clearable { 30.0 } else { 10.0 };
    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 28.0, rect.top() + 1.0),
        egui::pos2(rect.right() - right, rect.bottom() - 1.0),
    );
    let mut resp = ui
        .allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.add(
                    egui::TextEdit::singleline(text)
                        .id(egui::Id::new(id_salt))
                        .frame(false)
                        .margin(egui::Margin::ZERO)
                        .hint_text(RichText::new(hint).size(fs_px(12.5)).color(p.muted))
                        .font(egui::FontId::proportional(fs_px(12.5)))
                        .desired_width(inner.width()),
                )
            },
        )
        .inner;
    if clearable {
        let center = egui::pos2(rect.right() - 14.0, rect.center().y);
        let clear = ui.interact(
            egui::Rect::from_center_size(center, egui::Vec2::splat(22.0)),
            resp.id.with("clear"),
            egui::Sense::click(),
        );
        let label = crate::t!("Clear search", "清空搜索");
        clear.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label));
        crate::icons::paint_icon(
            ui.painter(), &crate::lucide::CIRCLE_X, center, 14.0,
            if clear.hovered() { p.text } else { p.muted },
        );
        if clear.clicked() {
            text.clear();
            resp.mark_changed();
            resp.request_focus();
        }
        clear.tip(label);
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            egui::CornerRadius::same(radius_ctrl() as u8 + 2),
            Stroke::new(2.0, ring_color()),
            egui::StrokeKind::Inside,
        );
    }
    let border = if resp.has_focus() {
        p.accent
    } else if ui.rect_contains_pointer(rect) {
        border_strong()
    } else if card && is_graphite() {
        p.input_bg
    } else {
        p.border
    };
    ui.painter().rect_stroke(
        rect,
        egui::CornerRadius::same(radius_ctrl() as u8),
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    resp
}

// ---------------------------------------------------------------- 下拉

/// 下拉选择:圆角输入框样式 + 弹层列表(选中项淡底/悬停提亮)。
/// `selected` 是**值**(不是显示文字):显示 options 里对应的名称,找不到时原样显示。
/// 返回 Some(新值) 当用户选中;options = [(值, 显示)]
pub fn select(
    ui: &mut egui::Ui,
    id: &str,
    selected: &str,
    options: &[(String, String)],
    width: f32,
) -> Option<String> {
    select_from(ui, id, selected, options.iter().map(|(k, v)| (k.as_str(), v.as_str())), width)
}

/// 借用已有的值和标签。收起时只找选中项，只有点击了选项才复制返回值。
pub fn select_from<'a>(
    ui: &mut egui::Ui,
    id: &str,
    selected: &str,
    options: impl Iterator<Item = (&'a str, &'a str)> + Clone,
    width: f32,
) -> Option<String> {
    let shown = options
        .clone()
        .find(|(val, _)| *val == selected)
        .map(|(_, label)| label)
        .unwrap_or(selected);
    let popup_id = egui::Id::new(id).with("popup");
    let resp = select_trigger(ui, popup_id, (!selected.is_empty()).then_some(shown), width, None);
    let mut picked = None;
    if ui.memory(|m| m.is_popup_open(popup_id)) {
        let _area_out = egui::popup_below_widget(
            ui,
            popup_id,
            &resp,
            egui::PopupCloseBehavior::CloseOnClick,
            |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (val, label) in options {
                    let is_sel = val == selected;
                    // 菜单项平铺样式(此前是带底的 egui::Button,和右键菜单两张皮)
                    let b = menu_item_ex(ui, label, is_sel, false, true);
                    if b.clicked() {
                        picked = Some(val.to_owned());
                        ui.memory_mut(|m| m.close_popup());
                    }
                }
            },
        );
    }
    picked
}

/// 标准下拉框的触发按钮。自定义弹层可以在值前绘制 16pt 图标。
pub fn select_trigger(
    ui: &mut egui::Ui,
    popup_id: egui::Id,
    shown: Option<&str>,
    width: f32,
    leading: Option<&dyn Fn(&egui::Painter, egui::Pos2)>,
) -> egui::Response {
    let p = c();
    let opened = ui.memory(|m| m.is_popup_open(popup_id));
    // 与表单输入框同高(field_h):此前 30,和并排的输入框/按钮差一截
    let h = field_h();

    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, h), egui::Sense::click());
    let painter = ui.painter();
    // CPUI:闭合控件 = 输入框同款(surface 底);悬停换实描边,展开才亮强调色边
    painter.rect_filled(rect, egui::CornerRadius::same(radius_ctrl() as u8), p.input_bg);
    let edge = if opened {
        p.accent
    } else if resp.hovered() {
        border_strong()
    } else {
        p.border
    };
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(radius_ctrl() as u8),
        Stroke::new(1.0, edge),
        egui::StrokeKind::Inside,
    );
    // 值为空(尚未选择):显示占位提示,不留一个空框让人猜。
    // 长连接名/库名不能画进右侧箭头:单行省略并留出箭头区(超宽时悬停看全名)。
    let placeholder = shown.is_none();
    let shown = shown.unwrap_or_else(|| crate::t!("Select…", "请选择…"));
    let mut text_x = rect.left() + 12.0;
    if let Some(paint) = leading {
        paint(painter, egui::pos2(text_x + 8.0, rect.center().y));
        text_x += 24.0;
    }
    let max_text_w = (rect.right() - text_x - 26.0).max(12.0);
    let text_g = crate::icons::text_galley(
        painter,
        shown,
        egui::FontId::proportional(fs_px(13.0)),
        Color32::PLACEHOLDER,
        max_text_w,
    );
    // 真被省略号截掉才挂全名提示(按排版结果判定,不按字数估宽)
    let elided = !placeholder && crate::icons::text_galley_elided(&text_g, shown);
    painter.galley(
        egui::pos2(text_x, rect.center().y - text_g.size().y / 2.0),
        text_g,
        if placeholder { p.muted } else { p.text },
    );
    if elided {
        resp.clone().tip(shown.to_owned());
    }
    // CPUI 的折线箭头(≈10×6、1.5px),不是实心三角;颜色随次文字
    let cx = rect.right() - 14.0;
    let cy = rect.center().y;
    let (hw, hh) = (5.0, 3.0);
    let dir = if opened { -1.0 } else { 1.0 };
    let a = egui::pos2(cx - hw, cy - dir * hh);
    let b = egui::pos2(cx, cy + dir * hh);
    let cc = egui::pos2(cx + hw, cy - dir * hh);
    let chev = Stroke::new(1.5, p.text2);
    painter.line_segment([a, b], chev);
    painter.line_segment([b, cc], chev);

    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup_id));
    }
    // 闭合的下拉框也要有可访问身份:此前整个控件没写 widget_info,读屏器看不见
    // 它的名称与当前值,kittest 也查不到——只能靠强开弹层绕过
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, shown));
    resp
}

// ---------------------------------------------------------------- 控制台面板

/// 控制台顶部工具面板:panel 底 + 统一 12/8 内边距(四个中间件控制台此前各写一份)
pub fn console_top_panel<R>(ctx: &egui::Context, id: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::TopBottomPanel::top(format!("console-top-{id}"))
        .frame(
            egui::Frame::new()
                .fill(c().panel)
                .inner_margin(egui::Margin::symmetric(12, 8)),
        )
        .show(ctx, add)
        .inner
}

/// 控制台底部动作面板:panel 底 + 顶部发丝线(与内容区分界)
pub fn console_bottom_panel<R>(
    ctx: &egui::Context,
    id: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::TopBottomPanel::bottom(format!("console-bottom-{id}"))
        .frame(
            egui::Frame::new()
                .fill(c().panel)
                .inner_margin(egui::Margin::symmetric(12, 8)),
        )
        .show(ctx, |ui| {
            let r = ui.max_rect();
            ui.painter().line_segment(
                [
                    egui::pos2(r.left(), r.top() + 0.5),
                    egui::pos2(r.right(), r.top() + 0.5),
                ],
                Stroke::new(1.0, c().border),
            );
            add(ui)
        })
        .inner
}

/// 控制台中央内容面板:bg 底
pub fn console_body_panel<R>(ctx: &egui::Context, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(c().bg)
                .inner_margin(egui::Margin::symmetric(12, 8)),
        )
        .show(ctx, add)
        .inner
}

// ---------------------------------------------------------------- 进度 / 拖放

/// 细进度条:4px 高轨道 + 强调色填充。`total` 为 0(总量未知)时只画轨道。
/// 无障碍标签带百分比,读屏器/测试可读
pub fn progress_bar(ui: &mut egui::Ui, done: u64, total: u64, width: f32) {
    let p = c();
    let (r, resp) = ui.allocate_exact_size(egui::vec2(width, 4.0), egui::Sense::hover());
    let rr = egui::CornerRadius::same(2);
    ui.painter().rect_filled(r, rr, tint(p.text, 16));
    if total > 0 {
        let frac = (done as f32 / total as f32).clamp(0.0, 1.0);
        ui.painter().rect_filled(
            egui::Rect::from_min_max(r.min, egui::pos2(r.left() + r.width() * frac, r.bottom())),
            rr,
            p.accent,
        );
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Label,
                true,
                format!("{:.0}%", frac * 100.0),
            )
        });
    }
}

/// 虚线框(拖放区标识):四条边等长线段,四角留白。
/// epaint 的 Stroke 不带线型,虚线只能自己分段画
pub fn dashed_frame(p: &egui::Painter, r: egui::Rect, color: Color32) {
    let (dash, gap) = (6.0, 4.0);
    let corner = 6.0;
    let stroke = Stroke::new(1.0, color);
    let mut x = r.left() + corner;
    while x < r.right() - corner {
        let x2 = (x + dash).min(r.right() - corner);
        p.line_segment([egui::pos2(x, r.top()), egui::pos2(x2, r.top())], stroke);
        p.line_segment(
            [egui::pos2(x, r.bottom()), egui::pos2(x2, r.bottom())],
            stroke,
        );
        x += dash + gap;
    }
    let mut y = r.top() + corner;
    while y < r.bottom() - corner {
        let y2 = (y + dash).min(r.bottom() - corner);
        p.line_segment([egui::pos2(r.left(), y), egui::pos2(r.left(), y2)], stroke);
        p.line_segment([egui::pos2(r.right(), y), egui::pos2(r.right(), y2)], stroke);
        y += dash + gap;
    }
}

// ---------------------------------------------------------------- 菜单项

/// 菜单项(右键菜单/下拉弹层用):全行宽平铺文字行,悬停垫淡底。
/// 此前菜单里用 ui.button,菜单项画成一个个带底的按钮,和标准菜单两张皮。
/// 行宽跨帧收敛:第一帧贴文字,菜单打开后按本弹层最宽项对齐(内存逐帧记录)
pub fn menu_item(ui: &mut egui::Ui, label: &str) -> egui::Response {
    menu_item_ex(ui, label, false, false, true)
}

/// menu_item 的富文本版(菜单里需要自定义字号/颜色的项)
pub fn menu_item_rich(ui: &mut egui::Ui, label: RichText) -> egui::Response {
    menu_item_rich_ex(ui, label, false, true)
}

/// menu_item_rich 全参版
pub fn menu_item_rich_ex(ui: &mut egui::Ui, label: RichText, selected: bool, enabled: bool) -> egui::Response {
    let p = c();
    let popup_id = ui.id().with("menu-item-w");
    let text = label.color(Color32::PLACEHOLDER).size(fs_px(12.5));
    let g = ui.painter().layout_no_wrap(
        text.text().to_string(),
        egui::FontId::proportional(fs_px(12.5)),
        Color32::PLACEHOLDER,
    );
    let known = ui.memory(|m| m.data.get_temp::<f32>(popup_id).unwrap_or(0.0));
    let row_w = known.max(g.size().x) + 26.0;
    ui.memory_mut(|m| m.data.insert_temp(popup_id, known.max(g.size().x)));
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(row_w, 24.0), sense);
    let hot = enabled && resp.hovered();
    if hot {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(radius_small() as u8), p.hover);
    }
    // CPUI:选中项不出底色,在左留白里画强调色勾(12px 留白容得下,文字不动)
    if selected {
        let cy = rect.center().y;
        let st = egui::Stroke::new(1.5, p.accent);
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 4.4, cy),
                egui::pos2(rect.left() + 7.0, cy + 2.6),
            ],
            st,
        );
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 7.0, cy + 2.6),
                egui::pos2(rect.left() + 11.4, cy - 2.9),
            ],
            st,
        );
    }
    // 富文本原色不取(RichText 无 getter):统一全文字色,与 menu_item 同节奏
    let color = if !enabled { p.muted } else { p.text };
    ui.painter().text(
        egui::pos2(rect.left() + 12.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text.text(),
        egui::FontId::proportional(fs_px(12.5)),
        color,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, text.text()));
    resp
}

/// menu_item 全参版:selected 高亮(下拉当前项)/danger 红字(破坏性)/disabled 置灰
/// menu_item_ex 的行宽留白(文字两侧)
const MENU_ITEM_PAD_X: f32 = 26.0;

/// menu_item_ex 的自然行宽:单行文字宽 + 留白,与可用宽度无关。
/// 给需要事先知道一列菜单有多宽的容器用(例如把菜单放进滚动区前框住宽度)
pub fn menu_item_row_width(ui: &egui::Ui, label: &str) -> f32 {
    let g = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(fs_px(12.5)),
        Color32::PLACEHOLDER,
    );
    g.size().x + MENU_ITEM_PAD_X
}

/// 一组菜单项里最宽的自然行宽
pub fn menu_items_width<'a>(ui: &egui::Ui, labels: impl IntoIterator<Item = &'a str>) -> f32 {
    labels
        .into_iter()
        .map(|l| menu_item_row_width(ui, l))
        .fold(0.0, f32::max)
}

pub fn menu_item_ex(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    danger: bool,
    enabled: bool,
) -> egui::Response {
    let p = c();
    let popup_id = ui.id().with("menu-item-w");
    let text_w = menu_item_row_width(ui, label) - MENU_ITEM_PAD_X;
    // 行宽 = 弹层内已知最宽项(上一帧记忆 ∪ 本帧已画行);首帧贴文字,下一帧起全行宽
    let known = ui.memory(|m| m.data.get_temp::<f32>(popup_id).unwrap_or(0.0));
    let row_w = known.max(text_w) + MENU_ITEM_PAD_X;
    ui.memory_mut(|m| m.data.insert_temp(popup_id, known.max(text_w)));
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(row_w, 24.0), sense);
    let hot = enabled && resp.hovered();
    if hot {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(radius_small() as u8), p.hover);
    }
    // CPUI:选中项不出底色,在左留白里画强调色勾(12px 留白容得下,文字不动)
    if selected {
        let cy = rect.center().y;
        let st = egui::Stroke::new(1.5, p.accent);
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 4.4, cy),
                egui::pos2(rect.left() + 7.0, cy + 2.6),
            ],
            st,
        );
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 7.0, cy + 2.6),
                egui::pos2(rect.left() + 11.4, cy - 2.9),
            ],
            st,
        );
    }
    let text = if !enabled {
        p.muted
    } else if danger {
        p.red
    } else {
        // CPUI 菜单文字就是全文字色,不用次级灰
        p.text
    };
    ui.painter().text(
        egui::pos2(rect.left() + 12.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(fs_px(12.5)),
        text,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    resp
}

// ---------------------------------------------------------------- 弹窗

/// 统一弹窗骨架:iOS sheet 式(标题行 + 发丝线 + 内容 + 发丝线 + 底栏)
pub fn modal_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(c().elevated)
        .stroke(Stroke::new(1.0, c().border))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin {
            left: 20,
            right: 20,
            top: 16,
            bottom: 14,
        })
}

/// 弹窗标题行(左标题 + 底部发丝线)
pub fn modal_title(ui: &mut egui::Ui, title: &str) {
    ui.horizontal(|ui| {
        ui.label(strong(title, 15.0).color(c().text));
        // 统一关闭钮:✕ 注入 Esc(egui::Modal 的 should_close 响应),
        // 各弹窗不必各自接实例——所有 modal 免费获得右上关闭
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let p = c();
            // ✕ 用线条画:应用字体族(SF/冬青/Apple Symbols/Emoji)都不含 U+2715,
            // 文字字形在真机上显示成豆腐方框
            let (rect, r) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
            if r.hovered() {
                ui.painter()
                    .rect_filled(rect, egui::CornerRadius::same(radius_ctrl() as u8), tint(p.text, 18));
            }
            crate::icons::paint_close(
                ui.painter(),
                rect.center(),
                4.5,
                if r.hovered() { p.text } else { p.text2 },
            );
            if r.clicked() {
                ui.ctx().input_mut(|i| {
                    i.events.push(egui::Event::Key {
                        key: egui::Key::Escape,
                        physical_key: Some(egui::Key::Escape),
                        pressed: true,
                        repeat: false,
                        modifiers: Default::default(),
                    })
                });
            }
            r.tip(crate::t!("Close (Esc)", "关闭 (Esc)"));
        });
    });
    ui.add_space(10.0);
    hairline_at_cursor(ui);
    ui.add_space(16.0);
}

/// 弹窗底栏(DBX 式):顶部发丝线;左侧放次要动作(如"测试连接"及其结果),
/// 右侧放 取消 / 主操作。两组各自一行 30pt,高度恒定
pub fn modal_footer_lr(
    ui: &mut egui::Ui,
    left: impl FnOnce(&mut egui::Ui),
    right: impl FnOnce(&mut egui::Ui),
) {
    ui.add_space(16.0);
    hairline_at_cursor(ui);
    ui.add_space(12.0);
    let w = ui.available_width();
    ui.allocate_ui_with_layout(
        egui::vec2(w, 30.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            right(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), left);
        },
    );
    ui.add_space(2.0);
}

/// 弹窗底栏容器:先画顶部发丝线再进入右对齐布局
pub fn modal_footer(ui: &mut egui::Ui, add_buttons: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(16.0);
    hairline_at_cursor(ui);
    ui.add_space(12.0);
    let w = ui.available_width();
    ui.allocate_ui_with_layout(
        egui::vec2(w, 30.0),
        egui::Layout::right_to_left(egui::Align::Center),
        add_buttons,
    );
    ui.add_space(2.0);
}

#[cfg(test)]
mod tests {
    /// 密度切换:下标钳制、m() 取值、字号缩放三件事
    #[test]
    fn density_switch_and_font_scale() {
        set_density(0);
        assert_eq!(density_idx(), 0);
        assert!((row_h() - 34.0).abs() < 1e-6);
        assert!((fs_px(12.0) - 12.0).abs() < 1e-6, "标准档不缩放");
        assert!((fs_aux() - 11.0).abs() < 1e-6);
        assert!((bold(13.0).size - 13.0).abs() < 1e-6);

        set_density(1);
        assert_eq!(density_idx(), 1);
        assert!((row_h() - 27.0).abs() < 1e-6, "紧凑档行高 27");
        assert!((data_header_h() - 44.0).abs() < 1e-6);
        assert!((fs_px(12.0) - 12.0 * 0.94).abs() < 1e-3, "紧凑档字号整体缩放");
        assert!((fs_aux() - 11.0 * 0.94).abs() < 1e-3, "字号槽同样走缩放");
        assert!((bold(13.0).size - 13.0 * 0.94).abs() < 1e-3);
        assert!((radius_ctrl() - 5.0).abs() < 1e-6);
        // 越界钳制
        set_density(99);
        assert_eq!(density_idx(), DENSITIES.len() - 1);
        set_density(0);
        let _ = m();
    }

    use super::*;

    #[test]
    fn classify_type_strips_args_and_modifiers() {
        let cases = [
            ("INTEGER", TypeKind::Integer),
            ("varchar(128)", TypeKind::String),
            ("bigint unsigned", TypeKind::Integer),
            ("NUMERIC(10, 2)", TypeKind::Numeric),
            ("timestamp with time zone", TypeKind::Temporal),
            ("character varying", TypeKind::String),
            ("integer[]", TypeKind::Integer),
            ("DOUBLE PRECISION", TypeKind::Numeric),
            ("boolean", TypeKind::Bool),
            ("jsonb", TypeKind::Structured),
            ("uuid", TypeKind::Identifier),
            ("bytea", TypeKind::Binary),
            ("inet", TypeKind::Identifier),
            ("", TypeKind::Other),
            ("   ", TypeKind::Other),
            // 只有包装、没有元素类型:无从归类(驱动不会这么报)
            ("Nullable", TypeKind::Other),
            ("Nullable(", TypeKind::Other),
        ];
        for (ty, want) in cases {
            assert_eq!(classify_type(ty), want, "type {ty:?}");
        }
    }

    /// 结果网格显示的是驱动自报的类型名:各库写法不同,但类别要归对
    #[test]
    fn classify_type_kinds_names_from_each_driver() {
        // MySQL 文本协议回包(information_schema 写法)
        let mysql = [
            ("int unsigned", TypeKind::Integer),
            ("bigint", TypeKind::Integer),
            ("decimal", TypeKind::Numeric),
            ("double", TypeKind::Numeric),
            ("tinyint", TypeKind::Integer),
            ("datetime", TypeKind::Temporal),
            ("timestamp", TypeKind::Temporal),
            ("date", TypeKind::Temporal),
            ("time", TypeKind::Temporal),
            ("json", TypeKind::Structured),
            ("enum", TypeKind::Structured),
            ("set", TypeKind::Structured),
            ("varchar", TypeKind::String),
            ("char", TypeKind::String),
            ("text", TypeKind::String),
            ("mediumtext", TypeKind::String),
            ("longtext", TypeKind::String),
            ("varbinary", TypeKind::Binary),
            ("binary", TypeKind::Binary),
            ("blob", TypeKind::Binary),
            ("longblob", TypeKind::Binary),
            ("geometry", TypeKind::Structured),
        ];
        // ClickHouse meta.type
        let clickhouse = [
            ("UInt8", TypeKind::Integer),
            ("UInt64", TypeKind::Integer),
            ("Int32", TypeKind::Integer),
            ("Nullable(String)", TypeKind::String),
            ("Nullable(Int64)", TypeKind::Integer),
            ("LowCardinality(String)", TypeKind::String),
            ("Nullable(Decimal(18, 2))", TypeKind::Numeric),
            ("Decimal32(2)", TypeKind::Numeric),
            ("DateTime64(3)", TypeKind::Temporal),
            ("Nullable(DateTime64(3, 'UTC'))", TypeKind::Temporal),
            ("Date32", TypeKind::Temporal),
            ("FixedString(16)", TypeKind::String),
            ("Array(Int32)", TypeKind::Structured),
            ("Map(String, Int64)", TypeKind::Structured),
            ("Enum8('a' = 1)", TypeKind::Structured),
            ("LowCardinality(Nullable(String))", TypeKind::String),
        ];
        // SQL Server TDS 类型名 / Oracle(插件驱动)
        let others = [
            ("uniqueidentifier", TypeKind::Identifier),
            ("datetimeoffset", TypeKind::Temporal),
            ("nvarchar", TypeKind::String),
            ("varbinary", TypeKind::Binary),
            ("number", TypeKind::Numeric),
            ("varchar2", TypeKind::String),
            ("clob", TypeKind::String),
            ("blob", TypeKind::Binary),
        ];
        for (ty, want) in mysql.into_iter().chain(clickhouse).chain(others) {
            assert_eq!(classify_type(ty), want, "type {ty:?}");
        }
    }

    #[test]
    fn type_color_falls_back_to_secondary_text() {
        assert_eq!(type_color(TypeKind::Other), c().text2);
        assert_ne!(type_color(TypeKind::Integer), type_color(TypeKind::String));
    }

    #[test]
    fn mix_blends_endpoints() {
        let a = Color32::from_rgb(0, 0, 0);
        let b = Color32::from_rgb(100, 200, 255);
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, 0.5), Color32::from_rgb(50, 100, 128));
    }
}
