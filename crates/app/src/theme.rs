//! 组件库转发层:实体已抽到 ui-kit crate(通用组件库),此处保持原路径
//! 以免全应用逐文件改 import;新代码可直接用 ui_kit::。

pub use ui_kit::theme::*;
pub use ui_kit::widgets::*;

/// 弹窗内长表单的滚动条:常驻可见,避免"内容被裁但看不出能滚"
pub fn modal_scroll_style(ui: &mut egui::Ui) {
    ui.spacing_mut().scroll.floating = false;
    ui.spacing_mut().scroll.dormant_handle_opacity = 0.65;
    ui.spacing_mut().scroll.interact_handle_opacity = 0.85;
    ui.spacing_mut().scroll.active_handle_opacity = 0.9;
    ui.spacing_mut().scroll.bar_width = 8.0;
    ui.spacing_mut().scroll.bar_inner_margin = 2.0;
}

/// 溢出时保留可拖拽的实体滚动条，静止状态降低对比度。
pub fn grid_scroll_style(ui: &mut egui::Ui) {
    let scroll = &mut ui.spacing_mut().scroll;
    scroll.floating = false;
    scroll.bar_width = 7.0;
    scroll.bar_inner_margin = 1.0;
    // egui 的非浮动滚动条不使用 opacity，采用局部控件底色。
    scroll.foreground_color = false;
    let palette = c();
    let widgets = &mut ui.visuals_mut().widgets;
    widgets.inactive.bg_fill = mix(palette.bg, palette.muted, 0.33);
    widgets.hovered.bg_fill = mix(palette.bg, palette.muted, 0.64);
    widgets.active.bg_fill = palette.muted;
}

/// 只给含义明确的状态文本加辅助标记，数字编码和未知枚举保持原样。
static STATUS_DOTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub fn status_dots() -> bool {
    STATUS_DOTS.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn set_status_dots(enabled: bool) {
    STATUS_DOTS.store(enabled, std::sync::atomic::Ordering::Relaxed);
}
pub fn status_dot(column: &str, value: Option<&str>) -> Option<egui::Color32> {
    if !(column.eq_ignore_ascii_case("status")
        || column.eq_ignore_ascii_case("state")
        || column == "状态")
        || !status_dots()
    {
        return None;
    }
    let p = c();
    match value? {
        "已完成" | "成功" | "已启用" | "completed" | "success" | "active" => Some(p.green),
        "运输中" | "进行中" | "running" | "in_progress" => Some(p.accent),
        "待付款" | "待处理" | "pending" => Some(p.orange),
        "失败" | "错误" | "failed" | "error" => Some(p.red),
        "已退款" | "已取消" | "已停用" | "refunded" | "cancelled" | "inactive" => {
            Some(p.muted)
        }
        _ => None,
    }
}

/// 单格用底线表示键盘焦点，跨行列的范围才需要完整边界。
pub fn cell_focus(painter: &egui::Painter, rect: egui::Rect) {
    painter.hline(
        rect.left() + 1.0..=rect.right() - 1.0,
        rect.bottom() - 1.,
        egui::Stroke::new(2., c().accent),
    );
}
