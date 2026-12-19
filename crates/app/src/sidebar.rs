//! 左侧栏:连接 + 库/表树 + 表搜索 + toast。
//! 严格对齐原型:220pt 宽、顶部"数镜 + ＋"、搜索框、
//! 连接行(绿点/粗体名/版本)、展开库标题、表行(34pt 行高、选中蓝色药丸)。
use ui_kit::theme::RespTip;

use crate::app::{BgEvent, ConnModal, ShujingApp, TabKind};
use crate::net;
use crate::{icons, theme};
use egui::{Align, Color32, Layout, RichText, Sense, Vec2};

// ---------------------------------------------------------------- 树网格

/// 侧栏树的统一网格。侧栏里每一行(工具箱/工具行/分组头/连接/库头/表行/对象组/
/// 程序对象行/搜索态/控制台行)都按深度取两列:图标列(三角/状态点/图标)居中于
/// [`tree_glyph`],文字起于 [`tree_text`];每深一层整体右移 [`TREE_STEP`]。
/// 深度 2 的两列(34/48)就是原来表行的位置——最深的常见层级不动,其余行向它看齐。
/// 此前七类行各对各的硬编码(工具箱 14/30/44、分组头 8、连接 5/17、库头 14/28、
/// 表行 34/48、对象组 26/40、工具行 60),改一处别的乱一处:新行一律走这两个函数。
const TREE_STEP: f32 = 12.0;
const TREE_GLYPH0: f32 = 10.0;
const TREE_TEXT_GAP: f32 = 14.0;

/// 深度 depth 的行:图标列中心(相对行矩形左缘)
pub(crate) fn tree_glyph(depth: u8) -> f32 {
    TREE_GLYPH0 + TREE_STEP * depth as f32
}

/// 深度 depth 的行:文字起点(相对行矩形左缘)
pub(crate) fn tree_text(depth: u8) -> f32 {
    tree_glyph(depth) + TREE_TEXT_GAP
}

/// 侧栏行登记(仅 debug 构建):像素回归测试按它定位每一行的矩形与深度
#[cfg(debug_assertions)]
#[cfg_attr(not(test), allow(dead_code))] // 只有测试读它
#[derive(Clone, Debug)]
pub struct SidebarRow {
    pub kind: &'static str,
    pub depth: u8,
    pub rect: egui::Rect,
    /// 连接行 = conn_id,其余为空(拖拽回归测试按它定位行矩形)
    pub id: String,
}


/// 连接节点的右键菜单:只回动作名(动作在菜单外执行——这样同一份菜单能同时挂在
/// 整行和名字两个控件上)。"新建查询""导入 SQL 文件"是连接级的:库里/表里那些同名项
/// 调用的是同一个不带库参数的函数,已作为重复入口删掉。
///
/// 只列这个类型真能用的项(按能力矩阵出项)。此前 SQL 那几项对所有类型都给:右键
/// Kafka/Consul/MQTT 开出的是 SQL 查询页,点运行才报"该数据源无 SQL 执行面";
/// 「导入 SQL 文件…」先弹文件选择框再失败,「备份数据库…」「筛选显示的库…」只会弹报错。
/// 这些类型的"查询"是各自的专属控制台
fn conn_context_menu(
    ui: &mut egui::Ui,
    online: bool,
    db_type: shujing_core::DbType,
    has_dbs: bool,
) -> Option<&'static str> {
    let mut act = None;
    let mut item = |ui: &mut egui::Ui, key: &'static str, label: &str| {
        if theme::menu_item_ex(ui, label, false, key == "delete", true).clicked() {
            act = Some(key);
            ui.close_menu();
        }
    };
    item(
        ui,
        "toggle",
        if online {
            ui_kit::t!("Disconnect", "断开连接")
        } else {
            ui_kit::t!("Connect", "连接")
        },
    );
    if online {
        let caps = db_type.caps();
        // 会话面板/数据字典按能力位走;数据字典覆盖全部 SQL 型
        let sql_dict = caps.schema;
        if caps.sessions {
            item(ui, "sessions", ui_kit::t!("Sessions Panel…", "会话面板…"));
        }
        if sql_dict {
            item(
                ui,
                "dict",
                ui_kit::t!("Export Data Dictionary (Markdown)…", "导出数据字典(Markdown)…"),
            );
        }
        // Redis 的查询页兼作命令通道,一并放行
        if db_type.has_query_surface() {
            item(ui, "query", ui_kit::t!("New Query", "新建查询"));
        }
        // 有库才谈得上筛选(中间件连接没有库;没加载出来时也不给一个只会报错的项)
        if has_dbs {
            item(ui, "dbfilter", ui_kit::t!("Filter Databases…", "筛选显示的库…"));
        }
        item(ui, "refresh", ui_kit::t!("Refresh", "刷新"));
        if caps.backup {
            item(ui, "backup", ui_kit::t!("Backup Database…", "备份数据库…"));
        }
        if caps.sql {
            item(ui, "importsql", ui_kit::t!("Import SQL File…", "导入 SQL 文件…"));
        }
        ui.separator();
    }
    item(ui, "edit", ui_kit::t!("Edit Connection…", "编辑连接…"));
    ui.separator();
    item(ui, "delete", ui_kit::t!("Delete Connection…", "删除连接…"));
    act
}

/// 连接行拖拽排序的会话态(egui 临时):拖起的连接 + 当前落点 + 累计位移。
/// 落点只允许同分组的行(拖拽不改变分组归属)
#[derive(Debug, Clone)]
struct ConnDrag {
    dragged: String,
    group: Option<String>,
    target: Option<String>,
    moved: f32,
}

/// DbType → 品牌图标;None = 无品牌标(字母徽标/插头兜底,见 paint_conn_mark)
pub(crate) fn db_brand(t: shujing_core::DbType) -> Option<&'static icons::DbBrand> {
    use shujing_core::DbType::*;
    Some(match t {
        Sqlite => &icons::SQLITE,
        DuckDB => &icons::DUCKDB,
        MySql => &icons::MYSQL,
        Postgres => &icons::POSTGRESQL,
        Redis => &icons::REDIS,
        Mongo => &icons::MONGODB,
        ClickHouse => &icons::CLICKHOUSE,
        Kafka => &icons::APACHEKAFKA,
        Rabbit => &icons::RABBITMQ,
        Mqtt => &icons::MQTT,
        Consul => &icons::CONSUL,
        Etcd => &icons::ETCD,
        Mssql | Nacos | Plugin => return None,
    })
}

/// 连接标识(侧栏行 / ⌘K 面板共用):品牌图标替代统一状态点。
/// 着色:自设连接色(在线)> 品牌色(在线,暗色主题用提亮变体)> 离线一律置灰;
/// 自设色优先是保住既有连接配色体系(标签/数据页色标同源)。
/// 无品牌标:Plugin = 插头图标;Mssql/Nacos = 字母徽标(离线灰底用亮字,
/// 底字同暗时字母看不清)
pub(crate) fn paint_conn_mark(
    painter: &egui::Painter,
    c: &shujing_core::ConnInfo,
    online: bool,
    center: egui::Pos2,
) {
    let p = theme::c();
    let accent = c.color.as_ref().and_then(|hex| {
        u32::from_str_radix(hex.trim_start_matches('#'), 16)
            .ok()
            .map(|v| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
    });
    let state_col = accent.filter(|_| online).unwrap_or(if online { p.green } else { p.dot_off });
    match db_brand(c.db_type) {
        Some(b) => {
            let col = accent.filter(|_| online).unwrap_or_else(|| {
                if online {
                    icons::brand_color(b, theme::is_dark())
                } else {
                    p.dot_off
                }
            });
            icons::paint_db_brand(painter, b, center, 14.0, col);
        }
        None if c.db_type == shujing_core::DbType::Plugin => {
            icons::paint_icon(painter, &icons::PLUG, center, 14.0, state_col);
        }
        None => {
            let label = if c.db_type == shujing_core::DbType::Mssql { "MS" } else { "N" };
            let fg = if online { p.bg } else { Color32::from_gray(210) };
            icons::paint_db_monogram(painter, center, 14.0, state_col, fg, label);
        }
    }
}

impl ShujingApp {
    pub fn draw_sidebar_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("sidebar")
            .default_width(220.0)
            .min_width(196.0)
            .max_width(340.0)
            .resizable(true)
            .frame(
                egui::Frame::new()
                    .fill(theme::c().panel)
                    .inner_margin(egui::Margin {
                        left: 10,
                        right: 10,
                        top: 0,
                        bottom: 8,
                    }),
            )
            .show(ctx, |ui| {
                self.draw_sidebar(ctx, ui);
                // 侧栏右缘分隔线:与标签条底线同语义,和内容区明确分层
                let r = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::pos2(r.right() + 9.5, r.top()),
                        egui::pos2(r.right() + 9.5, r.bottom()),
                    ],
                    egui::Stroke::new(1.0, theme::c().border),
                );
                // 底部渐隐:滚动内容在底缘淡出(评审:硬截断生硬,下方还有内容不可感知)
                let p = theme::c();
                let fade_h = 26.0;
                let bands = 6;
                for i in 0..bands {
                    let a = (i as f32 / bands as f32) * 210.0;
                    let band = egui::Rect::from_min_max(
                        egui::pos2(r.left(), r.bottom() - fade_h * (i + 1) as f32 / bands as f32),
                        egui::pos2(r.right(), r.bottom() - fade_h * i as f32 / bands as f32),
                    );
                    ui.painter().rect_filled(
                        band,
                        0,
                        egui::Color32::from_rgba_premultiplied(
                            (p.panel.r() as f32 * a / 255.0) as u8,
                            (p.panel.g() as f32 * a / 255.0) as u8,
                            (p.panel.b() as f32 * a / 255.0) as u8,
                            a as u8,
                        ),
                    );
                }
            });
    }

    /// 底部提示条(错误/导出结果),浮在内容区底部居中
    pub fn draw_toast(&mut self, ctx: &egui::Context) {
        if self.error_toast.is_none() {
            return;
        }
        let (msg, at) = self.error_toast.as_ref().unwrap();
        if at.elapsed().as_secs() >= 6 {
            self.error_toast = None;
            return;
        }
        let p = theme::c();
        egui::Area::new(egui::Id::new("toast"))
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -22.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.elevated)
                    .stroke(egui::Stroke::new(1.0, p.border))
                    .corner_radius(egui::CornerRadius::same(theme::radius_card() as u8))
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        // 数据库报错经常要贴去搜索/提 issue:点击 toast 复制全文
                        // (悬停本来就看得到全文,这里补上"拿到手里"的路径)
                        let resp = ui
                            .label(
                                RichText::new(icons::clip(msg, 160))
                                    .size(theme::fs_px(12.0))
                                    .color(p.text),
                            )
                            .interact(Sense::click());
                        resp.clone().tip(ui_kit::t!(
                            "Click to copy the full message",
                            "点击复制全文"
                        ));
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        if resp.clicked() {
                            ui.ctx().copy_text(msg.clone());
                        }
                    });
            });
        // 6s 到点消失只需排那一帧:按剩余时间排,别 250ms 空转——GPU 提交间隔 ≤1s
        // 会把 Metal 驱动的图形私有池(~90MB,实测)钉在峰值不回收
        let remain = std::time::Duration::from_secs(6)
            .saturating_sub(at.elapsed())
            .max(std::time::Duration::from_millis(1));
        ctx.request_repaint_after(remain);
    }

    /// 仅 debug 构建:登记一行(种类/深度/行矩形),侧栏网格的像素回归测试用;
    /// release 是空函数
    #[cfg(debug_assertions)]
    fn note_row(&mut self, kind: &'static str, depth: u8, rect: egui::Rect) {
        self.sidebar_rows.push(SidebarRow {
            kind,
            depth,
            rect,
            id: String::new(),
        });
    }
    /// 连接行专用:多带 conn_id,拖拽回归测试按它读行矩形
    #[cfg(debug_assertions)]
    fn note_conn_row(&mut self, depth: u8, rect: egui::Rect, id: &str) {
        self.sidebar_rows.push(SidebarRow {
            kind: "conn",
            depth,
            rect,
            id: id.to_string(),
        });
    }
    #[cfg(not(debug_assertions))]
    fn note_conn_row(&mut self, _depth: u8, _rect: egui::Rect, _id: &str) {}
    #[cfg(not(debug_assertions))]
    fn note_row(&mut self, _kind: &'static str, _depth: u8, _rect: egui::Rect) {}

    pub fn draw_sidebar(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        #[cfg(debug_assertions)]
        self.sidebar_rows.clear();
        let p = theme::c();
        let w = ui.available_width();

        // 表搜索(原型常驻)
        theme::search_box(
            ui,
            "side-table-search",
            &mut self.table_filter,
            ui_kit::t!("Search tables", "搜索表"),
            w,
        );
        ui.add_space(6.0);

        // 底部栏(版本+主题)固定高度,滚动区让出空间
        let bottom_bar_h = 30.0;
        egui::ScrollArea::vertical()
            .id_salt("sidebar-scroll")
            .auto_shrink([false, false])
            .max_height((ui.available_height() - bottom_bar_h).max(40.0))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let _ = ctx;

                // 工具箱组:与连接列表同一滚动容器——工具箱展开时整棵树一起滚,
                // 不再把连接挤进残余高度里各自滚动。Area 内 item_spacing.y=0,
                // 间隔全部显式(add_space 即实值);行宽用滚动区内的实际宽度
                {
                    let p = theme::c();
                    let sel_active = matches!(
                        self.tabs.get(self.active_tab).map(|t| &t.kind),
                        Some(TabKind::Tool(_))
                    );
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 28.0),
                        Sense::click(),
                    );
                    self.note_row("toolbox", 0, rect);
                    if resp.hovered() || sel_active {
                        ui.painter().rect_filled(
                            rect,
                            egui::CornerRadius::same(theme::radius_ctrl() as u8),
                            // CPUI SidebarItem:选中 muted 全填,悬停半档
                            if sel_active {
                                p.hover
                            } else {
                                theme::mix(p.hover, p.bg, 0.5)
                            },
                        );
                    }
                    icons::paint_triangle(
                        ui.painter(),
                        egui::pos2(rect.left() + tree_glyph(0), rect.center().y),
                        self.toolbox_open,
                        if resp.hovered() { p.text } else { p.text2 },
                    );
                    // 与分组头同一款行:三角 + 文字(此前多一个魔杖图标,文字比
                    // 别的顶层行靠右 16,是顶部三行对不上的源头之一)
                    ui.painter().text(
                        egui::pos2(rect.left() + tree_text(0), rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        ui_kit::t!("Toolbox", "工具箱"),
                        egui::FontId::proportional(theme::fs_px(12.0)),
                        if sel_active { p.text } else { p.text2 },
                    );
                    if resp.clicked() {
                        self.toolbox_open = !self.toolbox_open;
                    }
                    resp.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Button,
                            true,
                            ui_kit::t!("Toolbox", "工具箱").to_owned(),
                        )
                    });
                    if self.toolbox_open {
                        // 头行 → 工具行 8(原滚动区外 item_spacing 6 + add_space 2)
                        ui.add_space(8.0);
                        for (_, name, tool) in crate::toolbox::tools() {
                            let active = matches!(
                                self.tabs.get(self.active_tab).map(|t| &t.kind),
                                Some(TabKind::Tool(x)) if *x == tool
                            );
                            let tw = ui.available_width();
                            let (trect, tresp) = ui.allocate_exact_size(
                                egui::vec2(tw, theme::tree_row_h()),
                                Sense::click(),
                            );
                            self.note_row("tool", 1, trect);
                            if active || tresp.hovered() {
                                let hl = egui::Rect::from_min_max(
                                    egui::pos2(trect.left() - 4.0, trect.top() + 2.0),
                                    egui::pos2(trect.right() + 2.0, trect.bottom() - 2.0),
                                );
                                ui.painter().rect_filled(
                                    hl,
                                    egui::CornerRadius::same(theme::radius_card() as u8),
                                    if active { p.active_row } else { p.row_hover },
                                );
                            }
                            let color = if active { p.text } else { p.text2 };
                            // 工具行是叶子、没有图标:文字直接落在深度 1 的文字列
                            ui.painter().text(
                                egui::pos2(trect.left() + tree_text(1), trect.center().y),
                                egui::Align2::LEFT_CENTER,
                                name,
                                egui::FontId::proportional(theme::fs_px(12.0)),
                                color,
                            );
                            tresp.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    true,
                                    name.to_owned(),
                                )
                            });
                            if tresp.clicked() {
                                self.open_tool_tab(tool);
                            }
                            // 工具行距 6(原滚动区外 item_spacing);
                            // 末行尾随的 6 即工具箱 → 连接的顶层间隔
                            ui.add_space(6.0);
                        }
                    } else {
                        ui.add_space(6.0);
                    }
                }
                let conns = std::rc::Rc::clone(&self.conns);
                // 分组渲染:按 group 分节(可折叠,状态存 egui memory),组内保持保存顺序;
                // 未分组的连接排在全部组之后,行为与旧版一致
                let mut conn_rects: Vec<(String, Option<String>, egui::Rect)> = Vec::new();
                let mut sections: Vec<(Option<String>, Vec<&shujing_core::ConnInfo>)> = Vec::new();
                for c in conns.iter() {
                    match sections.iter_mut().find(|(g, _)| *g == c.group) {
                        Some((_, list)) => list.push(c),
                        None => sections.push((c.group.clone(), vec![c])),
                    }
                }
                sections.sort_by(|a, b| match (&a.0, &b.0) {
                    (Some(x), Some(y)) => x.cmp(y),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                });
                for (grp, list) in sections {
                    let in_group = grp.is_some();
                    if let Some(g) = grp {
                        let key = egui::Id::new(("conn-grp", g.clone()));
                        let collapsed = ui
                            .ctx()
                            .memory(|m| m.data.get_temp::<bool>(key).unwrap_or(false));
                        let (rect, resp) =
                            ui.allocate_exact_size(egui::vec2(w, 22.0), egui::Sense::click());
                        self.note_row("group", 0, rect);
                        // 与工具箱行同款:深度 0 的三角列 + 文字列
                        crate::icons::paint_triangle(
                            ui.painter(),
                            egui::pos2(rect.left() + tree_glyph(0), rect.center().y),
                            !collapsed,
                            if resp.hovered() { p.text } else { p.muted },
                        );
                        let name_w = {
                            let name_g = ui.painter().layout_no_wrap(
                                g.clone(),
                                egui::FontId::proportional(theme::fs_px(12.0)),
                                p.text2,
                            );
                            let w = name_g.size().x;
                            ui.painter().galley(
                                egui::pos2(
                                    rect.left() + tree_text(0),
                                    rect.center().y - name_g.size().y / 2.0,
                                ),
                                name_g,
                                p.text2,
                            );
                            w
                        };
                        let cnt_g = ui.painter().layout_no_wrap(
                            format!("· {}", list.len()),
                            egui::FontId::proportional(theme::fs_px(10.5)),
                            p.muted,
                        );
                        ui.painter().galley(
                            egui::pos2(
                                rect.left() + tree_text(0) + name_w + 6.0,
                                rect.center().y - cnt_g.size().y / 2.0,
                            ),
                            cnt_g,
                            p.muted,
                        );
                        resp.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                true,
                                format!("{g} · {}", list.len()),
                            )
                        });
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            ui.ctx().memory_mut(|m| {
                                let cur = m.data.get_temp::<bool>(key).unwrap_or(false);
                                m.data.insert_temp(key, !cur);
                            });
                        }
                        if collapsed {
                            ui.add_space(6.0);
                            continue;
                        }
                        ui.add_space(4.0);
                    }
                    // 组内连接比未分组连接深一级;不再用 ui.indent(它画的参考线
                    // 与网格无关,且子树不吃这个缩进——库头会跑到父连接左边)
                    let depth = if in_group { 1 } else { 0 };
                    for c in list {
                        let cid = c.id.clone();
                        ui.push_id(("connblk", &cid), |ui| {
                            self.draw_conn_block(ui, &cid, c, depth, &mut conn_rects);
                        });
                        ui.add_space(6.0);
                    }
                }
                // 本帧行矩形表:拖拽落位按松手坐标在此表内找目标行
                ui.memory_mut(|m| {
                    m.data
                        .insert_temp(egui::Id::new("conn-drag-rects"), conn_rects.clone())
                });
                if self.conns.is_empty() {
                    ui.add_space(20.0);
                    ui.label(
                        RichText::new(ui_kit::t!(
                            "No connections yet\nClick \"New Connection\" in the toolbar to add one",
                            "还没有连接\n点击顶部「新建连接」添加数据库"
                        ))
                            .size(theme::fs_px(12.0))
                            .color(p.muted),
                    );
                }
            });

        // 底部栏:版本号(有新版时变成可点的下载入口)。外观切换只在顶部工具栏
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            // 版本号;有新版时变为可点链接(打开 Release 页)
            let upd = self.update_available.clone();
            if let Some((tag, url)) = upd {
                let btn = ui.button(RichText::new(format!("{} {tag}", ui_kit::t!("Update:", "新版本:"))).size(theme::fs_px(10.5)));
                let clicked = btn.clicked();
                btn.tip(ui_kit::t!(
                    "New version available, click to open the download page",
                    "有新版本,点击打开下载页"
                ));
                if clicked {
                    let _ = ui.ctx().open_url(egui::output::OpenUrl::new_tab(url));
                }
            } else {
                ui.label(
                    RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .size(theme::fs_px(10.5))
                        .color(p.muted),
                );
            }
        });
    }

    /// 连接行。`depth`:未分组 0、分组内 1;它下面的库/表子树从这个深度往下排
    fn draw_conn_block(
        &mut self,
        ui: &mut egui::Ui,
        conn_id: &str,
        c: &shujing_core::ConnInfo,
        depth: u8,
        conn_rects: &mut Vec<(String, Option<String>, egui::Rect)>,
    ) {
        let p = theme::c();
        let online = self.trees.get(&c.id).map(|t| t.online).unwrap_or(false);
        let w = ui.available_width();
        // 整行可点可拖(右键菜单需要可点;拖拽 = 在同分组内排序,见下方拖拽块)
        let (rect, row_resp) = ui.allocate_exact_size(egui::vec2(w, 28.0), Sense::click_and_drag());
        self.note_conn_row(depth, rect, conn_id);
        conn_rects.push((conn_id.to_string(), c.group.clone(), rect));
        let painter = ui.painter().clone();
        // 连接标识占图标列(品牌图标 / 字母徽标 / 插头;着色与兜底规则见 paint_conn_mark)
        paint_conn_mark(
            &painter,
            c,
            online,
            egui::pos2(rect.left() + tree_glyph(depth), rect.center().y),
        );
        // 同一行里不同字号的文字统一按基线排,而不是各自垂直居中
        let baseline = rect.center().y + 5.0;
        let name_font = egui::FontId::proportional(theme::fs_px(12.0));
        let text_x = rect.left() + tree_text(depth);
        // 行内只留 状态点+名字+权限徽标(Navicat/TablePlus 式克制):
        // 版本号不再行内展示(PG 完整串 170pt 曾与名字叠印),进 hover tooltip;
        // 名字预留只给徽标链+悬停漏斗位
        let name_galley = icons::text_galley(
            &painter,
            c.name.clone(),
            name_font,
            Color32::PLACEHOLDER,
            (rect.width() - tree_text(depth) - 64.0).max(60.0),
        );
        painter.galley(
            egui::pos2(
                text_x,
                baseline - icons::baseline_top(&name_galley, theme::fs_px(12.0)),
            ),
            name_galley.clone(),
            if online { p.text } else { p.text2 },
        );
        // 名字右侧的徽标链(权限 chip / SQLite 徽标):x 依次右移,避免互相压字
        let mut badge_x = text_x + name_galley.size().x + 6.0;
        let perm = c.perm();
        if perm != shujing_core::Perm::Full {
            let (label, width) = if perm == shujing_core::Perm::ReadOnly {
                (ui_kit::t!("Read-only", "只读"), 34.0)
            } else {
                (ui_kit::t!("DML", "DML"), 32.0)
            };
            let chip = egui::Rect::from_center_size(
                egui::pos2(badge_x + 17.0, rect.center().y),
                egui::vec2(width, 15.0),
            );
            painter.rect_filled(chip, egui::CornerRadius::same(theme::radius_small() as u8), theme::tint(theme::c().orange, 40));
            painter.text(
                chip.center(),
                egui::Align2::CENTER_CENTER,
                label,
                theme::bold(9.0),
                theme::c().orange,
            );
            badge_x = chip.right() + 6.0;
        }
        if matches!(
            c.db_type,
            shujing_core::DbType::Sqlite | shujing_core::DbType::DuckDB
        ) {
            let label = match c.db_type {
                shujing_core::DbType::DuckDB => "DuckDB",
                _ => "SQLite",
            };
            let sg = painter.layout_no_wrap(
                label.to_owned(),
                egui::FontId::proportional(theme::fs_px(11.5)),
                Color32::PLACEHOLDER,
            );
            painter.galley(
                egui::pos2(
                    badge_x,
                    baseline - icons::baseline_top(&sg, 11.5),
                ),
                sg,
                p.muted,
            );
        }
        // 名字热区:文字前 5px 到文字后 7px(离线时点它连接;悬停提示与右键菜单也挂这里)
        let name_rect = egui::Rect::from_min_size(
            egui::pos2(text_x - 5.0, rect.top()),
            egui::vec2(name_galley.size().x + 12.0, rect.height()),
        );
        let name_resp = ui.allocate_rect(name_rect, Sense::click_and_drag());
        // 版本等元信息并入悬停提示(行内不再展示,保持列表克制)
        let ver_line = self
            .trees
            .get(&c.id)
            .map(|t| t.version.clone())
            .filter(|v| !v.is_empty() && online);
        let tip = if online {
            let base = ui_kit::t!(
                "Connected · right-click: disconnect/edit/delete",
                "已连接 · 右键:断开/编辑/删除"
            );
            match &ver_line {
                Some(v) => format!("{v}\n{base}"),
                None => base.to_string(),
            }
        } else {
            ui_kit::t!(
                "Offline · click to connect, right-click for more actions",
                "离线 · 点击连接,右键更多操作"
            )
            .to_string()
        };
        name_resp.clone().tip(tip);
        // 只有离线时点击才连接;在线时点击不做任何事(防止误触断开)
        if name_resp.clicked() && !online {
            self.toggle_connect(c);
        }

        // 连接操作的右键菜单同时挂在整行和名字上:名字是行内上层控件,只挂行的话正好
        // 点在名字上反而不出菜单;只挂名字则点到行内空白没反应(此前就是这样,与库行/
        // 表行也不一致)。菜单只回动作名,动作在菜单外执行
        let has_dbs = self
            .trees
            .get(&c.id)
            .map(|t| !t.databases.is_empty())
            .unwrap_or(false);
        let act = std::cell::Cell::new(None);
        for resp in [row_resp.clone(), name_resp.clone()] {
            let _ = resp.context_menu(|ui| {
                if let Some(a) = conn_context_menu(ui, online, c.db_type, has_dbs) {
                    act.set(Some(a));
                }
            });
        }
        let menu_act: Option<&'static str> = act.get();
        match menu_act {
            Some("toggle") => self.toggle_connect(c),
            Some("sessions") => self.open_sessions(&c.id),
            Some("dict") => self.export_dictionary_for(&c.id),
            Some("backup") => self.open_backup(conn_id),
            Some("query") => self.open_query_tab(Some(conn_id.to_string())),
            Some("dbfilter") => self.open_db_filter(conn_id),
            Some("refresh") => {
                // 重拉库列表 + 当前展开库的表(展开库的表不会随 DatabasesLoaded 自动刷新)
                let tx = self.event_tx.clone();
                let service = self.service.clone();
                let cid = conn_id.to_string();
                let expanded = self
                    .trees
                    .get(conn_id)
                    .and_then(|t| t.expanded_db.clone());
                crate::net::spawn(async move {
                    let databases = service.list_databases(&cid).await.unwrap_or_default();
                    let _ = tx.send(BgEvent::DatabasesLoaded {
                        conn_id: cid.clone(),
                        databases,
                    });
                    if let Some(db) = expanded {
                        let tables = service.list_tables(&cid, Some(db.clone())).await;
                        let _ = tx.send(BgEvent::TablesLoaded {
                            conn_id: cid,
                            database: Some(db),
                            tables: tables.unwrap_or_default(),
                        });
                    }
                });
            }
            Some("importsql") => self.import_sql_file(conn_id),
            Some("edit") => self.conn_modal = Some(ConnModal::from_conn(c)),
            Some("delete") => {
                // 断开连接有脏标签确认,删除更应明示:会一并丢弃未保存修改
                let dirty_hint = if self.conn_has_dirty_tabs(&c.id) {
                    ui_kit::t!(
                        "\nNote: this connection has unsaved changes that will be discarded on delete.",
                        "\n注意:该连接有未保存的修改,删除后将一并丢弃。"
                    )
                } else {
                    ""
                };
                self.open_confirm(
                    &c.id.clone(),
                    None,
                    ui_kit::t!("Delete Connection", "删除连接"),
                    &ui_kit::tf!("Delete connection \"{}\" and its configuration?{}\nEnter the connection name to confirm:", "删除连接「{}」及其配置?{}\n输入连接名以确认:", c.name, dirty_hint),
                    Some(c.name.clone()),
                    String::new(),
                );
                if let Some(cf) = self.confirm.as_mut() {
                    cf.action = Some(format!("delete-conn:{}", c.id));
                }
            }
            _ => {}
        }
        // 库筛选快捷入口:漏斗只在悬停或筛选激活时出现(常驻=行内又一处噪音;
        // 筛选激活用 accent 色常驻提示,平时让位给干净的名字行)
        let filter_db_avail = online && has_dbs;
        if filter_db_avail {
            let frec = egui::Rect::from_center_size(
                egui::pos2(rect.right() - 12.0, rect.center().y),
                egui::vec2(20.0, 20.0),
            );
            let fres = ui.interact(frec, egui::Id::new(("db-filter-btn", &c.id)), Sense::click());
            let has_filter = self.trees.get(&c.id).map(|t| {
                t.visible_dbs
                    .as_ref()
                    .map(|v| v.len() < t.databases.len())
                    .unwrap_or(false)
            }) == Some(true);
            if has_filter || fres.hovered() {
                let fcol = if has_filter { p.accent } else { p.text };
                icons::funnel_glyph(ui.painter(), frec.center(), fcol);
            }
            fres.clone().tip(if has_filter {
                ui_kit::t!("Databases filtered · click to adjust", "已筛选库 · 点击调整")
            } else {
                ui_kit::t!("Filter Databases", "筛选显示的库")
            });
            if fres.clicked() {
                self.open_db_filter(&c.id);
            }
        }
        let cid = c.id.clone();
        self.draw_tree(ui, &cid, online, depth);

        // ---- 拖拽排序(同分组内):按下源行拖到目标行,松手落位。
        // 会话态存 egui 临时(拖起 → 移动中每帧更新落点 → 松手重排并落盘)。
        // 手势教训来自标签栏(v0.12.6):位移不足阈值不算拖,松手即清,点击
        // 与拖拽由 egui 自己分离(拖过的行 click 不触发)
        let drag_key = egui::Id::new("conn-drag-session");
        let rects_key = egui::Id::new("conn-drag-rects");
        // 无条件加载:任何行都可能成为落点(此前过滤"目标已是自己",
        // 拖起后其它行永远看不到会话,落点永远不更新)
        let mut session = ui.memory(|m| m.data.get_temp::<ConnDrag>(drag_key));
        // 名字是行内的上层控件:按在名字上也要能拖(与行取"或")
        let drag_started = row_resp.drag_started() || name_resp.drag_started();
        let drag_delta = if name_resp.dragged() {
            name_resp.drag_delta()
        } else {
            row_resp.drag_delta()
        };
        let drag_stopped = row_resp.drag_stopped() || name_resp.drag_stopped();
        if drag_started {
            ui.memory_mut(|m| {
                m.data.insert_temp(
                    drag_key,
                    ConnDrag {
                        dragged: conn_id.to_string(),
                        group: c.group.clone(),
                        target: None,
                        moved: 0.0,
                    },
                )
            });
        }
        if let Some(d) = session.as_mut() {
            if d.dragged == conn_id {
                d.moved += drag_delta.length();
                // 累计位移写回 memory:落点行的阈值判断(moved > 8)读的是 memory
                // 里的会话,不写回则永远 0,拖拽永远不落位
                let snapshot = d.clone();
                ui.memory_mut(|m| m.data.insert_temp(drag_key, snapshot));
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
            if drag_stopped {
                // 落位按松手坐标定目标(行矩形表是上一帧全量收集的;悬停指示线
                // 只做过程反馈,不作为落位依据——指针瞬移/无中间帧也能正确落位)
                let mut target = d.target.clone();
                if target.is_none() && d.moved > 8.0 {
                    let rects = ui.memory(|m| {
                        m.data
                            .get_temp::<Vec<(String, Option<String>, egui::Rect)>>(rects_key)
                    })
                    .unwrap_or_default();
                    if let Some(pt) = ui.input(|i| i.pointer.latest_pos()) {
                        target = rects
                            .iter()
                            .find(|(_, g, r)| *g == d.group && r.contains(pt) && r != &rect)
                            .map(|(id, _, _)| id.clone());
                    }
                }
                let should_reorder = d.moved > 8.0
                    && target.as_deref() != Some(conn_id)
                    && target.is_some();
                if should_reorder {
                    let t = target.unwrap();
                    let list = self
                        .service
                        .reorder_connections(&self.conns, conn_id, &t)
                        .unwrap_or_else(|_| (*self.conns).clone());
                    self.conns = std::rc::Rc::new(list);
                }
                ui.memory_mut(|m| m.data.remove::<ConnDrag>(drag_key));
                session = None;
            }
        }
        if let Some(d) = &session {
            // 落点:指针悬在哪条同分组的行上(源行自身不算);指示线画在目标行顶缘
            if let Some(pt) = ui.input(|i| i.pointer.latest_pos()) {
                if d.group == c.group
                    && d.dragged != conn_id
                    && rect.contains(pt)
                    && d.moved > 8.0
                {
                    ui.memory_mut(|m| {
                        if let Some(mut cur) = m.data.get_temp::<ConnDrag>(drag_key) {
                            cur.target = Some(conn_id.to_string());
                            m.data.insert_temp(drag_key, cur);
                        }
                    });
                    ui.painter().line_segment(
                        [egui::pos2(rect.left(), rect.top() + 0.5), egui::pos2(rect.right(), rect.top() + 0.5)],
                        egui::Stroke::new(2.0, p.accent),
                    );
                }
            }
        }
    }

    /// 侧栏树可见行判定(表 + 中间件控制台伪条目);视图/程序对象走各自分组。
    /// 此前同一长谓词在 draw_tree 里抄了三遍
    fn is_tree_row(m: &shujing_core::TableMeta) -> bool {
        m.kind == "table"
            || m.kind.starts_with("redis-db:")
            || m.kind.starts_with("kafka-console:")
            || m.kind.starts_with("rabbit-console:")
            || m.kind.starts_with("mqtt-console")
            || m.kind.starts_with("kv-console:")
    }

    /// 连接下的库/表子树。`depth` 是连接行的深度(未分组 0 / 分组内 1):
    /// 库头 = depth+1,表行与对象组 = depth+2,组里的视图/程序对象 = depth+3
    fn draw_tree(&mut self, ui: &mut egui::Ui, conn_id: &str, online: bool, depth: u8) {
        if !online {
            return;
        }
        // 只克隆轻量字段。此前整棵 tables_by_db 深克隆(每个库的全部表元数据),
        // 千表库下每帧几千次分配;展开库的行数据按需收集(名/类/属主三元组)
        let Some((mut databases, expanded, loading)) = self.trees.get(conn_id).map(|t| {
            (
                t.databases.clone(),
                t.expanded_db.clone(),
                t.loading,
            )
        }) else {
            return;
        };
        // 库筛选:只显示勾选的库
        if let Some(visible) = self
            .trees
            .get(conn_id)
            .and_then(|t| t.visible_dbs.clone())
        {
            databases.retain(|db| visible.contains(db));
        }
        let filter = self.table_filter.to_lowercase();
        let searching = !filter.is_empty();

        if searching {
            // 搜索:跨库收集匹配 (库, 名, 类),借树只读收集、画行可变,两段分开
            let mut matched: Vec<(String, String, String)> = Vec::new();
            for db in &databases {
                if let Some(tables) = self
                    .trees
                    .get(conn_id)
                    .and_then(|t| t.tables_by_db.get(db))
                {
                    for m in tables {
                        if m.name.to_lowercase().contains(&filter) {
                            matched.push((db.clone(), m.name.clone(), m.kind.clone()));
                        }
                    }
                }
            }
            let shown = matched.len();
            let mut idx = 0usize;
            while idx < matched.len() {
                let db = matched[idx].0.clone();
                ui.add_space(2.0);
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), Sense::hover());
                self.note_row("searchdb", depth + 1, rect);
                let db_str = db.clone();
                ui.painter().text(
                    egui::pos2(rect.left() + tree_text(depth + 1), rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    db_str,
                    egui::FontId::proportional(theme::fs_px(12.0)),
                    theme::c().muted,
                );
                while idx < matched.len() && matched[idx].0 == db {
                    let (_, name, kind) = matched[idx].clone();
                    ui.push_id(("tblrow", conn_id, &db, &name), |ui| {
                        self.draw_table_row(ui, conn_id, &db, &name, &kind, depth + 2);
                    });
                    idx += 1;
                }
            }
            if shown == 0 {
                ui.add_space(8.0);
                // 未展开的库表清单未加载,搜索够不到:明示而不是谎报"无匹配"
                let unloaded = databases.iter().any(|d| {
                    self.trees
                        .get(conn_id)
                        .map(|t| !t.tables_by_db.contains_key(d))
                        .unwrap_or(false)
                });
                let hint = if unloaded {
                    ui_kit::t!(
                        "No matching tables (only loaded databases are searched; expand other databases in the tree to widen the search)",
                        "无匹配表(仅搜索已加载的库;在树中展开其余库可扩大范围)"
                    )
                } else {
                    ui_kit::t!("No matching tables", "无匹配表")
                };
                ui.label(RichText::new(hint).size(theme::fs_px(12.0)).color(theme::c().muted));
            }
            return;
        }

        for db in databases {
            let is_open = expanded.as_deref() == Some(db.as_str());
            if is_open {
                // 展开库的行数据:(名, 类, 属主)。只收集这一个库,其余库只画收起行
                let entries: Vec<(String, String, Option<String>)> = self
                    .trees
                    .get(conn_id)
                    .and_then(|t| t.tables_by_db.get(&db))
                    .map(|tables| {
                        tables
                            .iter()
                            .map(|m| (m.name.clone(), m.kind.clone(), m.owner.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                let table_count = entries.iter().filter(|(_, k, _)| Self::is_tree_row_kind(k)).count();
                ui.push_id(("dbhdr", conn_id, &db), |ui| {
                self.draw_db_header(ui, conn_id, &db, loading, table_count, depth + 1);
            });
                for (name, kind, _) in &entries {
                    if Self::is_tree_row_kind(kind) {
                        ui.push_id(("tblrow", conn_id, &db, name), |ui| {
                                    self.draw_table_row(ui, conn_id, &db, name, kind, depth + 2);
                                });
                    }
                }
                let view_open_key = format!("{db}|view");
                let prog_open_key = format!("{db}|prog");
                let views: Vec<&(String, String, Option<String>)> = entries
                    .iter()
                    .filter(|(_, k, _)| k == "view")
                    .collect();
                if !views.is_empty() {
                    let open = self
                        .trees
                        .get(conn_id)
                        .and_then(|t| t.groups_open.get(&view_open_key).copied())
                        .unwrap_or(false);
                    ui.push_id(("grp", conn_id, &view_open_key), |ui| {
                    self.draw_group_header(ui, conn_id, &view_open_key, ui_kit::t!("Views", "视图"), views.len(), open, depth + 2);
                });
                    if open {
                        for (name, kind, _) in views {
                            ui.push_id(("tblrow", conn_id, &db, name), |ui| {
                                self.draw_table_row(ui, conn_id, &db, name, kind, depth + 3);
                            });
                        }
                    }
                }
                let progs: Vec<&(String, String, Option<String>)> = entries
                    .iter()
                    .filter(|(_, k, _)| matches!(k.as_str(), "trigger" | "function" | "procedure"))
                    .collect();
                if !progs.is_empty() {
                    let open = self
                        .trees
                        .get(conn_id)
                        .and_then(|t| t.groups_open.get(&prog_open_key).copied())
                        .unwrap_or(false);
                    ui.push_id(("grp", conn_id, &prog_open_key), |ui| {
                    self.draw_group_header(ui, conn_id, &prog_open_key, ui_kit::t!("Program Objects", "程序对象"), progs.len(), open, depth + 2);
                });
                    if open {
                        for (name, kind, owner) in progs {
                            ui.push_id(("progrow", conn_id, &db, name, kind), |ui| {
                                self.draw_prog_row(ui, conn_id, &db, name, kind, owner.as_deref(), depth + 3);
                            });
                        }
                    }
                }
                ui.add_space(6.0);
            } else {
                ui.push_id(("dbcol", conn_id, &db), |ui| {
                self.draw_db_collapsed(ui, conn_id, &db, depth + 1);
            });
            }
        }
    }

    /// is_tree_row 的字符串版(行数据已收集成 kind 字符串)
    fn is_tree_row_kind(kind: &str) -> bool {
        kind == "table"
            || kind.starts_with("redis-db:")
            || kind.starts_with("kafka-console:")
            || kind.starts_with("rabbit-console:")
            || kind.starts_with("mqtt-console")
            || kind.starts_with("kv-console:")
    }

    /// 对象分组头(chevron + 标签 + 数量;程序对象组带"＋新建")
    #[allow(clippy::too_many_arguments)]
    fn draw_group_header(
        &mut self,
        ui: &mut egui::Ui,
        conn_id: &str,
        open_key: &str,
        label: &str,
        count: usize,
        open: bool,
        depth: u8,
    ) {
        let p = theme::c();
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), Sense::click());
        self.note_row("objgroup", depth, rect);
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(theme::radius_ctrl() as u8), p.row_hover);
        }
        // 与同级的表行共用图标列/文字列(表行放图标,这里放三角)
        icons::paint_triangle(
            ui.painter(),
            egui::pos2(rect.left() + tree_glyph(depth), rect.center().y),
            open,
            if resp.hovered() { p.text2 } else { p.muted },
        );
        let g = ui.painter().layout_no_wrap(
            format!("{label} {count}"),
            egui::FontId::proportional(theme::fs_px(12.0)),
            Color32::PLACEHOLDER,
        );
        ui.painter().galley(
            egui::pos2(rect.left() + tree_text(depth), rect.center().y - g.size().y / 2.0),
            g,
            p.muted,
        );
        let mut plus_clicked = false;
        // 程序对象组:＋ 新建对象(菜单直接开模板)
        if open_key.ends_with("|prog") {
            let plus_rect = egui::Rect::from_center_size(
                egui::pos2(rect.right() - 14.0, rect.center().y),
                egui::vec2(22.0, 22.0),
            );
            let mut picked: Option<&'static str> = None;
            // 自绘小图标触发器 + popup_below_widget:原生 menu_button 是带底描边的
            // 按钮,和全站工具按钮(悬停垫底、无边框)两张皮
            let popup_id = egui::Id::new(("prog-plus", conn_id));
            let plus_resp = ui.interact(
                plus_rect,
                egui::Id::new(("prog-plus-btn", conn_id)),
                egui::Sense::click(),
            );
            let plus_hot = plus_resp.hovered() || ui.memory(|m| m.is_popup_open(popup_id));
            if plus_hot {
                ui.painter().rect_filled(
                    plus_rect,
                    egui::CornerRadius::same(theme::radius_small() as u8),
                    p.hover,
                );
            }
            crate::icons::paint_icon(
                ui.painter(),
                &ui_kit::lucide::PLUS,
                plus_rect.center(),
                12.0,
                if plus_hot { p.text } else { p.muted },
            );
            plus_resp.clone().tip(ui_kit::t!("New Object (template)", "新建对象(模板)"));
            plus_resp.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    &ui_kit::t!("New Object (template)", "新建对象(模板)"),
                )
            });
            if plus_resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(popup_id));
            }
            if ui.memory(|m| m.is_popup_open(popup_id)) {
                let _ = egui::popup_below_widget(
                    ui,
                    popup_id,
                    &plus_resp,
                    egui::PopupCloseBehavior::CloseOnClick,
                    |ui| {
                        ui.set_min_width(120.0);
                        for (kind, label) in [
                            ("trigger", ui_kit::t!("Triggers", "触发器")),
                            ("procedure", ui_kit::t!("Stored Procedures", "存储过程")),
                            ("function", ui_kit::t!("Functions", "函数")),
                            ("view", ui_kit::t!("Views", "视图")),
                        ] {
                            if theme::menu_item(ui, label).clicked() {
                                picked = Some(kind);
                                ui.close_menu();
                            }
                        }
                    },
                );
            }
            plus_clicked = plus_resp.clicked();
            if let Some(kind) = picked {
                self.open_query_tab(Some(conn_id.to_string()));
                let idx = self.tabs.len() - 1;
                if let Some(t) = self.tabs.get_mut(idx) {
                    if let crate::app::TabKind::Query(q) = &mut t.kind {
                        q.sql = object_template(kind);
                    }
                }
            }
        }
        if resp.clicked() && !plus_clicked {
            if let Some(tree) = self.trees.get_mut(conn_id) {
                let next = !open;
                tree.groups_open.insert(open_key.to_string(), next);
            }
        }
    }

    /// 程序对象行(触发器/函数/过程):点击看 DDL,右键 删除
    #[allow(clippy::too_many_arguments)]
    fn draw_prog_row(
        &mut self,
        ui: &mut egui::Ui,
        conn_id: &str,
        db: &str,
        name: &str,
        kind: &str,
        owner: Option<&str>,
        depth: u8,
    ) {
        let p = theme::c();
        let active = self
            .tabs
            .get(self.active_tab)
            .map(|t| matches!(&t.kind, crate::app::TabKind::Ddl(d) if d.conn_id == conn_id && d.name == name))
            .unwrap_or(false);
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), theme::tree_row_h()),
            Sense::click(),
        );
        self.note_row("prog", depth, rect);
        let hl = egui::Rect::from_min_max(
            egui::pos2(rect.left() - 4.0, rect.top() + 2.0),
            egui::pos2(rect.right() + 2.0, rect.bottom() - 2.0),
        );
        if active {
            ui.painter()
                .rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.active_row);
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.row_hover);
        }
        let g = icons::text_galley(
            ui.painter(),
            name.to_string(),
            egui::FontId::proportional(theme::fs_px(12.0)),
            Color32::PLACEHOLDER,
            // 右侧留给类型标签(最宽 PROC ≈22)+ 8px 边距 + 4px 间隔
            rect.width() - tree_text(depth) - 34.0,
        );
        // 程序对象行没有图标:文字直接落在自己深度的文字列
        ui.painter().galley(
            egui::pos2(rect.left() + tree_text(depth), rect.center().y - g.size().y / 2.0),
            g,
            if active || resp.hovered() {
                p.text
            } else {
                p.text2
            },
        );
        let tag = match kind {
            "trigger" => "TRG",
            "procedure" => "PROC",
            _ => "FN",
        };
        ui.painter().text(
            egui::pos2(rect.right() - 8.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            tag,
            theme::bold(8.5),
            p.muted,
        );
        let menu_id = egui::Id::new(format!("progmenu-{conn_id}-{db}-{name}"));
        let _ = resp.clone().context_menu(|ui| {
            if theme::menu_item(ui, &ui_kit::t!("View DDL", "查看 DDL")).clicked() {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "ddl".to_string()));
                ui.close_menu();
            }
            if theme::menu_item(ui, &ui_kit::t!("Delete Object…", "删除对象…")
)                .clicked()
            {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "drop".to_string()));
                ui.close_menu();
            }
        });
        if resp.clicked() {
            self.open_ddl(conn_id, Some(db.to_string()), kind, name);
        }
        let action: Option<String> = ui.ctx().memory(|m| m.data.get_temp::<String>(menu_id));
        if let Some(act) = action {
            ui.ctx()
                .memory_mut(|m| m.data.remove_temp::<String>(menu_id));
            if act == "ddl" {
                self.open_ddl(conn_id, Some(db.to_string()), kind, name);
            } else if act == "drop" {
                let is_pg = self
                    .conns
                    .iter()
                    .any(|c| c.id == conn_id && c.db_type == shujing_core::DbType::Postgres);
                // PG 的 DROP TRIGGER 强制要求 ON <所属表>
                if kind == "trigger" && is_pg {
                    let Some(owner) = owner else {
                        let msg = ui_kit::tf!("Cannot determine the owning table of trigger {name}, cannot generate DROP", "无法确定触发器 {name} 的所属表,不能生成 DROP");
                        self.toast_error(msg);
                        return;
                    };
                    let mysql = crate::app::mysql_quote(&self.conns, conn_id);
                    let ident = crate::app::quote_ident_by(name, mysql);
                    let tbl = crate::app::quote_ident_by(owner, mysql);
                    self.open_confirm(
                        conn_id,
                        Some(db),
                        ui_kit::t!("Delete Object", "删除对象"),
                        &ui_kit::tf!("Delete trigger {name} (owned table {owner})? This action cannot be undone!\nEnter the object name to confirm:", "删除触发器 {name}(所属表 {owner})?此操作不可恢复!\n输入对象名以确认:"),
                        Some(name.to_string()),
                        format!("DROP TRIGGER IF EXISTS {ident} ON {tbl};"),
                    );
                    return;
                }
                let stmt = match kind {
                    "trigger" => format!("DROP TRIGGER IF EXISTS {{v}};"),
                    "procedure" => format!("DROP PROCEDURE IF EXISTS {{v}};"),
                    _ => format!("DROP FUNCTION IF EXISTS {{v}};"),
                };
                let stmt = stmt.replace(
                    "{v}",
                    &crate::app::quote_ident_by(
                        name,
                        crate::app::mysql_quote(&self.conns, conn_id),
                    ),
                );
                self.open_confirm(
                    conn_id,
                    Some(db),
                    ui_kit::t!("Delete Object", "删除对象"),
                    &ui_kit::tf!("Delete {name}? This action cannot be undone!\nEnter the object name to confirm:", "删除 {name}?此操作不可恢复!\n输入对象名以确认:"),
                    Some(name.to_string()),
                    stmt,
                );
            }
        }
    }

    /// 展开的库:chevron 与粗体库名,右侧表数量
    fn draw_db_header(
        &mut self,
        ui: &mut egui::Ui,
        conn_id: &str,
        db: &str,
        loading: bool,
        count: usize,
        depth: u8,
    ) {
        let p = theme::c();
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::click());
        self.note_row("db", depth, rect);
        // 常态底色锚点(比背景亮半级):库头是层级锚,表行靠缩进+轨道线归属其下
        ui.painter().rect_filled(rect, egui::CornerRadius::same(7), p.panel);
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(7), p.row_hover);
        }
        let chev = egui::Rect::from_center_size(
            egui::pos2(rect.left() + tree_glyph(depth), rect.center().y),
            Vec2::splat(12.0),
        );
        icons::paint_triangle(
            ui.painter(),
            chev.center(),
            true,
            if resp.hovered() { p.text } else { p.text2 },
        );
        let baseline = rect.center().y + 4.5;
        let f = egui::FontId::proportional(theme::fs_px(12.0));
        let g = icons::text_galley(
            ui.painter(),
            db.to_string(),
            f,
            Color32::PLACEHOLDER,
            rect.width() - tree_text(depth) - 48.0,
        );
        ui.painter().galley(
            egui::pos2(
                rect.left() + tree_text(depth),
                baseline - icons::baseline_top(&g, theme::fs_px(12.0)),
            ),
            g,
            p.text,
        );
        if loading {
            let sp = egui::Rect::from_center_size(
                egui::pos2(rect.right() - 12.0, rect.center().y),
                Vec2::splat(12.0),
            );
            ui.put(sp, egui::Spinner::new().size(theme::fs_px(11.0)));
        } else {
            let t = format!("{count}");
            let g = ui.painter().layout_no_wrap(
                t,
                egui::FontId::proportional(theme::fs_px(11.0)),
                Color32::PLACEHOLDER,
            );
            ui.painter().galley(
                egui::pos2(
                    rect.right() - g.size().x - 2.0,
                    baseline - icons::baseline_top(&g, 11.0),
                ),
                g,
                p.muted,
            );
        }
        let mut new_table = false;
        let mut er = false;
        let mut export_full = false;
        let mut export_schema = false;
        let mut refresh_tables = false;
        let _ = resp.clone().context_menu(|ui| {
            if theme::menu_item(ui, &ui_kit::t!("New Table…", "新建表…")).clicked() {
                new_table = true;
                ui.close_menu();
            }
            if theme::menu_item(ui, &ui_kit::t!("View ER Diagram", "查看 ER 图")
)                .clicked()
            {
                er = true;
                ui.close_menu();
            }
            ui.separator();
            if theme::menu_item(ui, &ui_kit::t!(
                    "Export Database SQL (Schema+Data)",
                    "导出数据库 SQL(结构+数据)"
                )
)                .clicked()
            {
                export_full = true;
                ui.close_menu();
            }
            if theme::menu_item(ui, &ui_kit::t!(
                    "Export Database SQL (Schema Only)",
                    "导出数据库 SQL(仅结构)"
                )
)                .clicked()
            {
                export_schema = true;
                ui.close_menu();
            }
            if theme::menu_item(ui, &ui_kit::t!("Refresh Table List", "刷新表列表")
)                .clicked()
            {
                refresh_tables = true;
                ui.close_menu();
            }
        });
        if er {
            self.open_er(conn_id, Some(db.to_string()));
        }
        if export_full {
            self.export_database_sql_file(conn_id, db, true);
        }
        if export_schema {
            self.export_database_sql_file(conn_id, db, false);
        }
        if refresh_tables {
            self.reload_tables(conn_id, db);
            return;
        }
        if new_table {
            self.open_designer(conn_id, None, Some(db.to_string()));
            return;
        }
        if resp.clicked() {
            self.toggle_database(conn_id, db);
        }
        let _ = resp.tip(ui_kit::t!("Collapse/Expand", "收起/展开"));
    }

    /// 收起的库:缩进对齐表行,chevron + 粗体库名
    fn draw_db_collapsed(&mut self, ui: &mut egui::Ui, conn_id: &str, db: &str, depth: u8) {
        let p = theme::c();
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), theme::tree_row_h()),
            Sense::click(),
        );
        self.note_row("dbcol", depth, rect);
        if resp.hovered() {
            let hl = egui::Rect::from_min_max(
                egui::pos2(rect.left() - 4.0, rect.top() + 2.0),
                egui::pos2(rect.right() + 2.0, rect.bottom() - 2.0),
            );
            ui.painter()
                .rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.row_hover);
        }
        icons::paint_triangle(
            ui.painter(),
            egui::pos2(rect.left() + tree_glyph(depth), rect.center().y),
            false,
            if resp.hovered() { p.text } else { p.text2 },
        );
        let baseline = rect.center().y + 4.5;
        let g = icons::text_galley(
            ui.painter(),
            db.to_string(),
            egui::FontId::proportional(theme::fs_px(12.0)),
            Color32::PLACEHOLDER,
            rect.width() - tree_text(depth) - 48.0,
        );
        ui.painter().galley(
            egui::pos2(
                rect.left() + tree_text(depth),
                baseline - icons::baseline_top(&g, theme::fs_px(12.0)),
            ),
            g,
            if resp.hovered() { p.text } else { p.text2 },
        );
        // 表清单没加载过的库不显示数字:此前一律显示 0,看着像"这个库没有表"
        let count = self
            .trees
            .get(conn_id)
            .and_then(|t| t.tables_by_db.get(db))
            .map(|v| {
                v.iter()
                    .filter(|m| m.kind == "table" || m.kind.starts_with("redis-db:") || m.kind.starts_with("kafka-console:")
                        || m.kind.starts_with("rabbit-console:")
                        || m.kind.starts_with("mqtt-console")
                        || m.kind.starts_with("kv-console:"))
                    .count()
            });
        if let Some(count) = count {
            let g = ui.painter().layout_no_wrap(
                format!("{count}"),
                egui::FontId::proportional(theme::fs_px(11.0)),
                Color32::PLACEHOLDER,
            );
            ui.painter().galley(
                egui::pos2(
                    rect.right() - g.size().x - 2.0,
                    baseline - icons::baseline_top(&g, 11.0),
                ),
                g,
                p.muted,
            );
        }
        let mut new_table = false;
        let mut er = false;
        let mut export_full = false;
        let mut export_schema = false;
        let _ = resp.clone().context_menu(|ui| {
            if theme::menu_item(ui, &ui_kit::t!("New Table…", "新建表…")).clicked() {
                new_table = true;
                ui.close_menu();
            }
            if theme::menu_item(ui, &ui_kit::t!("View ER Diagram", "查看 ER 图")
)                .clicked()
            {
                er = true;
                ui.close_menu();
            }
            ui.separator();
            if theme::menu_item(ui, &ui_kit::t!(
                    "Export Database SQL (Schema+Data)",
                    "导出数据库 SQL(结构+数据)"
                )
)                .clicked()
            {
                export_full = true;
                ui.close_menu();
            }
            if theme::menu_item(ui, &ui_kit::t!(
                    "Export Database SQL (Schema Only)",
                    "导出数据库 SQL(仅结构)"
                )
)                .clicked()
            {
                export_schema = true;
                ui.close_menu();
            }
        });
        if new_table {
            self.open_designer(conn_id, None, Some(db.to_string()));
            return;
        }
        if er {
            self.open_er(conn_id, Some(db.to_string()));
        }
        if export_full {
            self.export_database_sql_file(conn_id, db, true);
            return;
        }
        if export_schema {
            self.export_database_sql_file(conn_id, db, false);
            return;
        }
        if resp.clicked() {
            self.toggle_database(conn_id, db);
        }
    }

    fn draw_table_row(
        &mut self,
        ui: &mut egui::Ui,
        conn_id: &str,
        db: &str,
        name: &str,
        kind: &str,
        depth: u8,
    ) {
        let p = theme::c();
        // 行类型由调用方带入(树收集时已带):此前每行每帧都在当前库的全部表里
        // 线性反查自己的元数据——N 张表 = 每帧 O(N²) 次字符串比较 + N 次 clone
        let redis_kind = kind.to_string();
        // ── 中间件控制台伪条目分流(Rabbit/MQTT/KV 与 Kafka 同模板)──
        if let Some(rest) = redis_kind.strip_prefix("rabbit-console:") {
            let _ = rest;
            ui.push_id(("rabbitconsole", conn_id), |ui| {
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), theme::tree_row_h()),
                    Sense::click(),
                );
                self.note_row("table", depth, rect);
                let hl = egui::Rect::from_min_max(
                    egui::pos2(rect.left() - 4.0, rect.top() + 2.0),
                    egui::pos2(rect.right() + 2.0, rect.bottom() - 2.0),
                );
                let active = self
                    .tabs
                    .iter()
                    .any(|t| matches!(&t.kind, TabKind::Rabbit(r) if r.conn_id == conn_id));
                if active {
                    ui.painter().rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.active_row);
                } else if resp.hovered() {
                    ui.painter().rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.row_hover);
                }
                icons::paint_table(
                    ui.painter(),
                    egui::Rect::from_center_size(
                        egui::pos2(rect.left() + tree_glyph(depth), rect.center().y),
                        Vec2::splat(14.0),
                    ),
                    if active { p.accent } else { p.muted },
                );
                ui.painter().text(
                    egui::pos2(rect.left() + tree_text(depth), rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    ui_kit::t!("Queues Console", "队列控制台"),
                    theme::mono(12.0),
                    if active { p.text } else { p.text2 },
                );
                if resp.clicked() {
                    self.open_rabbit(conn_id);
                }
            });
            return;
        }
        if let Some(rest) = redis_kind.strip_prefix("mqtt-console") {
            let _ = rest;
            ui.push_id(("mqttconsole", conn_id), |ui| {
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), theme::tree_row_h()),
                    Sense::click(),
                );
                self.note_row("table", depth, rect);
                let hl = egui::Rect::from_min_max(
                    egui::pos2(rect.left() - 4.0, rect.top() + 2.0),
                    egui::pos2(rect.right() + 2.0, rect.bottom() - 2.0),
                );
                let active = self
                    .tabs
                    .iter()
                    .any(|t| matches!(&t.kind, TabKind::Mqtt(m) if m.conn_id == conn_id));
                if active {
                    ui.painter().rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.active_row);
                } else if resp.hovered() {
                    ui.painter().rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.row_hover);
                }
                icons::paint_table(
                    ui.painter(),
                    egui::Rect::from_center_size(
                        egui::pos2(rect.left() + tree_glyph(depth), rect.center().y),
                        Vec2::splat(14.0),
                    ),
                    if active { p.accent } else { p.muted },
                );
                ui.painter().text(
                    egui::pos2(rect.left() + tree_text(depth), rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    ui_kit::t!("Topics Console", "主题控制台"),
                    theme::mono(12.0),
                    if active { p.text } else { p.text2 },
                );
                if resp.clicked() {
                    self.open_mqtt(conn_id);
                }
            });
            return;
        }
        if let Some(rest) = redis_kind.strip_prefix("kv-console:") {
            let _ = rest;
            ui.push_id(("kvconsole", conn_id), |ui| {
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), theme::tree_row_h()),
                    Sense::click(),
                );
                self.note_row("table", depth, rect);
                let hl = egui::Rect::from_min_max(
                    egui::pos2(rect.left() - 4.0, rect.top() + 2.0),
                    egui::pos2(rect.right() + 2.0, rect.bottom() - 2.0),
                );
                let active = self
                    .tabs
                    .iter()
                    .any(|t| matches!(&t.kind, TabKind::Kv(k) if k.conn_id == conn_id));
                if active {
                    ui.painter().rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.active_row);
                } else if resp.hovered() {
                    ui.painter().rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.row_hover);
                }
                icons::paint_table(
                    ui.painter(),
                    egui::Rect::from_center_size(
                        egui::pos2(rect.left() + tree_glyph(depth), rect.center().y),
                        Vec2::splat(14.0),
                    ),
                    if active { p.accent } else { p.muted },
                );
                ui.painter().text(
                    egui::pos2(rect.left() + tree_text(depth), rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    ui_kit::t!("Keys Console", "键值控制台"),
                    theme::mono(12.0),
                    if active { p.text } else { p.text2 },
                );
                if resp.clicked() {
                    self.open_kv(conn_id);
                }
            });
            return;
        }
        if let Some(rest) = redis_kind.strip_prefix("kafka-console:") {
            let _ = rest;
            ui.push_id(("kafkaconsole", conn_id), |ui| {
                // Kafka 控制台行:主题图标+行文字,点击开控制台标签
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), theme::tree_row_h()),
                    Sense::click(),
                );
                self.note_row("table", depth, rect);
                let hl = egui::Rect::from_min_max(
                    egui::pos2(rect.left() - 4.0, rect.top() + 2.0),
                    egui::pos2(rect.right() + 2.0, rect.bottom() - 2.0),
                );
                let active = self
                    .tabs
                    .iter()
                    .any(|t| matches!(&t.kind, TabKind::Kafka(k) if k.conn_id == conn_id));
                if active {
                    ui.painter().rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.active_row);
                } else if resp.hovered() {
                    ui.painter().rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.row_hover);
                }
                icons::paint_table(
                    ui.painter(),
                    egui::Rect::from_center_size(
                        egui::pos2(rect.left() + tree_glyph(depth), rect.center().y),
                        Vec2::splat(14.0),
                    ),
                    if active { p.accent } else { p.muted },
                );
                ui.painter().text(
                    egui::pos2(rect.left() + tree_text(depth), rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    ui_kit::t!("Topics Console", "Topics 控制台"),
                    theme::mono(12.0),
                    if active { p.text } else { p.text2 },
                );
                if resp.clicked() {
                    self.open_kafka(conn_id);
                }
            });
            return;
        }
        if let Some(rest) = redis_kind.strip_prefix("redis-db:") {
            let mut parts = rest.splitn(2, ':');
            let idx: u8 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            let keys: u64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            let _ = p;
            ui.push_id(("redisrow", conn_id, idx), |ui| {
                self.draw_redis_db_row(ui, conn_id, idx, keys, depth);
            });
            return;
        }
        let is_view = redis_kind == "view";
        let active = self
            .active_tab_info()
            .map(|(c, t, d)| c == conn_id && t == name && d == Some(db))
            .unwrap_or(false);
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), theme::tree_row_h()),
            Sense::click(),
        );
        self.note_row("table", depth, rect);
        let hl = egui::Rect::from_min_max(
            egui::pos2(rect.left() - 4.0, rect.top() + 2.0),
            egui::pos2(rect.right() + 2.0, rect.bottom() - 2.0),
        );
        if active {
            ui.painter()
                .rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.active_row);
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.row_hover);
        }
        // 轨道线:表行左侧 1px 竖线,归属感由"缩进+轨道"双信号承担
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + tree_glyph(depth) - 6.0, rect.top() + 2.0),
                egui::pos2(rect.left() + tree_glyph(depth) - 6.0, rect.bottom() - 2.0),
            ],
            egui::Stroke::new(1.0, p.row_line),
        );
        icons::paint_table(
            ui.painter(),
            egui::Rect::from_center_size(
                egui::pos2(rect.left() + tree_glyph(depth), rect.center().y),
                Vec2::splat(14.0),
            ),
            if active {
                p.accent
            } else if theme::is_dark() {
                p.text2
            } else {
                p.muted
            },
        );
        let color = if active {
            p.text
        } else if resp.hovered() {
            p.text
        } else {
            p.text2
        };
        let g = icons::text_galley(
            ui.painter(),
            name.to_string(),
            egui::FontId::proportional(theme::fs_px(12.0)),
            Color32::PLACEHOLDER,
            rect.width() - tree_text(depth) - 8.0,
        );
        ui.painter().galley(
            egui::pos2(rect.left() + tree_text(depth), rect.center().y - g.size().y / 2.0),
            g,
            color,
        );

        let menu_id = egui::Id::new(format!("tblmenu-{conn_id}-{db}-{name}"));
        // 「插入表名到查询」会开一个 SQL 查询标签:连接没有 SQL 执行面时不给
        // (MongoDB 集合行也是这张菜单)
        let sql_surface = self
            .conns
            .iter()
            .find(|c| c.id == conn_id)
            .map(|c| c.db_type.caps().sql)
            .unwrap_or(true);
        let clicked_resp = resp.clone();
        let _ = clicked_resp.context_menu(|ui| {
            if sql_surface
                && theme::menu_item(ui, &ui_kit::t!("Table Statistics…", "表统计…")
)                    .clicked()
            {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "stats".to_string()));
                ui.close_menu();
            }
            if sql_surface
                && theme::menu_item(ui, &ui_kit::t!("Import Table (CSV/Excel)…", "导入表格(CSV/Excel)…")
)                    .clicked()
            {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "import".to_string()));
                ui.close_menu();
            }
            if theme::menu_item(ui, &ui_kit::t!("Table Structure", "表结构")).clicked() {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "struct".to_string()));
                ui.close_menu();
            }
            if sql_surface && theme::menu_item(ui, &ui_kit::t!("Design Table", "设计表")).clicked() {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "design".to_string()));
                ui.close_menu();
            }
            ui.separator();
            if theme::menu_item(ui, &ui_kit::t!("Copy Table Name", "复制表名")).clicked() {
                ui.ctx().copy_text(name.to_string());
                ui.close_menu();
            }
            if sql_surface && theme::menu_item(ui, &ui_kit::t!("Copy SELECT *", "复制 SELECT *")).clicked() {
                let mysql = crate::app::mysql_quote(&self.conns, conn_id);
                let ident = crate::app::quote_ident_by(name, mysql);
                // SQL Server 没有 LIMIT,取前 N 行用 TOP
                let sql = if crate::app::sql_dialect(&self.conns, conn_id) == shujing_core::edits::Dialect::Mssql {
                    format!("SELECT TOP 100 * FROM {ident};")
                } else {
                    format!("SELECT * FROM {ident} LIMIT 100;")
                };
                ui.ctx().copy_text(sql);
                ui.close_menu();
            }
            if sql_surface
                && theme::menu_item(ui, &ui_kit::t!("Insert Table Name into Query", "插入表名到查询")
)                    .clicked()
            {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "insname".to_string()));
                ui.close_menu();
            }
            if sql_surface
                && theme::menu_item(ui, &ui_kit::t!("Export SQL (Schema+Data)", "导出 SQL(结构+数据)")
)                    .clicked()
            {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "exportsql".to_string()));
                ui.close_menu();
            }
            if sql_surface
                && theme::menu_item(ui, &ui_kit::t!("Copy Table as…", "复制表为…")
)                    .clicked()
            {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "copytable".to_string()));
                ui.close_menu();
            }
            if sql_surface
                && !is_view
                && theme::menu_item(ui, &ui_kit::t!(
                        "Maintenance: Update Statistics (ANALYZE)",
                        "维护:更新统计 (ANALYZE)"
                    )
)                    .clicked()
            {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "analyze".to_string()));
                ui.close_menu();
            }
            ui.separator();
            if sql_surface && theme::menu_item(ui, &ui_kit::t!("Rename…", "重命名…")).clicked() {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "rename".to_string()));
                ui.close_menu();
            }
            if sql_surface && !is_view && theme::menu_item_ex(ui, &ui_kit::t!("Truncate Table…", "清空表数据…"), false, true, true).clicked() {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "truncate".to_string()));
                ui.close_menu();
            }
            if is_view {
                // 视图没有数据可清空,DROP TABLE 对视图也报错:给专用的 DROP VIEW
                if sql_surface && theme::menu_item_ex(ui, &ui_kit::t!("Delete View…", "删除视图…"), false, true, true).clicked() {
                    ui.ctx()
                        .memory_mut(|m| m.data.insert_temp(menu_id, "dropview".to_string()));
                    ui.close_menu();
                }
            } else if sql_surface && theme::menu_item_ex(ui, &ui_kit::t!("Delete Table…", "删除表…"), false, true, true).clicked() {
                ui.ctx()
                    .memory_mut(|m| m.data.insert_temp(menu_id, "drop".to_string()));
                ui.close_menu();
            }
        });
        if resp.clicked() {
            self.open_table(conn_id, name, Some(db.to_string()));
        }
        let action: Option<String> = ui.ctx().memory(|m| m.data.get_temp::<String>(menu_id));
        if let Some(act) = action {
            ui.ctx()
                .memory_mut(|m| m.data.remove_temp::<String>(menu_id));
            match act.as_str() {
                "stats" => self.open_stats(conn_id, db, name),
                "import" => self.open_import(conn_id, db, name),
                "struct" => self.open_structure(conn_id, name, Some(db.to_string())),
                "design" => self.open_designer(conn_id, Some(name), Some(db.to_string())),
                "insname" => self.insert_name_to_query(conn_id, name),
                "exportsql" => self.export_table_sql(conn_id, db, name),
                "copytable" => {
                    let mysql = crate::app::mysql_quote(&self.conns, conn_id);
                    let ident = crate::app::quote_ident_by(name, mysql);
                    self.open_confirm(
                        conn_id,
                        Some(db),
                        ui_kit::t!("Copy Table", "复制表"),
                        &ui_kit::tf!("Copy table {name} to a new table (schema+data). Enter the new table name:", "把表 {name} 复制为新表(结构+数据)。输入新表名:"),
                        None,
                        // SQL Server 的「建表并灌数」是 SELECT … INTO
                        if crate::app::sql_dialect(&self.conns, conn_id) == shujing_core::edits::Dialect::Mssql {
                            format!("SELECT * INTO {{v}} FROM {ident};")
                        } else {
                            format!("CREATE TABLE {{v}} AS SELECT * FROM {ident};")
                        },
                    );
                }
                "analyze" => {
                    let mysql = crate::app::mysql_quote(&self.conns, conn_id);
                    let ident = crate::app::quote_ident_by(name, mysql);
                    // MySQL 语法要求 ANALYZE TABLE;PG/SQLite 接受裸 ANALYZE
                    let sql = match crate::app::sql_dialect(&self.conns, conn_id) {
                        shujing_core::edits::Dialect::Mysql => format!("ANALYZE TABLE {ident};"),
                        shujing_core::edits::Dialect::Mssql => format!("UPDATE STATISTICS {ident};"),
                        _ => format!("ANALYZE {ident};"),
                    };
                    self.open_confirm(
                        conn_id,
                        Some(db),
                        ui_kit::t!("Update Statistics", "更新统计信息"),
                        &ui_kit::tf!("Run ANALYZE on table {name} to update optimizer statistics?", "对表 {name} 执行 ANALYZE 更新优化器统计?"),
                        None,
                        sql,
                    );
                }
                "rename" => {
                    let mysql = crate::app::mysql_quote(&self.conns, conn_id);
                    let ident = crate::app::quote_ident_by(name, mysql);
                    let sql = if mysql {
                        format!("RENAME TABLE {ident} TO {{v}};")
                    } else {
                        format!("ALTER TABLE {ident} RENAME TO {{v}};")
                    };
                    self.open_confirm(
                        conn_id,
                        Some(db),
                        ui_kit::t!("Rename Table", "重命名表"),
                        &ui_kit::tf!("Rename table {name} to (enter the new table name):", "把表 {name} 重命名为(输入新表名):"),
                        None,
                        sql,
                    );
                }
                "truncate" => {
                    let mysql = crate::app::mysql_quote(&self.conns, conn_id);
                    let ident = crate::app::quote_ident_by(name, mysql);
                    let sql = if mysql {
                        format!("TRUNCATE TABLE {ident};")
                    } else {
                        format!("DELETE FROM {ident};")
                    };
                    self.open_confirm(
                        conn_id,
                        Some(db),
                        ui_kit::t!("Truncate Table", "清空表数据"),
                        &if ui_kit::i18n::is_english() {
                            format!(
                                "Confirm truncating all data of table {name}? This cannot be undone!\nEnter the table name to confirm:{}",
                                if mysql {
                                    ""
                                } else {
                                    " (SQLite clears rows one by one with DELETE)"
                                }
                            )
                        } else {
                            ui_kit::tf!(
                                "Clear ALL data of table {name}? This cannot be undone!\nType the table name to confirm:{}",
                                "确认清空表 {name} 的全部数据?不可恢复!\n输入表名以确认:{}",
                                if mysql {
                                    ""
                                } else {
                                    ui_kit::t!(" (SQLite clears rows one by one with DELETE)", "(SQLite 用 DELETE 逐行清空)")
                                }
                            )
                        },
                        Some(name.to_string()),
                        sql,
                    );
                }
                "dropview" => {
                    let mysql = crate::app::mysql_quote(&self.conns, conn_id);
                    let ident = crate::app::quote_ident_by(name, mysql);
                    let sql = if mysql {
                        format!("DROP VIEW {ident};")
                    } else {
                        format!("DROP VIEW {ident};")
                    };
                    self.open_confirm(
                        conn_id,
                        Some(db),
                        ui_kit::t!("Delete View", "删除视图"),
                        &ui_kit::tf!("View {name} will be deleted. This cannot be undone!\nEnter the name to confirm:", "即将删除视图 {name},不可恢复!\n输入名称以确认:"),
                        Some(name.to_string()),
                        sql,
                    );
                }
                "drop" => {
                    let mysql = crate::app::mysql_quote(&self.conns, conn_id);
                    let ident = crate::app::quote_ident_by(name, mysql);
                    self.open_confirm(
                        conn_id,
                        Some(db),
                        ui_kit::t!("Delete Table", "删除表"),
                        &ui_kit::tf!("Table {name} and all its data will be deleted. This cannot be undone!\nEnter the table name to confirm:", "即将删除表 {name} 及其全部数据,不可恢复!\n输入表名以确认:"),
                        Some(name.to_string()),
                        format!("DROP TABLE {ident};"),
                    );
                }
                _ => {}
            }
        }
    }

    /// Redis db 行:菱形 + dbN + 键数徽标,点击打开浏览标签
    fn draw_redis_db_row(
        &mut self,
        ui: &mut egui::Ui,
        conn_id: &str,
        idx: u8,
        keys: u64,
        depth: u8,
    ) {
        let p = theme::c();
        let name = format!("db{idx}");
        let active = self
            .tabs
            .get(self.active_tab)
            .map(|t| matches!(&t.kind, crate::app::TabKind::Redis(rt) if rt.conn_id == conn_id && rt.db == idx))
            .unwrap_or(false);
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), theme::tree_row_h()),
            Sense::click(),
        );
        self.note_row("redisdb", depth, rect);
        let hl = egui::Rect::from_min_max(
            egui::pos2(rect.left() - 4.0, rect.top() + 2.0),
            egui::pos2(rect.right() + 2.0, rect.bottom() - 2.0),
        );
        if active {
            ui.painter()
                .rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.active_row);
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(hl, egui::CornerRadius::same(theme::radius_card() as u8), p.row_hover);
        }
        let c = egui::pos2(rect.left() + tree_glyph(depth), rect.center().y);
        let s4 = 4.5;
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(c.x, c.y - s4),
                egui::pos2(c.x + s4, c.y),
                egui::pos2(c.x, c.y + s4),
                egui::pos2(c.x - s4, c.y),
            ],
            if active || resp.hovered() {
                p.red
            } else {
                theme::tint(p.red, 150)
            },
            egui::Stroke::NONE,
        ));
        let g = icons::text_galley(
            ui.painter(),
            name.clone(),
            egui::FontId::proportional(theme::fs_px(12.0)),
            Color32::PLACEHOLDER,
            rect.width() - tree_text(depth) - 48.0,
        );
        ui.painter().galley(
            egui::pos2(rect.left() + tree_text(depth), rect.center().y - g.size().y / 2.0),
            g,
            if active || resp.hovered() {
                p.text
            } else {
                p.text2
            },
        );
        let kg = ui.painter().layout_no_wrap(
            format!("{keys} keys"),
            egui::FontId::proportional(theme::fs_px(10.0)),
            Color32::PLACEHOLDER,
        );
        ui.painter().galley(
            egui::pos2(
                rect.right() - kg.size().x - 2.0,
                rect.center().y - kg.size().y / 2.0,
            ),
            kg,
            p.muted,
        );
        if resp.clicked() {
            self.open_redis(conn_id, idx);
        }
    }

    pub(crate) fn toggle_connect(&mut self, c: &shujing_core::ConnInfo) {
        if self.trees.get(&c.id).map(|t| t.online).unwrap_or(false) {
            // 有未保存修改的标签:断开前确认(关闭标签不绕过脏检查)
            if !self.dirty_override
                && self.pending.is_none()
                && self.conn_has_dirty_tabs(&c.id)
            {
                let n = self
                    .tabs
                    .iter()
                    .filter(|t| match &t.kind {
                        crate::app::TabKind::Table(tt) => {
                            tt.conn_id == c.id && !tt.changes.is_empty()
                        }
                        crate::app::TabKind::Query(q) => {
                            q.conn_id == c.id && !q.q_changes.is_empty()
                        }
                        _ => false,
                    })
                    .count();
                self.open_confirm(
                    &c.id.clone(),
                    None,
                    ui_kit::t!("Disconnect", "断开连接"),
                    &ui_kit::tf!("{n} tab(s) under connection \"{}\" have unsaved changes; disconnecting will close them and discard the changes.\nContinue?", "连接「{}」下有 {n} 个标签存在未保存修改,断开将一并关闭并丢弃。\n继续?", c.name),
                    None,
                    String::new(),
                );
                if let Some(cf) = self.confirm.as_mut() {
                    cf.action = Some(format!("disconnect-conn:{}", c.id));
                }
                return;
            }
            self.trees.remove(&c.id);
            // 断开的连接:相关标签一并关闭,避免残留标签对失效连接报错
            self.close_tabs_for_connection(&c.id);
            // 底层池同步拆除(此前只删了 UI 树,池里的死连接一直挂着,
            // 重连时可能拿到同一失效池表现为"经常断联")
            let service = self.service.clone();
            let cid = c.id.clone();
            crate::net::spawn(async move {
                let _ = service.disconnect(&cid).await;
            });
            return;
        }
        self.trees
            .insert(c.id.clone(), crate::app::ConnTree::default());
        let tx = self.event_tx.clone();
        let service = self.service.clone();
        let info = c.clone();
        net::spawn(async move {
            let result = service.connect(info.clone()).await;
            let version = result.as_ref().ok().map(|r| r.version.clone());
            let _ = tx.send(BgEvent::ConnectDone {
                conn_id: info.id.clone(),
                result: result.map(|_| version.unwrap_or_default()),
            });
        });
    }

    fn reload_tables(&mut self, conn_id: &str, db: &str) {
        if let Some(tree) = self.trees.get_mut(conn_id) {
            tree.loading = true;
        }
        let tx = self.event_tx.clone();
        let service = self.service.clone();
        let (cid, db2) = (conn_id.to_string(), db.to_string());
        net::spawn(async move {
            let tables = service.list_tables(&cid, Some(db2.clone())).await;
            let _ = tx.send(BgEvent::TablesLoaded {
                conn_id: cid,
                database: Some(db2),
                tables: tables.unwrap_or_default(),
            });
        });
    }

    fn toggle_database(&mut self, conn_id: &str, db: &str) {
        let state = self.trees.get_mut(conn_id);
        let Some(tree) = state else { return };
        if tree.expanded_db.as_deref() == Some(db) {
            tree.expanded_db = None;
            return;
        }
        tree.expanded_db = Some(db.to_string());
        tree.loading = true;
        let tx = self.event_tx.clone();
        let service = self.service.clone();
        let (cid, db) = (conn_id.to_string(), db.to_string());
        net::spawn(async move {
            let tables = service.list_tables(&cid, Some(db.clone())).await;
            let _ = tx.send(BgEvent::TablesLoaded {
                conn_id: cid,
                database: Some(db),
                tables: tables.unwrap_or_default(),
            });
        });
    }

    pub(crate) fn delete_connection(&mut self, id: &str) {
        let service = self.service.clone();
        match service.delete_connection(id) {
            Ok(conns) => self.conns = std::rc::Rc::new(conns),
            Err(e) => self.toast_error(e),
        }
        self.trees.remove(id);
        // 删除连接时同步关闭它的标签,避免留下永远报错的死标签
        self.close_tabs_for_connection(id);
        // 底层连接池同步拆除(与断开路径一致,否则活连接挂到进程退出)
        let service2 = self.service.clone();
        let cid = id.to_string();
        crate::net::spawn(async move {
            let _ = service2.disconnect(&cid).await;
        });
    }
}

/// 新建对象 SQL 模板(与 dbclient ObjectTemplates 同源,通用 MySQL 风格)
fn object_template(kind: &str) -> String {
    match kind {
        "trigger" => r"CREATE TRIGGER `trigger_name`
AFTER INSERT ON `table_name`
FOR EACH ROW
BEGIN
  -- 触发器逻辑
  UPDATE `table_name` SET updated_at = NOW() WHERE id = NEW.id;
END;"
            .to_string(),
        "procedure" => r"CREATE PROCEDURE `procedure_name`(IN param1 INT)
BEGIN
  -- 存储过程逻辑
  SELECT * FROM `table_name` WHERE id = param1;
END;"
            .to_string(),
        "function" => r"CREATE FUNCTION `function_name`(param1 INT)
RETURNS INT
DETERMINISTIC
BEGIN
  -- 函数逻辑
  RETURN param1 * 2;
END;"
            .to_string(),
        _ => r"CREATE VIEW `view_name` AS
SELECT *
FROM `table_name`
WHERE 1=1;"
            .to_string(),
    }
}
