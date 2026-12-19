//! 表数据网格视图 + 标签栏 + 连接弹窗 + eframe::App 实现。
//! egui 即时模式惯例:绘制函数返回"动作",由 update 循环执行(避免 self 双重借用)。
use ui_kit::theme::RespTip;

use crate::app::{BgEvent, ConnModal, RedisOp, ShujingApp, TabKind, TableTab};
use crate::net;
use crate::query;
use crate::structure;
use crate::grid::{RowAccess,
    key_motion, move_cell, norm_range, parse_clipboard, range_tint, GridMotion,
    EDIT_FOCUS_KEYS, GRID_FOCUS_KEYS,
};
use crate::{icons, theme};
use egui::{Align, Color32, Layout, RichText, Sense};
use egui_extras::Column;
use shujing_core::Service;

/// 诊断:数据网格外层横向滚动偏移(kittest 行为测试读取)
/// 标签栏横向滚动偏移的每帧镜像(测试断言"滚轮后是否快速停稳"用;AtomicF32 不可用走 bits)
pub static TABBAR_OFFSET_X: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// 标签点击诊断日志:仅 SHUJING_TAB_DEBUG=1 时写(此前常开——每次点标签都
/// 在 UI 线程上同步开文件追加写 ~/shujing_tab_debug.log,家目录还长出调试文件)
fn tab_dbg(msg: String) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !ON.get_or_init(|| std::env::var("SHUJING_TAB_DEBUG").is_ok_and(|v| v == "1")) {
        return;
    }
    use std::io::Write;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let path = std::env::var("HOME").unwrap_or_default() + "/shujing_tab_debug.log";
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if n % 200 == 0 {
        if let Ok(m) = std::fs::metadata(&path) {
            if m.len() > 512 * 1024 {
                let _ = std::fs::File::create(&path);
            }
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let _ = writeln!(f, "[{t}] {msg}");
    }
}

pub static LAST_HSCROLL_X: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// 取 Redis 标签的 (连接, service, 事件通道);非 Redis 标签返回 None
fn redis_conn_of(
    app: &ShujingApp,
    tab_id: &str,
) -> Option<(
    String,
    std::sync::Arc<Service>,
    std::sync::mpsc::Sender<BgEvent>,
)> {
    let tab = app.tabs.iter().find(|t| t.id == tab_id)?;
    let crate::app::TabKind::Redis(rt) = &tab.kind else {
        return None;
    };
    Some((
        rt.conn_id.clone(),
        app.service.clone(),
        app.event_tx.clone(),
    ))
}

fn redis_db_of(app: &ShujingApp, tab_id: &str) -> u8 {
    app.tabs
        .iter()
        .find(|t| t.id == tab_id)
        .and_then(|t| match &t.kind {
            crate::app::TabKind::Redis(rt) => Some(rt.db),
            _ => None,
        })
        .unwrap_or(0)
}

/// 表格视图产生的用户动作
#[derive(Clone)]
pub enum TabAction {
    Reload {
        tab_id: String,
    },
    SetPage {
        tab_id: String,
        page: usize,
    },
    /// 应用快速筛选(含清除):排序/筛选/每页行数这类"绘制层顺手改状态"的动作
    /// 全部改为经动作落地——有未保存修改被拦截后取消时,状态零改动(此前箭头
    /// 已换向/筛选标签已消失但数据还是旧的)
    ApplyTableFilter {
        tab_id: String,
        filter: Option<String>,
    },
    /// 设置排序(含清除)
    SetSort {
        tab_id: String,
        sort: Option<(String, bool)>,
    },
    /// 应用筛选栏条件(列头漏斗写入)
    ApplyConds {
        tab_id: String,
        conds: Vec<(String, String, String)>,
        free_where: String,
    },
    /// 设置每页行数
    SetPageSize {
        tab_id: String,
        size: usize,
    },
    ExportCsv {
        tab_id: String,
    },
    ExportSql {
        tab_id: String,
    },
    SaveChanges {
        tab_id: String,
    },
    DiscardChanges {
        tab_id: String,
    },
    RunQuery {
        tab_id: String,
    },
    ExportQueryCsv {
        tab_id: String,
    },
    /// 导出 Excel(表页/查询页共用,弹保存框)
    ExportXlsx {
        suggest: String,
        columns: Vec<String>,
        rows: Vec<Vec<Option<String>>>,
    },
    ExportParquet {
        suggest: String,
        columns: Vec<String>,
        rows: Vec<Vec<Option<String>>>,
    },
    DeleteRow {
        tab_id: String,
        ri: usize,
    },
    /// 批量删除多选行(主键定位;空主键行跳过并提示)
    DeleteRows {
        tab_id: String,
        ris: Vec<usize>,
    },
    /// Redis 详情加载更多
    RedisLoadMore {
        tab_id: String,
        key: String,
    },
    InsertRow {
        tab_id: String,
        values: Vec<(String, String)>,
    },
    SaveDesigner {
        tab_id: String,
    },
    ReloadDesigner {
        tab_id: String,
    },
    /// 自动补全:懒加载某表列名
    AcLoadColumns {
        tab_id: String,
        table: String,
    },
    /// 从结构页跳设计器(结构页拿不到 app,经动作中转)
    OpenDesigner {
        conn_id: String,
        table: String,
        database: Option<String>,
    },
    /// 从表页内容头打开结构页(表页拿不到 app,经动作中转)
    OpenStructure {
        conn_id: String,
        table: String,
        database: Option<String>,
    },
    RedisScan {
        tab_id: String,
        reset: bool,
    },
    /// 右键 key 菜单:设 pattern 后立即扫描(绘制层不写 rt.pattern)
    RedisScanPattern {
        tab_id: String,
        pattern: String,
        reset: bool,
    },
    RedisSelectKey {
        tab_id: String,
        key: String,
    },
    RedisOp {
        tab_id: String,
        op: crate::app::RedisOp,
    },
    RedisSetTtl {
        tab_id: String,
        key: String,
        seconds: i64,
    },
    RedisSetString {
        tab_id: String,
        key: String,
        value: String,
    },
    RedisMemberOp {
        tab_id: String,
        key: String,
        key_type: String,
        op: String,
        member: String,
        extra: String,
    },
    RedisNewKey {
        tab_id: String,
        key: String,
        key_type: String,
        text: String,
        pairs: Vec<(String, String)>,
    },
    RedisAnalyze {
        tab_id: String,
    },
    /// 查询页 Redis 命令行模式运行
    RunRedisCmd {
        tab_id: String,
    },
    /// 取消正在执行的查询
    CancelQuery {
        tab_id: String,
    },
    /// EXPLAIN 当前查询(不进历史)
    ExplainQuery {
        tab_id: String,
    },
    /// 执行指定 SQL(⌘↵ 选区)
    RunQuerySql {
        tab_id: String,
        sql: String,
    },
    SnippetSave {
        sql: String,
    },
    SnippetDelete {
        idx: usize,
    },
    /// 保存查询结果集的修改(按主键 UPDATE 后重跑)
    SaveQueryChanges {
        tab_id: String,
    },
    ApplyFilterBar {
        tab_id: String,
    },
    ClearFilterBar {
        tab_id: String,
    },
    Toast {
        msg: String,
    },
    CopyToClipboard {
        text: String,
        toast: String,
    },
    PreviewParquet,
    OpenTransfer {
        conn_id: String,
        db: Option<String>,
        table: String,
    },
    RedisBatchDelete {
        tab_id: String,
    },
    OpenDataDiff {
        conn_id: String,
        db: Option<String>,
        table: String,
    },
    MongoInsertDoc {
        tab_id: String,
    },
    MongoEditDoc {
        tab_id: String,
    },
    MongoDeleteDoc {
        tab_id: String,
    },
    MongoIndexes {
        tab_id: String,
    },
    MongoImport {
        tab_id: String,
    },
    /// 导出查询结果集为 JSON 文件
    ExportQueryJson {
        tab_id: String,
    },
    /// 打开「结果存为新表」命名弹窗
    SaveResultAsTableOpen {
        tab_id: String,
    },
    PluginRun {
        tab_id: String,
    },
    OpenQueryHistory {
        tab_id: String,
    },
    /// 确认建表并写入
    SaveResultAsTableCommit {
        tab_id: String,
        name: String,
    },
    /// Mongo:导出集合文档为 JSON 文件
    MongoExportJson {
        tab_id: String,
    },
    /// Redis:向 stream 发送消息(text 每行 field=value)
    RedisStreamAdd {
        tab_id: String,
        key: String,
    },
    /// Redis:拉取 stream 消费者组
    RedisStreamGroups {
        tab_id: String,
        key: String,
    },
    /// Kafka:读取选中 topic 消息
    KafkaLoadMsgs {
        tab_id: String,
    },
    /// Kafka:发送消息
    KafkaSend {
        tab_id: String,
        topic: String,
    },
    /// Kafka:拉取消费组
    KafkaLoadGroups {
        tab_id: String,
    },
    /// 打开会话面板
    OpenSessions {
        conn_id: String,
    },
    /// 会话面板刷新
    SessionsRefresh {
        tab_id: String,
    },
    /// 终止会话
    SessionKill {
        tab_id: String,
        sid: String,
        query_only: bool,
    },
    /// 打开 Redis 服务器信息弹窗
    OpenRedisInfo {
        conn_id: String,
    },
    /// 工具箱·文件摘要:打开文件选择框
    HashPickFile {
        tab_id: String,
    },
    /// 工具箱·文件摘要:拖入文件,后台计算
    HashFile {
        tab_id: String,
        path: std::path::PathBuf,
    },
    /// 工具箱·HTTP 客户端:发送当前请求,后台异步
    HttpSend {
        tab_id: String,
    },
    /// 工具箱·RSA:后台生成密钥对(4096 位要几秒)
    RsaGenerate {
        tab_id: String,
        bits: usize,
    },
    /// 工具箱·WebSocket/TCP:按地址发起会话(后台)
    WsConnect {
        tab_id: String,
    },
    /// 工具箱·WebSocket/TCP:本地发起关闭
    WsDisconnect {
        tab_id: String,
    },
    /// 工具箱·WebSocket/TCP:发送输入框内容
    WsSend {
        tab_id: String,
    },
    /// 工具箱·WebSocket:发一个 Ping
    WsPing {
        tab_id: String,
    },
    /// 二维码保存(PNG/SVG)
    QrSave {
        tab_id: String,
        fmt: usize,
    },
    /// 图片转换:选择源文件
    ImgPickFile {
        tab_id: String,
    },
    /// 图片转换:拖入图片文件,后台解码
    ImgFile {
        tab_id: String,
        path: std::path::PathBuf,
    },
    /// 二维码识别:选图片文件
    QrPickFile {
        tab_id: String,
    },
    /// 二维码识别:拖入/选中图片,后台解码
    QrDecodeFile {
        tab_id: String,
        path: std::path::PathBuf,
    },
    /// 图片转换:后台执行转换
    ImgConvert {
        tab_id: String,
    },
    /// 图片转换:保存结果
    ImgSave {
        tab_id: String,
    },
    /// 打开配置中心控制台
    OpenKvConsole {
        conn_id: String,
    },
    /// KV:刷新
    KvLoad {
        tab_id: String,
    },
    /// KV:保存键
    KvSave {
        tab_id: String,
        key: String,
        value: String,
    },
    /// KV:删除键
    KvDelete {
        tab_id: String,
        key: String,
    },
    /// 打开 MQTT 控制台
    OpenMqttConsole {
        conn_id: String,
    },
    /// MQTT:采样浏览
    MqttBrowse {
        tab_id: String,
    },
    /// MQTT:发布
    MqttPublish {
        tab_id: String,
        topic: String,
        retain: bool,
    },
    /// 打开 RabbitMQ 控制台
    OpenRabbitConsole {
        conn_id: String,
    },
    /// RabbitMQ:拉取队列/概览
    RabbitLoadQueues {
        tab_id: String,
    },
    /// RabbitMQ:取回选中队列消息
    RabbitGetMsgs {
        tab_id: String,
        vhost: String,
        queue: String,
    },
    /// RabbitMQ:发送到选中队列
    RabbitSend {
        tab_id: String,
        queue: String,
    },
    /// RabbitMQ:清空选中队列
    RabbitPurge {
        tab_id: String,
        queue: String,
    },
    /// Kafka:新建 topic
    KafkaCreateTopic {
        tab_id: String,
        name: String,
        parts: String,
        repl: String,
    },
    /// Kafka:删除选中 topic
    KafkaDeleteTopic {
        tab_id: String,
    },
    OpenAiAssist {
        tab_id: String,
        mode: u8,
    },
    OpenSchemaDiff {
        conn_id: String,
        db: Option<String>,
        table: String,
    },
    ReloadDdl {
        tab_id: String,
    },
    /// SQL 优化分析(当前查询页 SQL)
    OptimizeQuery {
        tab_id: String,
    },
    /// ER 图点击节点 → 打开表数据
    ErOpenTable {
        conn_id: String,
        table: String,
        database: Option<String>,
    },
}

/// 连接弹窗产生的动作
pub enum ConnAction {
    Save(shujing_core::ConnInfo),
    Test(shujing_core::ConnInfo),
    Cancel,
}

// ---------------------------------------------------------------- 标签栏

pub(crate) fn draw_tabs(app: &mut ShujingApp, ctx: &egui::Context) {
    let p = theme::c();
    let mut activate: Option<usize> = None;
    let mut close: Option<usize> = None;
    let mut close_set: Vec<usize> = Vec::new();
    // 拖拽排序:(拖拽标签索引, 累计水平位移)
    let mut drag: Option<(usize, f32)> =
        ctx.memory(|m| m.data.get_temp::<(usize, f32)>(egui::Id::new("tab-drag")));
    // 双击重命名:(索引, 草稿)
    let mut rename: Option<(usize, String)> = ctx.memory(|m| {
        m.data
            .get_temp::<(usize, String)>(egui::Id::new("tab-rename"))
    });
    if let Some((ri, _)) = &rename {
        if *ri >= app.tabs.len() {
            rename = None;
        }
    }
    // 只在 active 发生变化时把对应标签滚进可视区;首次绘制不强行滚动,避免打断用户。
    let last_active = ctx.memory(|m| m.data.get_temp::<usize>(egui::Id::new("tabbar-active")));
    let active_changed = last_active.is_some() && last_active != Some(app.active_tab);
    let mut active_rect: Option<egui::Rect> = None;

    egui::TopBottomPanel::top("tabbar")
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(p.chrome).inner_margin(egui::Margin {
            left: 8,
            right: 10,
            top: 0,
            bottom: 0,
        }))
        .show(ctx, |ui| {
            // 滚动条隐藏(悬浮细条观感差,用户要求去掉):溢出时被右缘裁切的半个标签
            // 就是提示,滚轮/触控板横滑照常可滚;「全部标签」固定在右侧,不依赖滚动条
            // 单向滚动区合并滚轮的 y 分量到 x(默认 false 时横向区无视纯 y 滚轮);
            // native 直改 offset 的路径零动画,配合上面的 smooth=raw 覆写=一步到位
            ui.style_mut().always_scroll_the_only_direction = true;
            // 标签条单独占左侧可滚动视口;“全部标签/＋”固定在右侧,不随标签滚动,
            // 标签再多也能直接点到,不需要先滚到末尾。
            let bar_h = theme::tabbar_h() - 1.0;
            let full_w = ui.available_width();
            let controls_w = 92.0 + 8.0;
            let (bar_rect, _) = ui.allocate_exact_size(egui::vec2(full_w, bar_h), Sense::hover());
            // 标签条台阶:底缘 1px 分隔线,与下方工具栏/内容区分层。
            // 先画(标签在下划线里压上去);若画在标签之后,会把激活标签的下划线盖掉
            ui.painter().line_segment(
                [
                    egui::pos2(bar_rect.left(), bar_rect.bottom() - 0.5),
                    egui::pos2(bar_rect.right(), bar_rect.bottom() - 0.5),
                ],
                egui::Stroke::new(1.0, p.border),
            );
            let tabs_rect = egui::Rect::from_min_size(
                bar_rect.min,
                egui::vec2((full_w - controls_w).max(80.0), bar_h),
            );
            let controls_rect = egui::Rect::from_min_max(
                egui::pos2(bar_rect.right() - controls_w, bar_rect.top()),
                bar_rect.max,
            );
            let mut tabs_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(tabs_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            let scroll_out = egui::ScrollArea::horizontal()
                .id_salt("tabbar-scroll")
                .auto_shrink([false, true])
                // 关键:标签栏本身必须由 tab 自己处理拖拽排序,
                // 不能让 ScrollArea 把“按下+轻微移动”吞成拖拽滚动,否则点击/关闭/右键会间歇失效。
                .drag_to_scroll(false)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(&mut tabs_ui, |ui| {
                    // 鼠标滚轮在标签栏上 = 横向滚动;必须判断指针是否真的在标签栏内,
                    // 否则滚表格时标签栏也会跟着横滚。
                    // 两个关键选择(都是为了让标签条绝不在指针按压期间移动——
                    // egui 的点击路由要求按下/松开命中同一 widget,内容在指下滑动
                    // 会让松开落进邻格,点击被静默取消,即"点了没反应"的真根因):
                    // ① raw 而非 smooth:smooth 把一次滚轮拆成多帧慢慢放,停滚后
                    //    还有 0.1-0.3s 惯性尾巴,期间点击必死;
                    // ② 主键按下期间不平移:正在点的那一下绝不能被滚轮顶掉
                    // 滚轮尾巴治理已上移到 update() 全局覆写(smooth=raw)
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        // —— 自有点击手势 ——
                        // egui 的 click 路由要求按下与松开命中同一 widget:任何让标签条
                        // 在按压期间移动的东西(滚轮尾巴/自动滚入动画/未来任何布局变化)
                        // 都会让点击被静默取消——历轮"点了没反应"的真根因。
                        // 自管手势只看"按下与松开是否落在同一标签的当前矩形内",
                        // × 区按按下位置判定,完全绕开 widget 级 hit-test。
                        let primary_pressed_now = ui.input(|i| i.pointer.primary_pressed());
                        let middle_pressed_now =
                            ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Middle));
                        let primary_released_now = ui.input(|i| i.pointer.primary_released());
                        let middle_released_now =
                            ui.input(|i| i.pointer.button_released(egui::PointerButton::Middle));
                        let press_origin = ui.input(|i| i.pointer.press_origin());
                        let latest_pos = ui.input(|i| i.pointer.latest_pos());
                        // 手势态:(标签 id, 按下点, 键种 0=主键/1=中键, 按下点在×区, 累计最大位移)
                        type Gesture = (String, egui::Pos2, u8, bool, f32);
                        let gid = egui::Id::new("tab-gesture-press");
                        let mut gesture: Option<Gesture> =
                            ui.ctx().memory(|m| m.data.get_temp::<Gesture>(gid));
                        // 指针消失(拖出窗口释放丢事件)防陈旧手势残留
                        if latest_pos.is_none() {
                            gesture = None;
                            ui.ctx().memory_mut(|m| m.data.remove_temp::<Gesture>(gid));
                        }
                        // 顶层是浮层(右键菜单/Modal/下拉)时不登记也不判定——
                        // 浮层上的点击不应当作点它背后的标签
                        let bg_layer = |ctx: &egui::Context, pos: egui::Pos2| {
                            ctx.memory(|m| {
                                m.layer_id_at(pos)
                                    .map(|l| l.order == egui::Order::Background)
                                    .unwrap_or(true)
                            })
                        };
                        // 按压期间每帧累计最大位移并写回(拖拽换位后拖回原点的回程不算点击;
                        // 不写回则只剩松开帧距离,大幅晃动后回位会被误判成稳稳的点击)
                        if let Some(g) = gesture.clone() {
                            if let Some(lp) = latest_pos {
                                let mut g2 = g;
                                g2.4 = g2.4.max(lp.distance(g2.1));
                                gesture = Some(g2.clone());
                                ui.ctx().memory_mut(|m| m.data.insert_temp(gid, g2));
                            }
                        }
                        if primary_released_now || middle_released_now {
                            if gesture.is_none()
                                && latest_pos.map(|lp| lp.y < 45.0).unwrap_or(false)
                            {
                                tab_dbg(format!(
                                    "release {latest_pos:?} NO-GESTURE(press 未登记或已被清)"
                                ));
                            }
                            ui.ctx().memory_mut(|m| m.data.remove_temp::<Gesture>(gid));
                        }
                        for i in 0..app.tabs.len() {
                            let title = app.tabs[i].title.clone();
                            let glyph = match &app.tabs[i].kind {
                                TabKind::Table(_) => 0u8,
                                TabKind::Query(_) => 1,
                                TabKind::Structure(_) => 2,
                                TabKind::Designer(_) => 3,
                                TabKind::Redis(_) => 4,
                                TabKind::Kafka(_) => 7,
                                TabKind::Rabbit(_) => 9,
                                TabKind::Mqtt(_) => 10,
                                TabKind::Kv(_) => 11,
                                TabKind::Session(_) => 8,
                                TabKind::Er(_) => 5,
                                TabKind::Ddl(_) => 6,
                                TabKind::Tool(_) => 12,
                            };
                            let renaming_now =
                                rename.as_ref().map(|(ri, _)| *ri == i).unwrap_or(false);
                            let mut draft_owned: Option<String> = if renaming_now {
                                rename.as_ref().map(|(_, d)| d.clone())
                            } else {
                                None
                            };
                            let (mut ev, tab_rect) = draw_one_tab(
                                ui,
                                i == app.active_tab,
                                &title,
                                glyph,
                                draft_owned.as_mut(),
                            );
                            // 自有手势接管点击:同键种按下与松开都落在本标签(按 id 认,
                            // 按压期间标签集合变化不会错绑到换位后的邻居)的当前矩形内,
                            // 且整个手势累计位移 ≤24px(拖拽排序 48px 换位后拖回原点不算点击)。
                            // 重命名中的标签豁免(点击输入框定位光标,不该激活引发滚入瞬跳)。
                            if !renaming_now && (primary_pressed_now || middle_pressed_now) {
                                if let Some(pp) = press_origin {
                                    // 浮层打开时不登记
                                    let in_rect = tab_rect.contains(pp);
                                    if in_rect && !bg_layer(ui.ctx(), pp) {
                                        tab_dbg(format!(
                                            "press {pp:?} tab{i} BLOCK:layer={:?}",
                                            ui.ctx().memory(|m| m.layer_id_at(pp))
                                        ));
                                    }
                                    if in_rect && bg_layer(ui.ctx(), pp) {
                                        let close_rect = egui::Rect::from_center_size(
                                            egui::pos2(
                                                tab_rect.right() - 16.0,
                                                tab_rect.center().y,
                                            ),
                                            egui::vec2(22.0, 22.0),
                                        );
                                        let g = (
                                            app.tabs[i].id.clone(),
                                            pp,
                                            if primary_pressed_now { 0u8 } else { 1u8 },
                                            close_rect.contains(pp),
                                            0.0f32,
                                        );
                                        ui.ctx().memory_mut(|m| m.data.insert_temp(gid, g.clone()));
                                        tab_dbg(format!(
                                            "press {pp:?} REG tab{i} btn{} close{}",
                                            if primary_pressed_now { 0 } else { 1 },
                                            close_rect.contains(pp),
                                        ));
                                        gesture = Some(g);
                                    }
                                }
                            }
                            if let Some((g_tid, pp, g_btn, g_close, max_d)) = gesture.clone() {
                                if !renaming_now
                                    && (primary_released_now || middle_released_now)
                                    && app.tabs.get(i).map(|t| t.id == g_tid).unwrap_or(false)
                                {
                                    let rel_btn = if primary_released_now { 0u8 } else { 1u8 };
                                    let lp = latest_pos;
                                    // ±20px 容差:标签条小幅布局变化(关标签/插入)期间
                                    // 指针没动但标签挪了少许,按 id 判定不误伤邻标签
                                    let hit_rect = tab_rect.expand2(egui::vec2(20.0, 10.0));
                                    let lp_ok = lp
                                        .map(|lp| {
                                            hit_rect.contains(lp)
                                                && hit_rect.contains(pp)
                                                && bg_layer(ui.ctx(), lp)
                                        })
                                        .unwrap_or(false);
                                    // 44px:低于换位阈值 48,高于 egui 的 20——
                                    // 触控板/魔术鼠标点按常带 20-40px 晃动,这里兜底
                                    if rel_btn == g_btn && lp_ok && max_d <= 44.0 {
                                        tab_dbg(format!(
                                            "release {lp:?} HIT tab{i} btn{rel_btn} max_d={max_d:.1} -> {}",
                                            if g_close || g_btn == 1u8 { "CLOSE" } else { "ACTIVATE" }
                                        ));
                                        if g_close || g_btn == 1u8 {
                                            ev.closed = true;
                                        } else {
                                            ev.activated = true;
                                        }
                                    } else {
                                        let why = if rel_btn != g_btn {
                                            format!("btn{rel_btn}!={g_btn}")
                                        } else if !lp.is_some() {
                                            "no-pos".into()
                                        } else if !tab_rect.contains(lp.unwrap()) {
                                            format!("lp-outside {lp:?}")
                                        } else if !tab_rect.contains(pp) {
                                            "pp-outside(tab moved)".into()
                                        } else if !bg_layer(ui.ctx(), lp.unwrap()) {
                                            format!(
                                                "layer={:?}",
                                                ui.ctx().memory(|m| m.layer_id_at(lp.unwrap()))
                                            )
                                        } else {
                                            format!("max_d={max_d:.1}>44")
                                        };
                                        tab_dbg(format!(
                                            "release {lp:?} DEAD tab{i} btn{rel_btn} max_d={max_d:.1} why={why}"
                                        ));
                                    }
                                }
                            }
                            if ev.closed {
                                ev.activated = false;
                            }
                            if renaming_now {
                                rename = Some((i, draft_owned.unwrap_or_default()));
                                if ev.rename_commit {
                                    if let Some(t) = app.tabs.get_mut(i) {
                                        t.title = rename.clone().unwrap().1;
                                    }
                                    rename = None;
                                    app.mark_session_dirty();
                                } else if ev.rename_cancel {
                                    rename = None;
                                }
                            }
                            if ev.activated {
                                activate = Some(i);
                            }
                            if ev.closed {
                                close = Some(i);
                            }
                            if let Some(m) = ev.menu {
                                match m {
                                    0 => close_set.extend((0..app.tabs.len()).filter(|j| *j != i)),
                                    1 => close_set.extend(0..i),
                                    2 => close_set.extend(i + 1..app.tabs.len()),
                                    // 右键「重命名标签…」:双击触发已删(误触率高且会取消切换)
                                    _ => rename = Some((i, title.clone())),
                                }
                            }
                            // 拖拽排序累计
                            if ev.drag_delta != 0.0 {
                                match &mut drag {
                                    Some((di, acc)) if *di == i => *acc += ev.drag_delta,
                                    None => drag = Some((i, ev.drag_delta)),
                                    _ => {}
                                }
                            }
                            if i == app.active_tab {
                                active_rect = Some(tab_rect);
                            }
                        }
                        // “全部标签”固定到右侧(见下方 controls_ui),不放在滚动内容里
                    });
                    if active_changed {
                        if let Some(rect) = active_rect {
                            // 只在激活标签(部分)不可见时才滚入居中——原来每次激活都
                            // 强制居中,快速连点时上一次激活的瞬跳会把下一个点击目标
                            // 挪走(真机日志实锤:max_d=0 的死点击,松开落在标签外)
                            let vp = ui.clip_rect();
                            let out_of_view =
                                rect.left() < vp.left() + 2.0 || rect.right() > vp.right() - 2.0;
                            if out_of_view {
                                ui.scroll_to_rect_animation(
                                    rect,
                                    Some(egui::Align::Center),
                                    egui::style::ScrollAnimation::none(),
                                );
                            }
                        }
                    }
                });
            TABBAR_OFFSET_X.store(
                scroll_out.state.offset.x.to_bits(),
                std::sync::atomic::Ordering::Relaxed,
            );
            // 固定右侧控件:“全部标签”。新建查询只有顶部工具栏那一个入口(⌘T),
            // 这里原来的 ＋ 是重复的
            let mut controls_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(controls_rect)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            let _ = theme::tool_menu(
                &mut controls_ui,
                None,
                ui_kit::t!("All tabs", "全部标签"),
                "",
                |ui| {
                    ui.set_min_width(220.0);
                    for (i, t) in app.tabs.iter().enumerate() {
                        let sel = i == app.active_tab;
                        ui.horizontal(|ui| {
                            if theme::menu_item_ex(ui, &t.title, sel, false, true).clicked() {
                                activate = Some(i);
                                ui.close_menu();
                            }
                        });
                    }
                },
            );
        });

    ctx.memory_mut(|m| {
        m.data
            .insert_temp(egui::Id::new("tabbar-active"), app.active_tab)
    });

    // 松开清零拖拽累计:残留 acc 会叠加进后续点击的手抖,≥48px 时普通点击
    // 触发换位——标签自己跳走,用户看到的就是"点了没反应/乱跳"
    if ctx.input(|i| i.pointer.any_released()) {
        drag = None;
        ctx.memory_mut(|m| {
            m.data
                .remove_temp::<(usize, f32)>(egui::Id::new("tab-drag"))
        });
    }
    // 拖拽:累计位移超过 48px 与相邻标签交换(一帧一次,余量下一帧继续)
    if let Some((mut di, mut acc)) = drag {
        let threshold = 48.0f32;
        if acc.abs() >= threshold {
            let dir = acc.signum();
            let target = di as i64 + dir as i64;
            if target >= 0 && (target as usize) < app.tabs.len() {
                let t = target as usize;
                app.tabs.swap(di, t);
                if di == app.active_tab {
                    app.active_tab = t;
                } else if t == app.active_tab {
                    app.active_tab = di;
                }
                acc -= threshold * dir;
                di = t;
                app.mark_session_dirty();
            } else {
                acc = 0.0;
            }
        }
        if acc.abs() > 1.0 {
            let di = di.min(app.tabs.len().saturating_sub(1));
            ctx.memory_mut(|m| m.data.insert_temp(egui::Id::new("tab-drag"), (di, acc)));
        } else {
            ctx.memory_mut(|m| {
                m.data
                    .remove_temp::<(usize, f32)>(egui::Id::new("tab-drag"))
            });
        }
    }
    // 重命名状态存回 temp(下一帧继续编辑)
    if let Some(st) = &rename {
        ctx.memory_mut(|m| m.data.insert_temp(egui::Id::new("tab-rename"), st.clone()));
    } else {
        ctx.memory_mut(|m| {
            m.data
                .remove_temp::<(usize, String)>(egui::Id::new("tab-rename"))
        });
    }
    let had_close = !close_set.is_empty() || close.is_some();
    if !close_set.is_empty() {
        for i in close_set.into_iter().rev() {
            app.close_tab(i);
        }
    } else if let Some(i) = close {
        app.close_tab(i);
    }
    // 关闭任何标签后清掉重命名状态,避免索引落空后“下一个标签”被误当成重命名输入框,
    // 表现为点击/右键/关闭都失灵。
    if had_close {
        rename = None;
    }
    if let Some(i) = activate {
        app.active_tab = i;
    }
}

pub struct TabEvents {
    pub activated: bool,
    pub closed: bool,
    pub menu: Option<u8>,
    pub drag_delta: f32,
    pub rename_commit: bool,
    pub rename_cancel: bool,
}

/// 自绘单个标签:DBX 式方框(细描边;激活态薄荷绿淡底)
fn draw_one_tab(
    ui: &mut egui::Ui,
    active: bool,
    title: &str,
    glyph: u8,
    mut rename_draft: Option<&mut String>,
) -> (TabEvents, egui::Rect) {
    let p = theme::c();
    let h = theme::tabbar_h() - 1.0;
    let font = egui::FontId::proportional(theme::fs_tab());
    let title_g =
        ui.painter()
            .layout_no_wrap(title.to_string(), font.clone(), Color32::PLACEHOLDER);
    let w = (title_g.size().x + 76.0).clamp(108.0, 240.0);
    let title_g = icons::text_galley(
        ui.painter(),
        title.to_string(),
        font.clone(),
        Color32::PLACEHOLDER,
        w - 76.0,
    );
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), Sense::click_and_drag());
    let close_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 16.0, rect.center().y),
        egui::vec2(22.0, 22.0),
    );
    let close_hovered = resp.hovered()
        && resp
            .hover_pos()
            .map(|p| close_rect.contains(p))
            .unwrap_or(false);
    let mut activated = resp.clicked();
    let mut closed = resp.middle_clicked();
    // × 的归属统一由外层手势层按「按下位置」判定(单一标准);
    // egui 通道仅作静态场景的冗余兜底,不再按释放位置分流
    let drag_delta = if resp.dragged() {
        resp.drag_delta().x
    } else {
        0.0
    };
    let mut rename_commit = false;
    let mut rename_cancel = false;
    let mut menu: Option<u8> = None;
    let _ = resp.clone().context_menu(|ui| {
        if theme::menu_item(ui, &ui_kit::t!("Close Others", "关闭其他")).clicked() {
            menu = Some(0);
            ui.close_menu();
        }
        if theme::menu_item(ui, &ui_kit::t!("Close Left", "关闭左侧")).clicked() {
            menu = Some(1);
            ui.close_menu();
        }
        if theme::menu_item(ui, &ui_kit::t!("Close Right", "关闭右侧")).clicked() {
            menu = Some(2);
            ui.close_menu();
        }
        // 重命名从双击迁来:双击易误触(快连点两下就弹输入框还取消切换)
        if theme::menu_item(ui, &ui_kit::t!("Rename Tab…", "重命名标签…"))
            .clicked()
        {
            menu = Some(3);
            ui.close_menu();
        }
    });

    let painter = ui.painter();
    // CPUI 线式页签:没有方框;激活 = 贴底 2px 文字色下划线(压在标签条的发丝线上,
    // 经典线页签收口),悬停垫淡底;未激活只有次级文字。激活语义从"强调色底/描边"
    // 改为"文字变亮 + 下划线"(批次83 的 accent 纪律让位给 CPUI 观感)
    if !active && resp.hovered() {
        painter.rect_filled(rect, 0, theme::tint(p.text, 10));
    }
    if active {
        // 下划线贴"可见底"画:标签条的内容区裁剪比标签矩形矮 ~5.5px(ScrollArea
        // 内容对齐的怪癖,探针实测 rect.bottom=82.5 / clip.bottom=77,旧方框的底边
        // 一直被裁掉、只是被整块填充色掩盖),按 rect.bottom 画整条都落在裁剪区外
        let y = painter.clip_rect().bottom().min(rect.bottom()) - 1.0;
        painter.line_segment(
            [
                egui::pos2(rect.left() + 12.0, y),
                egui::pos2(rect.right() - 12.0, y),
            ],
            egui::Stroke::new(2.0, p.text),
        );
    }
    icons::tab_glyph(
        ui,
        glyph,
        if active { p.text } else { p.text2 },
        rect.left() + 14.0,
        rect.center().y,
    );
    let tcol = if active { p.text } else { p.text2 };
    if let Some(draft) = rename_draft.as_deref_mut() {
        let iren = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 30.0, rect.center().y - 11.0),
            egui::pos2(rect.right() - 28.0, rect.center().y + 11.0),
        );
        let mut rui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(iren)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let r = rui.add(
            egui::TextEdit::singleline(draft)
                .font(egui::FontId::proportional(theme::fs_tab()))
                .frame(false)
                .desired_width(iren.width()),
        );
        // 按下「起点」在重命名框之外即退出(只看 primary_pressed 当帧)。
        // 用 primary_pressed 而非 primary_down:框内按下拖选文本、指针越出框缘
        // 属于正常拖选,不能当退出;框外按下(click 或 drag 起点)则立即退出——
        // egui 0.31 的 TextEdit 只在回车时交焦点,不主动 surrender 的话
        // request_focus 每帧把焦点抢回,重命名粘死(⌘W 拦死、右键无菜单)
        let press_outside = ui.input(|i| i.pointer.primary_pressed()) && !r.hovered();
        if press_outside && r.has_focus() {
            ui.memory_mut(|mem| mem.surrender_focus(r.id));
        }
        if !press_outside {
            r.request_focus();
        }
        // 单行 TextEdit 在 Enter 当帧自行 surrender 焦点,has_focus 已变 false:
        // 提交判定要认「本帧曾持有(lost_focus)或仍持有」两种形态
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        rename_commit = enter && (r.has_focus() || r.lost_focus());
        rename_cancel =
            (press_outside || ui.input(|i| i.key_pressed(egui::Key::Escape))) && !rename_commit;
    } else {
        let text_painter = ui.painter().with_clip_rect(egui::Rect::from_min_max(
            egui::pos2(rect.left() + 32.0, rect.top()),
            egui::pos2(rect.right() - 30.0, rect.bottom()),
        ));
        text_painter.galley(
            egui::pos2(rect.left() + 32.0, rect.center().y - title_g.size().y / 2.0),
            title_g,
            tcol,
        );
    }

    if close_hovered {
        ui.painter()
            .rect_filled(close_rect.shrink(2.0), egui::CornerRadius::same(5), theme::tint(p.text, 26));
    }
    let xcol = if close_hovered {
        p.text
    } else if active {
        p.text2
    } else {
        p.muted
    };
    icons::paint_close(ui.painter(), close_rect.center(), 4.0, xcol);
    (
        TabEvents {
            activated,
            closed,
            menu,
            drag_delta,
            rename_commit,
            rename_cancel,
        },
        rect,
    )
}

/// 幽灵文字按钮(DBX 工具栏款:无边框无底色,悬停淡底;12px)

/// 查询栏 WHERE 芯片(漏斗 + 等宽 WHERE,DBX 蓝);有生效条件时点亮,筛选栏打开时带淡底

/// 查询栏 ORDER BY 芯片(DBX 橙等宽):显示当前排序列;菜单里选列与方向,或清除。
/// 返回排序请求(Some(None)=清除):经 SetSort 动作落地,不在这里改状态
fn order_chip(
    ui: &mut egui::Ui,
    tab: &mut TableTab,
) -> Option<Option<(String, bool)>> {
    let label = match &tab.sort {
        Some((col, asc)) => {
            format!("ORDER BY {} {}", icons::clip(col, 16), if *asc { "↑" } else { "↓" })
        }
        None => "ORDER BY".to_string(),
    };
    let mut pick: Option<(String, bool)> = None;
    let mut clear = false;
    let _ = theme::tool_menu(
        ui,
        Some(&icons::LIST_FILTER),
        &label,
        "",
        |ui| {
            ui.set_min_width(200.0);
            let cols: Vec<String> = tab
                .columns
                .iter()
                .filter(|c| !tab.hidden_cols.contains(c))
                .cloned()
                .collect();
            for c in cols {
                let cur = tab
                    .sort
                    .as_ref()
                    .filter(|(sc, _)| *sc == c)
                    .map(|(_, a)| *a);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if theme::menu_item_ex(ui, &format!("{c} ↑"), cur == Some(true), false, true)
                        .clicked()
                    {
                        pick = Some((c.clone(), true));
                        ui.close_menu();
                    }
                    if theme::menu_item_ex(ui, &format!("{c} ↓"), cur == Some(false), false, true)
                        .clicked()
                    {
                        pick = Some((c.clone(), false));
                        ui.close_menu();
                    }
                });
            }
            if tab.sort.is_some() {
                ui.separator();
                if theme::menu_item_rich(ui, RichText::new(ui_kit::t!("Clear Sort", "清除排序")).size(theme::fs_px(12.0)))
                    .clicked()
                {
                    clear = true;
                    ui.close_menu();
                }
            }
        },
    );
    if let Some((c, asc)) = pick {
        if tab.sort != Some((c.clone(), asc)) {
            return Some(Some((c, asc)));
        }
    }
    if clear && tab.sort.is_some() {
        return Some(None);
    }
    None
}

// ---------------------------------------------------------------- 表数据视图

pub(crate) fn draw_table_view(
    ctx: &egui::Context,
    tab_id: &str,
    tab: &mut TableTab,
    conns: &[shujing_core::ConnInfo],
) -> Vec<TabAction>  {    let mut actions = Vec::new();
    let tab_id_s = tab_id.to_string();
    let p = theme::c();
    let mysql_quote_flag = crate::app::mysql_quote(conns, &tab.conn_id);
    let dialect_flag = crate::app::sql_dialect(conns, &tab.conn_id);

    let mut toolbar_copy: Option<String> = None;
    let mut toolbar_menu: Option<TabAction> = None;
    // 页面工具栏「导出」菜单选中的格式(0 CSV / 1 Excel / 2 SQL)
    let mut export: Option<u8> = None;
    // ---- 查询栏(36pt,DBX 式):WHERE / ORDER BY 芯片 + 快速筛选;右侧 更多/刷新/新增行/保存/丢弃
    egui::TopBottomPanel::top("table_querybar")
        .show_separator_line(false)
        .exact_height(theme::querybar_h())
        .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin {
            left: 14,
            right: 10,
            top: 0,
            bottom: 0,
        }))
        .show(ctx, |ui| {
            theme::hairline_top(ui);
            ui.horizontal_centered(|ui| {
                // 窄窗口(脏状态更窄)把"新增行"收进 ···,给芯片和筛选框让位
                let compact = ui.available_width()
                    < if tab.changes.is_empty() {
                        900.0
                    } else {
                        1040.0
                    };
                ui.spacing_mut().item_spacing.x = 6.0;

                // WHERE 芯片:开关字段/自由模式筛选栏;已有生效条件时点亮
                let where_active = tab
                    .applied_where
                    .as_deref()
                    .is_some_and(|w| !w.trim().is_empty())
                    || !tab.conds.is_empty();
                let wr = theme::where_chip(ui, where_active, tab.filter_bar_open);
                wr.clone().tip(ui_kit::t!(
                    "Build a WHERE clause (field mode / free SQL)",
                    "构建 WHERE 条件(字段模式 / 自由 SQL)"
                ));
                if wr.clicked() {
                    tab.filter_bar_open = !tab.filter_bar_open;
                }

                // ORDER BY 芯片:菜单里直接选排序列与方向
                if let Some(sort) = order_chip(ui, tab) {
                    actions.push(TabAction::SetSort {
                        tab_id: tab_id_s.clone(),
                        sort,
                    });
                }

                // 快速筛选:全列模糊匹配,回车应用
                let fresp = theme::filter_box(
                    ui,
                    "table-filter",
                    &mut tab.filter,
                    ui_kit::t!("Filter rows (⌘F)", "筛选行 (⌘F)"),
                    if compact { 150.0 } else { 220.0 },
                );
                fresp.clone().tip(ui_kit::t!(
                    "Press Enter to filter (fuzzy match across all columns)",
                    "回车应用筛选(全列模糊匹配)"
                ));
                let enter = fresp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if enter {
                    let new_filter =
                        (!tab.filter.trim().is_empty()).then(|| tab.filter.trim().to_string());
                    if new_filter != tab.active_filter {
                        actions.push(TabAction::ApplyTableFilter {
                            tab_id: tab_id_s.clone(),
                            filter: new_filter,
                        });
                    }
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if !tab.changes.is_empty() {
                        let save_label = ui_kit::tf!("Save {}", "保存 {}", tab.changes.len());
                        let save =
                            theme::button_shortcut(ui, &save_label, "⌘S", theme::BtnKind::Success);
                        save.clone().tip(ui_kit::t!(
                            "Save all unsaved changes (⌘S)",
                            "保存全部未保存修改 (⌘S)"
                        ));
                        if save.clicked() {
                            actions.push(TabAction::SaveChanges {
                                tab_id: tab_id_s.clone(),
                            });
                        }
                        let discard = theme::button(
                            ui,
                            ui_kit::t!("Discard Changes", "丢弃修改"),
                            theme::BtnKind::Danger,
                        );
                        discard.clone().tip(ui_kit::t!(
                            "Discard unsaved cell changes",
                            "丢弃未保存的单元格修改"
                        ));
                        if discard.clicked() {
                            actions.push(TabAction::DiscardChanges {
                                tab_id: tab_id_s.clone(),
                            });
                        }
                    }
                    // 表结构 / 设计表(批次131:从表格上方的独立行并入本工具栏,
                    // 消掉"上下两条工具栏"的怪观感;右到左布局,排脏状态按钮左边)
                    if theme::tool_button(
                        ui,
                        Some(&icons::PENCIL_RULER),
                        ui_kit::t!("Design Table", "设计表"),
                        "",
                    ) {
                        actions.push(TabAction::OpenDesigner {
                            conn_id: tab.conn_id.clone(),
                            table: tab.table.clone(),
                            database: tab.database.clone(),
                        });
                    }
                    if theme::tool_button(
                        ui,
                        Some(&icons::TABLE_PROPS),
                        ui_kit::t!("Structure", "表结构"),
                        "",
                    ) {
                        actions.push(TabAction::OpenStructure {
                            conn_id: tab.conn_id.clone(),
                            table: tab.table.clone(),
                            database: tab.database.clone(),
                        });
                    }
                    let conn_is_mongo = conns
                        .iter()
                        .any(|c| c.id == tab.conn_id && c.db_type == shujing_core::DbType::Mongo);
                    let more = theme::tool_menu(
                        ui,
                        Some(&icons::ELLIPSIS),
                        "",
                        ui_kit::t!("More actions", "更多操作"),
                        |ui| {
                            // 这里只放"这一页怎么看":列显隐与复制格式。全局功能(数据传输/对比、
                            // 外观、设置)在顶部应用工具栏,导出在页面工具栏的「导出」,整行详情在
                            // 单元格右键菜单——此前各有一份,是重复入口
                            ui.set_min_width(180.0);
                            if compact {
                                if theme::menu_item(ui, &ui_kit::t!("Add Row", "新增行")).clicked() {
                                    tab.insert_form = Some(
                                        tab.columns
                                            .iter()
                                            .map(|c| (c.clone(), String::new()))
                                            .collect(),
                                    );
                                    ui.close_menu();
                                }
                                ui.separator();
                            }
                            // Mongo 文档操作(只读浏览之外的 v2 编辑)
                            if conn_is_mongo {
                                ui.separator();
                                if theme::menu_item(ui, &ui_kit::t!(
                                        "Insert Document (JSON)…",
                                        "插入文档(JSON)…"
                                    ))
                                    .clicked()
                                {
                                    actions.push(TabAction::MongoInsertDoc {
                                        tab_id: tab_id_s.clone(),
                                    });
                                    ui.close_menu();
                                }
                                if theme::menu_item(ui, &ui_kit::t!("Edit Selected Document…", "编辑选中文档…"))
                                    .clicked()
                                {
                                    actions.push(TabAction::MongoEditDoc {
                                        tab_id: tab_id_s.clone(),
                                    });
                                    ui.close_menu();
                                }
                                if theme::menu_item(ui, &ui_kit::t!(
                                        "Delete Selected Documents…",
                                        "删除选中文档…"
                                    ))
                                    .clicked()
                                {
                                    actions.push(TabAction::MongoDeleteDoc {
                                        tab_id: tab_id_s.clone(),
                                    });
                                    ui.close_menu();
                                }
                                if theme::menu_item(ui, &ui_kit::t!(
                                        "Import Documents (JSON)…",
                                        "批量导入文档(JSON)…"
                                    ))
                                    .clicked()
                                {
                                    actions.push(TabAction::MongoImport {
                                        tab_id: tab_id_s.clone(),
                                    });
                                    ui.close_menu();
                                }
                                if theme::menu_item(ui, &ui_kit::t!("Manage Indexes…", "索引管理…"))
                                    .clicked()
                                {
                                    actions.push(TabAction::MongoIndexes {
                                        tab_id: tab_id_s.clone(),
                                    });
                                    ui.close_menu();
                                }
                                if theme::menu_item(ui, &ui_kit::t!("Export Collection JSON…", "导出集合 JSON…"))
                                    .clicked()
                                {
                                    actions.push(TabAction::MongoExportJson {
                                        tab_id: tab_id_s.clone(),
                                    });
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                            if theme::menu_item(ui, &ui_kit::t!("Copy page as TSV", "复制本页为 TSV")).clicked() {
                                toolbar_copy = Some(export_rows_text(
                                    tab.columns.as_slice(),
                                    tab.rows.as_slice(),
                                    '\t',
                                ));
                                ui.close_menu();
                            }
                            if theme::menu_item(ui, &ui_kit::t!("Copy page as Markdown", "复制本页为 Markdown"))
                                .clicked()
                            {
                                toolbar_copy = Some(export_rows_markdown(
                                    tab.columns.as_slice(),
                                    tab.rows.as_slice(),
                                ));
                                ui.close_menu();
                            }
                            if theme::menu_item(ui, &ui_kit::t!("Copy page as JSON", "复制本页为 JSON"))
                                .clicked()
                            {
                                toolbar_copy = Some(export_rows_json(
                                    tab.columns.as_slice(),
                                    tab.rows.as_slice(),
                                ));
                                ui.close_menu();
                            }
                            if theme::menu_item(ui, &ui_kit::t!("Copy page as INSERT", "复制本页为 INSERT 语句"))
                                .clicked()
                            {
                                toolbar_copy = Some(export_rows_inserts(
                                    &tab.table,
                                    tab.columns.as_slice(),
                                    tab.rows.as_slice(),
                                    dialect_flag,
                                ));
                                ui.close_menu();
                            }
                            ui.separator();
                            ui.label(
                                RichText::new(ui_kit::t!("Show Columns", "显示列"))
                                    .size(theme::fs_px(10.5))
                                    .color(p.muted),
                            );
                            for c in tab.columns.clone() {
                                let mut shown = !tab.hidden_cols.contains(&c);
                                if theme::checkbox(ui, &mut shown, &c).changed() {
                                    if shown {
                                        tab.hidden_cols.retain(|h| h != &c);
                                    } else {
                                        tab.hidden_cols.push(c.clone());
                                    }
                                    // 可视列序变化:单元格级可视坐标状态全部失效,清掉防错位
                                    tab.sel_range = None;
                                    tab.drag_sel = None;
                                    tab.drag_row = None;
                                    tab.selected = None;
                                    tab.editing = None;
                                }
                            }
                            theme::checkbox(
                                ui,
                                &mut tab.show_rowno,
                                ui_kit::t!("Row Numbers", "行号"),
                            );
                            if theme::menu_item(ui, &ui_kit::t!("Show All Columns", "显示全部列"))
                                .clicked()
                            {
                                let had_hidden = !tab.hidden_cols.is_empty();
                                tab.hidden_cols.clear();
                                if had_hidden {
                                    tab.sel_range = None;
                                    tab.drag_sel = None;
                                    tab.drag_row = None;
                                    tab.selected = None;
                                    tab.editing = None;
                                }
                            }
                            // 每页行数已移至底栏快捷设置
                        },
                    );

                    // 导出:页面工具栏这一处(原先底栏和 ··· 菜单各有一份)
                    let _ = theme::tool_menu(
                        ui,
                        Some(&icons::DOWNLOAD),
                        ui_kit::t!("Export", "导出"),
                        "",
                        |ui| {
                            ui.set_min_width(170.0);
                            if theme::menu_item(ui, &ui_kit::t!("Export CSV", "导出 CSV")).clicked() {
                                export = Some(0);
                                ui.close_menu();
                            }
                            if theme::menu_item(ui, &ui_kit::t!("Export Excel (.xlsx)", "导出 Excel(.xlsx)"))
                                .clicked()
                            {
                                export = Some(1);
                                ui.close_menu();
                            }
                            if theme::menu_item(ui, &ui_kit::t!("Export SQL", "导出 SQL")).clicked() {
                                export = Some(2);
                                ui.close_menu();
                            }
                            if theme::menu_item(ui, &ui_kit::t!("Preview Parquet File…", "预览 Parquet 文件…"))
                                .clicked()
                            {
                                toolbar_menu = Some(TabAction::PreviewParquet);
                                ui.close_menu();
                            }
                        },
                    );

                    if !tab.loading
                        && icons::refresh(ui, p.text2)
                            .tip(ui_kit::t!("Refresh (⌘R)", "刷新 (⌘R)"))
                            .clicked()
                    {
                        actions.push(TabAction::Reload {
                            tab_id: tab_id_s.clone(),
                        });
                    }

                    if !compact {
                        // 新增行(窄窗口收进 ··· 菜单)
                        if theme::tool_button(
                            ui,
                            Some(&icons::PLUS),
                            ui_kit::t!("Add Row", "新增行"),
                            ui_kit::t!("Insert a new row", "插入一行新数据"),
                        ) {
                            tab.insert_form = Some(
                                tab.columns
                                    .iter()
                                    .map(|c| (c.clone(), String::new()))
                                    .collect(),
                            );
                        }
                    }
                });
            });
            theme::hairline_bottom(ui);
        });

    if let Some(a) = toolbar_menu {
        actions.push(a);
    }
    if toolbar_copy.is_some() {
        actions.push(TabAction::CopyToClipboard {
            text: toolbar_copy.take().unwrap_or_default(),
            toast: ui_kit::t!("Copied to clipboard", "已复制到剪贴板").to_string(),
        });
    }

    // ---- 底部状态栏(34pt):共 N 行 | 已筛选 | 耗时;右侧翻页
    let mut clear_filter = false;
    let mut page_size_req: Option<usize> = None;
    egui::TopBottomPanel::bottom("table_pager")
        .show_separator_line(false)
        .exact_height(theme::footer_h())
        .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin {
            left: 14,
            right: 12,
            top: 0,
            bottom: 0,
        }))
        .show(ctx, |ui| {
            theme::hairline_top(ui);
            ui.horizontal_centered(|ui| {
                let compact_footer = ui.available_width() < 1000.0;
                // 面包屑(批次131:从表格上方的独立行并入状态栏):连接 / 库 › 表;
                // 错误与加载中一并挪来——原内容头整行删除,表格上方只剩一条工具栏
                if !compact_footer {
                    if let Some(cn) = conns.iter().find(|c| c.id == tab.conn_id) {
                        ui.label(RichText::new(&cn.name).size(theme::fs_px(11.5)).color(p.muted));
                        ui.label(RichText::new("/").size(theme::fs_px(11.5)).color(p.muted));
                    }
                }
                if let Some(db) = tab.database.as_deref().filter(|d| !d.is_empty()) {
                    ui.label(RichText::new(db).size(theme::fs_px(11.5)).color(p.muted));
                    ui.label(RichText::new("›").size(theme::fs_px(11.5)).color(p.muted));
                }
                ui.label(RichText::new(&tab.table).size(theme::fs_px(11.5)).color(p.text));
                if let Some(err) = &tab.error {
                    let resp = ui.label(
                        RichText::new(icons::clip(err, 60)).size(theme::fs_px(11.5)).color(p.red),
                    );
                    resp.tip(err.clone());
                }
                if tab.loading {
                    ui.add(egui::Spinner::new().size(theme::fs_px(11.0)).color(p.muted));
                }
                theme::vsep(ui);
                // 固定宽度槽位:COUNT(*) 异步到达时文本从"行数未知"变"共 1,234,567 行",
                // 若随内容伸缩会把右侧「每页 N ▾/清除筛选」顶走几十 px——按压中的
                // 点击落空。固定槽位,文本左对齐画在槽内
                let total_text = match tab.total {
                    Some(t) => {
                        ui_kit::tf!("{} rows", "共 {} 行", icons::thousands(t))
                    }
                    None => ui_kit::t!("Unknown rows", "行数未知").to_string(),
                };
                let (slot, _) = ui.allocate_exact_size(egui::vec2(92.0, 18.0), Sense::hover());
                ui.painter().text(
                    slot.left_top() + egui::vec2(0.0, slot.height() / 2.0),
                    egui::Align2::LEFT_CENTER,
                    total_text,
                    egui::FontId::proportional(theme::fs_px(11.5)),
                    p.text2,
                );
                // 列数(DBX 式:行数后紧跟列数与耗时)
                let shown_cols = tab
                    .columns
                    .iter()
                    .filter(|c| !tab.hidden_cols.contains(c))
                    .count();
                ui.label(
                    RichText::new(format!(
                        "{} {}",
                        shown_cols,
                        ui_kit::t!("cols", "列")
                    ))
                    .size(theme::fs_px(11.5))
                    .color(p.text2),
                );
                if let Some(ms) = tab.last_elapsed_ms {
                    theme::vsep(ui);
                    ui.label(RichText::new(format!("{ms} ms")).size(theme::fs_px(11.5)).color(p.text2));
                }
                // SQL 预览(DBX 式):底栏中段显示当前数据对应的 SQL,mono 灰字可截断,
                // 悬停看全句——用户能随时知道表格当前"凭什么条件/排序"取数
                if !tab.load_sql.is_empty() && !compact_footer {
                    theme::vsep(ui);
                    let (slot, resp) =
                        ui.allocate_exact_size(egui::vec2(320.0, 18.0), Sense::hover());
                    let clip_sql = icons::clip(&tab.load_sql, 66);
                    ui.painter().text(
                        slot.left_top() + egui::vec2(0.0, slot.height() / 2.0),
                        egui::Align2::LEFT_CENTER,
                        clip_sql,
                        theme::mono(11.0),
                        p.muted,
                    );
                    resp.tip(&tab.load_sql);
                }
                if let Some(f) = tab.active_filter.clone() {
                    theme::vsep(ui);
                    let clip = if compact_footer { 10 } else { 20 };
                    ui.label(
                        RichText::new(ui_kit::tf!("Filtered \"{}\"", "已筛选「{}」", icons::clip(&f, clip)))
                        .size(theme::fs_px(11.5))
                        .color(p.accent),
                    );
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::click());
                    if resp.hovered() {
                        ui.painter()
                            .rect_filled(rect, egui::CornerRadius::same(theme::radius_small() as u8), p.elevated);
                    }
                    icons::paint_close(
                        ui.painter(),
                        rect.center(),
                        3.2,
                        if resp.hovered() { p.text } else { p.muted },
                    );
                    resp.clone().tip(ui_kit::t!("Clear Filter", "清除筛选"));
                    if resp.clicked() {
                        clear_filter = true;
                    }
                }
                if !tab.changes.is_empty() {
                    theme::vsep(ui);
                    ui.label(
                        RichText::new(ui_kit::tf!("{} unsaved", "{} 处未保存", tab.changes.len()))
                        .size(theme::fs_px(11.5))
                        .color(p.green),
                    );
                }
                if let Some(r) = tab.sel_range {
                    let ((r1, c1), (r2, c2)) = norm_range(r);
                    if r2 > r1 || c2 > c1 {
                        theme::vsep(ui);
                        let msg = ui_kit::tf!("Selected {}×{}", "已选 {}×{}", r2 - r1 + 1, c2 - c1 + 1);
                        ui.label(RichText::new(msg).size(theme::fs_px(11.5)).color(p.accent))
                            .tip(ui_kit::t!(
                                "Type and press Enter to fill · ⌘C copy · ⌘V paste (block from the top-left cell, or fill the selection) · Delete for NULL",
                                "输入值回车填充 · ⌘C 复制 · ⌘V 粘贴(整块从左上角贴入,单值则填充整个选区)· Delete 置 NULL"
                            ));
                    }
                } else if tab.multi_sel.len() > 1 {
                    theme::vsep(ui);
                    let msg = ui_kit::tf!("Selected {} rows", "已选 {} 行", tab.multi_sel.len());
                    ui.label(RichText::new(msg).size(theme::fs_px(11.5)).color(p.accent))
                        .tip(ui_kit::t!(
                            "⌘C copy · right-click a row for batch delete",
                            "⌘C 复制 · 行右键批量删除"
                        ));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let total_pages = tab
                        .total
                        .map(|t| (t.div_ceil(tab.page_size as u64) as usize).max(1));
                    let at_first = tab.page <= 1;
                    let at_last = match total_pages {
                        Some(n) => tab.page >= n,
                        None => tab.rows.len() < tab.page_size,
                    };
                    let next = icons::chevron(ui, false, if at_last { p.muted } else { p.text2 });
                    if !at_last && next.clicked() {
                        actions.push(TabAction::SetPage {
                            tab_id: tab_id_s.clone(),
                            page: tab.page + 1,
                        });
                    }
                    // 页码可编辑:大表几百页,只有前后翻页不够用(点入/回车跳到第 N 页)
                    let page_edit_id = egui::Id::new(("page-jump", &tab_id_s));
                    let mut editing_page = ui
                        .memory(|m| m.data.get_temp::<(bool, String)>(page_edit_id))
                        .unwrap_or((false, String::new()));
                    let (editing, page_draft) = (&mut editing_page.0, &mut editing_page.1);
                    let label = match total_pages {
                        Some(n) => format!("{} / {n}", tab.page),
                        None => format!("{}", tab.page),
                    };
                    if *editing {
                        // 带边框的输入框夹在箭头按钮的 4px 节奏里视觉贴死:前后各垫 4px
                        ui.add_space(4.0);
                        let resp = ui.add_sized(egui::vec2(46.0, 20.0), egui::TextEdit::singleline(page_draft).font(theme::mono(11.5)));
                        ui.add_space(4.0);
                        resp.request_focus();
                        let commit = resp.lost_focus()
                            || ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
                        if commit || cancel {
                            if commit && !page_draft.trim().is_empty() {
                                if let Ok(n) = page_draft.trim().parse::<usize>() {
                                    if n >= 1 {
                                        let target = match total_pages {
                                            Some(total) => n.min(total),
                                            None => n,
                                        };
                                        if target != tab.page {
                                            actions.push(TabAction::SetPage {
                                                tab_id: tab_id_s.clone(),
                                                page: target,
                                            });
                                        }
                                    }
                                }
                            }
                            *editing = false;
                            page_draft.clear();
                        }
                    } else {
                        let (lrect, lresp) =
                            ui.allocate_exact_size(egui::vec2(64.0, 20.0), egui::Sense::click());
                        ui.painter().rect_filled(
                            lrect,
                            egui::CornerRadius::same(theme::radius_small() as u8),
                            if lresp.hovered() { p.input_bg } else { egui::Color32::TRANSPARENT },
                        );
                        ui.painter().text(
                            lrect.center(),
                            egui::Align2::CENTER_CENTER,
                            &label,
                            egui::FontId::proportional(theme::fs_px(12.0)),
                            if lresp.hovered() { p.text } else { p.text2 },
                        );
                        if total_pages.is_some() {
                            lresp.clone().tip(ui_kit::t!(
                                "Click to jump to a page",
                                "点击输入页码跳转"
                            ));
                        }
                        let lresp = lresp.on_hover_cursor(egui::CursorIcon::Text);
                        if lresp.clicked() && total_pages.is_some() {
                            *editing = true;
                            page_draft.clear();
                        }
                    }
                    ui.memory_mut(|m| m.data.insert_temp(page_edit_id, editing_page));
                    let prev = icons::chevron(ui, true, if at_first { p.muted } else { p.text2 });
                    if !at_first && prev.clicked() {
                        actions.push(TabAction::SetPage {
                            tab_id: tab_id_s.clone(),
                            page: tab.page.saturating_sub(1),
                        });
                    }
                    // 每页行数(DBX 式"100 行/页 ▾")
                    theme::vsep(ui);
                    let size_opts = [50usize, 100, 200, 500];
                    let size_label = ui_kit::tf!("{} rows / page", "{} 行/页", tab.page_size);
                    let _ = theme::tool_menu(ui, None, &size_label, "", |ui| {
                        ui.set_min_width(90.0);
                        for n in size_opts {
                            let label = ui_kit::tf!("{n} rows", "{n} 行");
                            if theme::menu_item_ex(ui, &label, tab.page_size == n, false, true)
                                .clicked()
                            {
                                if tab.page_size != n {
                                    page_size_req = Some(n);
                                }
                                ui.close_menu();
                            }
                        }
                    });
                });
            });
        });
    // 底栏导出菜单:CSV / Excel / SQL
    match export {
        Some(0) => actions.push(TabAction::ExportCsv {
            tab_id: tab_id_s.clone(),
        }),
        Some(1) => actions.push(TabAction::ExportXlsx {
            suggest: format!("{}.xlsx", tab.table),
            columns: tab.columns.clone(),
            rows: tab.rows.clone(),
        }),
        Some(2) => actions.push(TabAction::ExportSql {
            tab_id: tab_id_s.clone(),
        }),
        _ => {}
    }
    if clear_filter {
        actions.push(TabAction::ApplyTableFilter {
            tab_id: tab_id_s.clone(),
            filter: None,
        });
    }
    if let Some(size) = page_size_req {
        actions.push(TabAction::SetPageSize {
            tab_id: tab_id_s.clone(),
            size,
        });
    }

    // ---- 筛选栏(字段/自由两种模式)
    if tab.filter_bar_open {
        // 高度必须随内容自适应:固定 96pt 时条件行会溢出面板,在表头上方留下透明/空白带
        egui::TopBottomPanel::top("filter_bar")
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(egui::Margin::symmetric(14, 8)),
            )
            .show(ctx, |ui| {
                theme::hairline_bottom(ui);
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    // 模式分段
                    let mode_w = 150.0;
                    let (mrect, _) =
                        ui.allocate_exact_size(egui::vec2(mode_w, 26.0), Sense::hover());
                    ui.painter()
                        .rect_filled(mrect, egui::CornerRadius::same(7), p.bg);
                    let mode_labels = [
                        ui_kit::t!("Field Mode", "字段模式"),
                        ui_kit::t!("Free WHERE", "自由 WHERE"),
                    ];
                    for (i, label) in mode_labels.iter().enumerate() {
                        let seg = egui::Rect::from_min_size(
                            egui::pos2(mrect.left() + i as f32 * (mode_w / 2.0), mrect.top()),
                            egui::vec2(mode_w / 2.0, 26.0),
                        );
                        let sel = tab.filter_mode as usize == i;
                        if sel {
                            ui.painter().rect_filled(
                                seg.shrink(2.0),
                                egui::CornerRadius::same(5),
                                p.elevated,
                            );
                        }
                        ui.painter().text(
                            seg.center(),
                            egui::Align2::CENTER_CENTER,
                            *label,
                            if sel {
                                theme::bold(11.0)
                            } else {
                                egui::FontId::proportional(theme::fs_px(11.0))
                            },
                            if sel { p.text } else { p.muted },
                        );
                        if ui
                            .interact(seg, egui::Id::new(("filter-mode", i)), Sense::click())
                            .clicked()
                        {
                            tab.filter_mode = i as u8;
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::button(ui, ui_kit::t!("Clear", "清除"), theme::BtnKind::Secondary)
                            .clicked()
                        {
                            actions.push(TabAction::ClearFilterBar {
                                tab_id: tab_id_s.clone(),
                            });
                        }
                        if theme::button(ui, ui_kit::t!("Apply", "应用"), theme::BtnKind::Primary)
                            .clicked()
                        {
                            actions.push(TabAction::ApplyFilterBar {
                                tab_id: tab_id_s.clone(),
                            });
                        }
                        if let Some(err) = &tab.filter_error {
                            ui.label(RichText::new(icons::clip(err, 40)).size(theme::fs_px(11.0)).color(p.red));
                        }
                        if tab.applied_where.is_some() {
                            ui.label(
                                RichText::new(ui_kit::t!("Applied", "已应用"))
                                    .size(theme::fs_px(11.0))
                                    .color(p.green),
                            );
                        }
                    });
                });
                ui.add_space(6.0);
                if tab.filter_mode == 0 {
                    // 字段模式:条件行
                    let conds_h = (tab.conds.len() as f32 * 30.0 + 38.0).clamp(64.0, 150.0);
                    egui::ScrollArea::vertical()
                        .id_salt("filter-conds")
                        .max_height(conds_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let cols = tab.columns.clone();
                            const OPS: &[&str] = &[
                                "=",
                                "!=",
                                ">",
                                "<",
                                ">=",
                                "<=",
                                "LIKE",
                                "IS NULL",
                                "IS NOT NULL",
                            ];
                            let mut remove: Option<usize> = None;
                            for (i, (col, op, val)) in tab.conds.iter_mut().enumerate() {
                                ui.horizontal(|ui| {
                                    if col.is_empty() {
                                        *col = cols.first().cloned().unwrap_or_default();
                                    }
                                    let opts: Vec<(String, String)> =
                                        cols.iter().map(|c| (c.clone(), c.clone())).collect();
                                    if let Some(v) =
                                        theme::select(ui, &format!("fcol-{i}"), col, &opts, 150.0)
                                    {
                                        *col = v;
                                    }
                                    let op_opts: Vec<(String, String)> = OPS
                                        .iter()
                                        .map(|o| (o.to_string(), o.to_string()))
                                        .collect();
                                    if op.is_empty() {
                                        *op = "=".to_string();
                                    }
                                    if let Some(v) =
                                        theme::select(ui, &format!("fop-{i}"), op, &op_opts, 96.0)
                                    {
                                        *op = v;
                                    }
                                    let needs_value = *op != "IS NULL" && *op != "IS NOT NULL";
                                    if needs_value {
                                        theme::field(ui, &format!("fval-{i}"), val, 190.0, false);
                                    }
                                    if theme::mini_text_button(
                                        ui,
                                        ui_kit::t!("Delete", "删除"),
                                        p.red,
                                    )
                                    .0
                                    {
                                        remove = Some(i);
                                    }
                                });
                            }
                            if let Some(i) = remove {
                                tab.conds.remove(i);
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(ui_kit::t!(
                                            "＋ Add Condition",
                                            "＋ 添加条件"
                                        ))
                                        .size(theme::fs_px(11.5))
                                        .color(p.text2),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(egui::Stroke::new(1.0, p.border))
                                    .corner_radius(egui::CornerRadius::same(theme::radius_ctrl() as u8))
                                    .min_size(egui::vec2(96.0, 24.0)),
                                )
                                .clicked()
                            {
                                tab.conds.push((
                                    cols.first().cloned().unwrap_or_default(),
                                    "=".to_string(),
                                    String::new(),
                                ));
                            }
                        });
                    // 回车应用(单元格编辑中不抢 Enter)
                    if tab.editing.is_none()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.command)
                    {
                        actions.push(TabAction::ApplyFilterBar {
                            tab_id: tab_id_s.clone(),
                        });
                    }
                } else {
                    // 自由模式:WHERE 表达式
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("WHERE").size(theme::fs_px(11.5)).color(p.muted));
                        let resp = theme::field(
                            ui,
                            "filter-free",
                            &mut tab.free_where,
                            ui.available_width(),
                            false,
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            actions.push(TabAction::ApplyFilterBar {
                                tab_id: tab_id_s.clone(),
                            });
                        }
                    });
                }
            });
    }

    // ---- 行详情:右侧面板(挤窄表格宽度,不再遮挡最右列)
    if tab.detail {
        let detail_ready = matches!(tab.selected, Some((sr, _)) if sr < tab.rows.len());
        if !detail_ready {
            tab.detail = false;
        } else {
            let (sr, _) = tab.selected.unwrap();
            let row_vals = tab.rows[sr].clone();
            let cols = tab.columns.clone();
            let row_no = sr + 1;
            let mut close_detail = false;
            egui::SidePanel::right("row_detail_panel")
                .resizable(false)
                .show_separator_line(false)
                .exact_width(384.0)
                .frame(
                    egui::Frame::new()
                        .fill(p.panel)
                        .stroke(egui::Stroke::new(1.0, p.border))
                        .inner_margin(egui::Margin::same(12)),
                )
                .show(ctx, |ui| {
                    close_detail = detail_body(ui, &tab_id_s, &cols, &row_vals, row_no);
                });
            // Esc 关闭详情;输入框聚焦时不抢(避免打断编辑中的 Esc 取消)
            let editing_any = matches!(tab.editing, Some(_));
            if !editing_any && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                close_detail = true;
            }
            if close_detail {
                tab.detail = false;
            }
        }
    }

    // ---- 数据网格(内容区无内边距,表头/行背景铺满)
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(p.bg)
                .inner_margin(egui::Margin::ZERO),
        )
        .show(ctx, |ui| {
            if tab.columns.is_empty() {
                centered_state(ui, tab.loading, tab.error.as_deref());
                return;
            }
            if tab.rows.is_empty() {
                let msg = if tab.loading {
                    ui_kit::t!("Loading…", "加载中…")
                } else if tab.active_filter.is_some() {
                    ui_kit::t!("No matching rows", "没有匹配的行")
                } else {
                    ui_kit::t!("No data", "无数据")
                };
                centered_state(ui, tab.loading, Some(msg));
                return;
            }

            let TableTab {
                rows,
                columns,
                editing,
                draft,
                changes,
                pk_cols,
                col_types,
                col_comments,
                conds,
                sort,
                selected,
                multi_sel,
                view_cell,
                detail,
                sel_range,
                drag_sel,
                drag_row,
                ..
            } = tab;

            // 可视列 → 全量列映射:ScrollArea 闭包与外层(commit 映射/⌘C)共用一份。
            // 顺序:col_order(列头拖动重排)优先,仅含现存的列;schema 新增列排尾部;
            // 隐藏列在最后过滤(隐藏/顺序两个正交维度)
            let order_full: Vec<usize> = if tab.col_order.is_empty() {
                (0..columns.len()).collect()
            } else {
                let mut v: Vec<usize> = tab
                    .col_order
                    .iter()
                    .filter_map(|n| columns.iter().position(|c| c == n))
                    .collect();
                for i in 0..columns.len() {
                    if !v.contains(&i) {
                        v.push(i);
                    }
                }
                v
            };
            // 可视列在 order_full 里的槽位(列头拖动重排时隐藏列的槽位不动)
            let vis_slots: Vec<usize> = order_full
                .iter()
                .enumerate()
                .filter(|(_, &i)| !tab.hidden_cols.contains(&columns[i]))
                .map(|(k, _)| k)
                .collect();
            let vis_idx: Vec<usize> = vis_slots.iter().map(|&k| order_full[k]).collect();
            // 列操作:列宽/列头几何按位置算,行号列在时整体后移一位
            let col_first = usize::from(tab.show_rowno);
            // ---- 键盘交互 ----
            // 网格的键盘焦点位:点选单元格后焦点归网格,方向键/Tab/Esc 由网格处理
            let grid_id = egui::Id::new(("grid-focus", tab_id));
            let reveal_id = egui::Id::new(("grid-reveal", tab_id));
            let grid_focused = ui.memory(|m| m.has_focus(grid_id));
            // 编辑提交后的去向 / 是否把焦点还给网格:绘制函数的闭包里写、这里读
            let after_edit = std::cell::Cell::new(None);
            let refocus = std::cell::Cell::new(false);
            // 上一帧键盘移到的格:(行, 可见列, 是否居中滚入)
            let reveal = ui.memory(|m| m.data.get_temp::<(usize, usize, bool)>(reveal_id));
            // 一屏能放下的行数(翻页步长):要在网格占掉空间之前量
            let page_rows = ((ui.available_height() - theme::data_header_h() - 14.0)
                / theme::row_h())
            .max(1.0) as usize;

            // 列缘按压(本帧命中,绘制后转成自适应请求)/ 列头拖拽落位
            let mut edge_hit: Option<usize> = None;
            let mut sort_click: Option<String> = None;
            let mut commit: Option<(usize, usize, String)> = None;
            let mut new_selection: Option<Option<(usize, usize)>> = None;
            let mut copy_text: Option<String> = None;
            let mut set_null: Option<(usize, usize)> = None;
            let mut col_set_sort: Option<(String, bool)> = None;
            let mut col_clear_sort = false;
            let mut col_where_out: Option<(String, String, String)> = None;
            let mut col_stat_col: Option<String> = None;
            let mut menu_action: Option<TabAction> = None;
            // 冻结列:Some(N)=冻结前 N 个可见列,Some(-1)=取消
            let mut frozen_out: Option<i64> = None;
            let mut geom = FrozenGeom::default();
            // 表格实际渲染列宽(body.widths(),含用户拖宽;供覆盖层对齐)
            let actual_widths = std::cell::Cell::new(Vec::<f32>::new());
            {
                let sc = &mut sort_click;
                let cr = &mut commit;
                let pointer = ui.input(|i| i.pointer.latest_pos());
                // 冻结列数按当前可见列收敛(隐藏列后冻结数可能越界)
                let frozen_vis = tab.frozen_vis.min(vis_idx.len());
                // 免投影:初始列宽按可视列数缓存(启发式采样 80 行×全部列每帧重算是浪费;
                // 该值只作 Column::initial 首帧值,行数据变化无需重算;
                // 隐藏/重排改变可视序列,长度不符即失效;重排另有显式清缓存)
                if tab.base_widths.len() != vis_idx.len() {
                    tab.base_widths = theme::suggested_widths_vis(rows, columns, &vis_idx);
                }
                let col_widths = theme::fitted_from_base(tab.base_widths.clone(), ui.available_width());
                // 精确宽度帧:重排后列宽跟着列走(整排)/ 双击列缘的自适应(只这一列,其余列
                // 照旧保留状态里的宽度,手拖过的不会被顺手重置);取用后即清
                let col_autofit_req = tab.col_autofit.take();
                let col_carry = tab.col_carry.take();
                let col_exact: Vec<Option<f32>> = match col_carry {
                    Some(w) if w.len() == vis_idx.len() => w.into_iter().map(Some).collect(),
                    _ => (0..vis_idx.len())
                        .map(|k| {
                            (Some(k) == col_autofit_req)
                                .then(|| fit_width(rows, columns, vis_idx[k]))
                        })
                        .collect(),
                };
                let desired_w =
                    if tab.show_rowno { 48.0 } else { 0.0 } + col_widths.iter().sum::<f32>();

                // 注意:必须在外层 ui 上设置,ScrollArea 自己的滚动条不会读取闭包内 ui 的 spacing。
                // 主题默认是 floating + dormant 全透明,不显式改就会“看不见横向滚动条”。
                ui.spacing_mut().scroll.floating = false;
                // 常驻、足够显眼:用户反馈“表格没有横向滚动条”,不能再用静止透明样式
                ui.spacing_mut().scroll.dormant_handle_opacity = 0.9;
                ui.spacing_mut().scroll.dormant_background_opacity = 0.15;
                ui.spacing_mut().scroll.interact_handle_opacity = 1.0;
                ui.spacing_mut().scroll.active_handle_opacity = 1.0;
                ui.spacing_mut().scroll.bar_width = 12.0;
                ui.spacing_mut().scroll.bar_inner_margin = 2.0;
                // 网格的键盘焦点位:一块只可获焦点的区域(不拦点击)。持焦时把
                // Tab/方向键/Esc 锁给网格,否则 egui 会拿它们在控件间遍历焦点
                let grid_resp = ui.interact(
                    ui.available_rect_before_wrap(),
                    grid_id,
                    Sense::focusable_noninteractive(),
                );
                if grid_resp.has_focus() {
                    ui.memory_mut(|mem| mem.set_focus_lock_filter(grid_id, GRID_FOCUS_KEYS));
                }
                let hout = egui::ScrollArea::horizontal()
                    .id_salt(format!("data-hscroll-{tab_id_s}"))
                    // 内建拖拽平移与矩形拖选冲突:拖动手势让位选区,平移走滚轮/滚动条
                    .drag_to_scroll(false)
                    .auto_shrink([false, false])
                    // 常驻横向滚动条:即便没有溢出也显示,用户能明确知道表格可横向滚动
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width().max(desired_w));
                        // 注:数据网格的“按住拖动平移”手势已移除——按住数据格拖动现在是
                        // 矩形选区(直接操作);平移走滚轮/触控板/常驻滚动条
                        let mut menu_action: Option<TabAction> = None;
                        draw_data_table(
                            ui,
                            pointer,
                            &tab_id_s,
                            rows,
                            columns,
                            col_types,
                            col_comments,
                            conds,
                            &vis_idx,
                            editing,
                            draft,
                            changes,
                            pk_cols,
                            selected,
                            multi_sel,
                            sort,
                            sc,
                            cr,
                            &mut new_selection,
                            &mut copy_text,
                            &mut menu_action,
                            view_cell,
                            &mut set_null,
                            detail,
                            &col_widths,
                            &mut col_set_sort,
                            &mut col_clear_sort,
                            &mut col_where_out,
                            &mut col_stat_col,
                            mysql_quote_flag,
                            tab.show_rowno,
                            frozen_vis,
                            &mut geom,
                            &actual_widths,
                            &mut frozen_out,
                            sel_range,
                            drag_sel,
                            drag_row,
                            reveal,
                            &after_edit,
                            &refocus,
                            &col_exact,
                            &mut edge_hit,
                        );
                        if let Some(a) = menu_action {
                            actions.push(a);
                        }
                    });
                // 冻结列编辑框归属判定用「上一帧」横向偏移(与表格渲染时的判定一致)
                let prev_hscroll = LAST_HSCROLL_X.load(std::sync::atomic::Ordering::Relaxed) as f32;
                let mut hscroll_x = hout.state.offset.x;
                // 键盘移到的列滚入横向视野。表格自己的滚动区会把横向目标一并取走,
                // 外层这层横向滚动区拿不到,只能直接改它的偏移。冻结列始终钉在
                // 可见区,不用管;其余列要避开冻结列盖住的那一段
                if let Some((_, c, center)) = reveal {
                    if c >= frozen_vis {
                        let ws = actual_widths.take();
                        let first = usize::from(tab.show_rowno);
                        let pinned: f32 = ws.iter().take(first + frozen_vis).sum();
                        let left: f32 = ws.iter().take(first + c).sum();
                        if let Some(&w) = ws.get(first + c) {
                            let (right, view_w) = (left + w, hout.inner_rect.width());
                            hscroll_x = if center {
                                (left + right) / 2.0 - view_w / 2.0
                            } else if left < hscroll_x + pinned {
                                (left - pinned).max(0.0)
                            } else if right > hscroll_x + view_w - 14.0 {
                                right - view_w + 14.0
                            } else {
                                hscroll_x
                            }
                            .max(0.0);
                        }
                        // 冻结覆盖层接着要用这份列宽对齐
                        actual_widths.set(ws);
                    }
                    ui.memory_mut(|m| m.data.remove::<(usize, usize, bool)>(reveal_id));
                    if hscroll_x != hout.state.offset.x {
                        let mut st = hout.state;
                        st.offset.x = hscroll_x;
                        st.store(ui.ctx(), hout.id);
                    }
                }
                LAST_HSCROLL_X.store(
                    hscroll_x as i32,
                    std::sync::atomic::Ordering::Relaxed,
                );
                // 冻结列覆盖层:横向滚动时把行号+前 N 列钉在视口左侧重绘
                draw_frozen_overlay(
                    ui,
                    &tab_id_s,
                    rows,
                    columns,
                    col_types,
                    col_comments,
                    &vis_idx,
                    frozen_vis,
                    hout.state.offset.x,
                    prev_hscroll,
                    &actual_widths,
                    tab.show_rowno,
                    &geom,
                    editing,
                    draft,
                    changes,
                    pk_cols,
                    selected,
                    multi_sel,
                    sort,
                    &mut sort_click,
                    &mut commit,
                    &mut new_selection,
                    &mut copy_text,
                    &mut menu_action,
                    view_cell,
                    &mut set_null,
                    detail,
                    &mut col_set_sort,
                    &mut col_clear_sort,
                    &mut col_where_out,
                    &mut col_stat_col,
                    mysql_quote_flag,
                    &mut frozen_out,
                    sel_range,
                    &after_edit,
                    &refocus,
                );
                if let Some(a) = menu_action {
                    actions.push(a);
                }
                if let Some(v) = frozen_out {
                    tab.frozen_vis = if v < 0 {
                        0
                    } else {
                        (v as usize).min(vis_idx.len())
                    };
                }

                // ---- 列头拖动重排 / 列缘双击自适应(几何命中,绘制后统一处理)。
                // 边界屏幕 x = 内容左缘(含横向偏移)+ 行号列 + 前序列宽;边界 b 左侧是可视列 b
                {
                    let ws_now = actual_widths.take();
                    actual_widths.set(ws_now.clone());
                    let rowno_w = if tab.show_rowno {
                        ws_now.first().copied().unwrap_or(48.0)
                    } else {
                        0.0
                    };
                    let content_left = hout.inner_rect.left() - hscroll_x;
                    let header_top = geom.header_top.unwrap_or(hout.inner_rect.top());
                    let bottom = hout.inner_rect.bottom() - 16.0; // 避开横向滚动条
                    let mut xs = Vec::with_capacity(vis_idx.len() + 1);
                    let mut x = content_left + rowno_w;
                    for k in 0..=vis_idx.len() {
                        xs.push(x);
                        x += ws_now.get(col_first + k).copied().unwrap_or(0.0);
                    }
                    let on_layer = pointer
                        .is_some_and(|pt| ui.memory(|m| m.layer_id_at(pt) == Some(ui.layer_id())));
                    let y_band = |pt: egui::Pos2| pt.y >= header_top && pt.y <= bottom;
                    let nearest_boundary = |pt: egui::Pos2| -> Option<usize> {
                        if !y_band(pt) || vis_idx.is_empty() {
                            return None;
                        }
                        let mut best = 0usize;
                        let mut bd = f32::INFINITY;
                        for (b, &bx) in xs.iter().enumerate() {
                            let d = (pt.x - bx).abs();
                            if d < bd {
                                bd = d;
                                best = b;
                            }
                        }
                        Some(best)
                    };
                    let (p_pressed, p_down) =
                        ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down()));

                    // 列缘按下的这一帧:双击判定(同缘 0.3s 内、位置 6px 内)
                    if let Some(b) = edge_hit.take() {
                        if p_pressed {
                            let now = ui.input(|i| i.time);
                            let px = pointer.unwrap_or_default().x;
                            let dbl = tab
                                .edge_click
                                .take()
                                .is_some_and(|(b2, t2, x2)| {
                                    b2 == b && now - t2 < 0.3 && (px - x2).abs() < 6.0
                                });
                            if dbl {
                                tab.col_autofit = Some(b - 1);
                            } else {
                                tab.edge_click = Some((b, now, px));
                            }
                        }
                    } else if p_pressed && on_layer {
                        // 列头带按压 → 开始拖拽(记录源列与抓取偏移;松开无位移 = 原地,
                        // 排序点击仍由表头自己的 click 响应处理)
                        if let Some(pt) = pointer {
                            if pt.y >= header_top && pt.y < header_top + theme::data_header_h() {
                                if let Some(src) =
                                    (0..vis_idx.len()).find(|&k| pt.x >= xs[k] && pt.x < xs[k + 1])
                                {
                                    tab.col_drag = Some((src, pt.x - xs[src]));
                                }
                            }
                        }
                    }

                    // 拖拽指示线
                    if let Some((src, _)) = tab.col_drag {
                        if p_down && on_layer {
                            if let Some(pt) = pointer {
                                if let Some(t) = nearest_boundary(pt) {
                                    let lx = xs[t.min(xs.len().saturating_sub(1))];
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(lx, header_top),
                                            egui::pos2(lx, bottom),
                                        ],
                                        egui::Stroke::new(2.0, theme::c().accent),
                                    );
                                }
                            } else {
                                tab.col_drag = None;
                            }
                    } else if !p_down {
                        // 松开落位
                        tab.col_drag = None;
                        if let Some(pt) = pointer {
                            if let Some(t) = nearest_boundary(pt) {
                                if let Some(new_vis) = crate::grid::reorder_vis(&vis_idx, src, t) {
                                    // 可视列在各自槽位间移动,隐藏列的槽位不动
                                    let mut new_full = order_full.clone();
                                    for (slot, &i) in vis_slots.iter().zip(&new_vis) {
                                        new_full[*slot] = i;
                                    }
                                    tab.col_order =
                                        new_full.iter().map(|&i| columns[i].clone()).collect();
                                    // 宽度按位置存,不跟列走:下一帧把各列原宽度搬到新位置;
                                    // 初始宽度缓存同序搬运
                                    tab.col_carry = crate::grid::carry_by_vis(
                                        ws_now.get(col_first..).unwrap_or(&[]),
                                        &vis_idx,
                                        &new_vis,
                                    );
                                    if tab.base_widths.len() == vis_idx.len() {
                                        tab.base_widths = crate::grid::carry_by_vis(
                                            &tab.base_widths,
                                            &vis_idx,
                                            &new_vis,
                                        )
                                        .unwrap_or_default();
                                    }
                                    // 可视坐标全部失效:清选区/编辑(行多选按行,保留)
                                    *selected = None;
                                    *sel_range = None;
                                    *drag_sel = None;
                                    *editing = None;
                                }
                            }
                        }
                    }
                    }
                }
            }
            // 列头右键动作落地
            if let Some((c2, asc)) = col_set_sort {
                actions.push(TabAction::SetSort {
                    tab_id: tab_id_s.clone(),
                    sort: Some((c2, asc)),
                });
            }
            if col_clear_sort {
                actions.push(TabAction::SetSort {
                    tab_id: tab_id_s.clone(),
                    sort: None,
                });
            }
            if let Some((fc, fop, fval)) = col_where_out {
                // 进字段条件列表:筛选栏可见可改(回显)。应用经 ApplyConds 动作落地
                let mut conds = tab.conds.clone();
                conds.push((fc, fop, fval));
                tab.filter_bar_open = true;
                tab.filter_mode = 0;
                actions.push(TabAction::ApplyConds {
                    tab_id: tab_id_s.clone(),
                    conds,
                    free_where: tab.free_where.clone(),
                });
            }
            if let Some(col) = col_stat_col {
                tab.col_stats = Some(crate::app::compute_col_stats(&col, rows, columns));
            }

            if let Some(sel) = new_selection {
                *selected = sel;
                // 点选了单元格:键盘焦点归网格
                if sel.is_some() {
                    ui.memory_mut(|mem| mem.request_focus(grid_id));
                }
            }
            // 编辑提交后的去向(回车向下 / Tab 向右):落到新格并滚入视野
            if let Some(motion) = after_edit.take() {
                if let Some(cur) = *selected {
                    let next = move_cell(cur, motion, (rows.len(), vis_idx.len()), page_rows);
                    *selected = Some(next);
                    *sel_range = None;
                    ui.memory_mut(|m| {
                        m.data.insert_temp(reveal_id, (next.0, next.1, motion.is_jump()))
                    });
                }
            }
            // 编辑框让出焦点后把键盘焦点还给网格。此时输入事件里还留着刚按的
            // 回车/Tab/Esc,本帧不能再当导航键处理(否则 Tab 走两格、回车紧接着
            // 又进入下一格的编辑)
            let edit_ended = refocus.get();
            if edit_ended {
                ui.memory_mut(|mem| mem.request_focus(grid_id));
            }
            // 矩形选区(直接操作):无焦点输入时直接打字 = 从锚点格编辑,回车提交到整个选区;
            // Delete/Backspace = 选区置 NULL(暂存,保存前可丢弃)
            let sel_spanning = sel_range
                .map(|r| {
                    let ((r1, c1), (r2, c2)) = norm_range(r);
                    r2 > r1 || c2 > c1
                })
                .unwrap_or(false);
            // 有输入框持焦时让给它;网格自己的焦点位不算(否则网格持焦时打字/⌘C 全失效)
            let field_focused = ui.ctx().memory(|m| m.focused().is_some_and(|id| id != grid_id));
            // ⌘A:全选本页单元格(可视列 × 本页行);输入框持焦时让给编辑器的全选
            let cmd_a = ui.input(|i| {
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Key {
                            key: egui::Key::A,
                            pressed: true,
                            modifiers: m,
                            ..
                        } if m.command
                    )
                })
            });
            if cmd_a
                && !field_focused
                && editing.is_none()
                && !rows.is_empty()
                && !vis_idx.is_empty()
            {
                *sel_range = Some(((0, 0), (rows.len() - 1, vis_idx.len() - 1)));
                multi_sel.clear();
            }
            if !field_focused && editing.is_none() {
                let typed = ui.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        egui::Event::Text(t)
                            if !t.is_empty()
                                && t.chars().next().is_some_and(|c| !c.is_control()) =>
                        {
                            t.chars().next().map(|c| c.to_string())
                        }
                        _ => None,
                    })
                });
                if let Some(ch) = typed {
                    let target = sel_range.map(|r| r.0).or(*selected);
                    if let Some((tr, tc)) = target {
                        if tr < rows.len() && tc < vis_idx.len() && !pk_cols.is_empty() {
                            *editing = Some((tr, tc));
                            *draft = ch;
                        }
                    }
                } else if sel_spanning
                    && !pk_cols.is_empty()
                    && ui.input(|i| {
                        i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace)
                    })
                {
                    if let Some(r) = *sel_range {
                        let (tl, _) = r;
                        commit = Some((tl.0, tl.1, String::new()));
                    }
                }
            }
            // ---- 键盘导航(输入框没持焦、没在编辑时):方向键/Tab/Home/End/翻页/⌘+方向
            // 移动选中格,按着 Shift 则以原锚点扩展矩形选区;回车/F2 进入编辑;
            // Delete/Backspace 单格置 NULL;⌘V 粘贴;Esc 放开网格焦点
            let mut edit_start: Option<(usize, usize)> = None;
            let mut null_cell: Option<(usize, usize)> = None;
            let mut paste: Option<String> = None;
            let mut moved: Option<(usize, usize, bool)> = None;
            let mut release_focus = false;
            if !edit_ended
                && !field_focused
                && editing.is_none()
                && !rows.is_empty()
                && !vis_idx.is_empty()
            {
                let bounds = (rows.len(), vis_idx.len());
                ui.input(|i| {
                    for e in i.events.iter() {
                        let egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } = e
                        else {
                            if let egui::Event::Paste(t) = e {
                                paste = Some(t.clone());
                            }
                            continue;
                        };
                        let plain = !modifiers.command
                            && !modifiers.shift
                            && !modifiers.alt
                            && !modifiers.ctrl;
                        if let Some((motion, extend)) = key_motion(*key, *modifiers) {
                            // 还没有选中格时第一次按导航键:落到左上角
                            let cur = selected.unwrap_or((0, 0));
                            let next = if selected.is_some() {
                                move_cell(cur, motion, bounds, page_rows)
                            } else {
                                cur
                            };
                            if extend {
                                let anchor = sel_range.map(|r| r.0).unwrap_or(cur);
                                *sel_range = Some((anchor, next));
                            } else {
                                *sel_range = None;
                            }
                            *selected = Some(next);
                            moved = Some((next.0, next.1, motion.is_jump()));
                        } else if plain && (*key == egui::Key::Enter || *key == egui::Key::F2) {
                            edit_start = *selected;
                        } else if plain
                            && (*key == egui::Key::Delete || *key == egui::Key::Backspace)
                            // 多格选区的 Delete 走上面的批量置 NULL,这里只管单格
                            && !sel_spanning
                        {
                            null_cell = *selected;
                        } else if plain && *key == egui::Key::Escape && grid_focused {
                            release_focus = true;
                        }
                    }
                });
            }
            if let Some((r, c)) = edit_start {
                if !pk_cols.is_empty() {
                    if let Some(&full) = vis_idx.get(c) {
                        *draft = rows
                            .get(r)
                            .and_then(|row| row.get(full))
                            .cloned()
                            .flatten()
                            .unwrap_or_default();
                        *editing = Some((r, c));
                    }
                }
            }
            if !pk_cols.is_empty() {
                if let Some((r, c)) = null_cell {
                    // 主键列不许一键置 NULL(与右键菜单"设为 NULL"同一条规则)
                    let on_pk = vis_idx.get(c).is_some_and(|f| pk_cols.contains(&columns[*f]));
                    if let (Some(&full), false) = (vis_idx.get(c), on_pk) {
                        stage_cell(
                            rows,
                            columns,
                            pk_cols,
                            &mut tab.orig_pks,
                            changes,
                            r,
                            full,
                            String::new(),
                        );
                    }
                }
                if let Some(text) = paste {
                    let block = parse_clipboard(&text);
                    // 锚点:选区左上角,没有选区就是当前格
                    let anchor = sel_range.map(|r| norm_range(r).0).or(*selected);
                    let single = block.len() == 1 && block[0].len() == 1;
                    if let (Some((r0, c0)), true) = (anchor, !block.is_empty()) {
                        if single && sel_spanning {
                            // 单值贴进多格选区 = 填充整个选区(走和"打字后回车"同一条路)
                            commit = Some((r0, c0, block[0][0].clone()));
                        } else if let Some(last) = paste_block(
                            rows,
                            columns,
                            pk_cols,
                            &mut tab.orig_pks,
                            changes,
                            &vis_idx,
                            (r0, c0),
                            &block,
                        ) {
                            *selected = Some((r0, c0));
                            *sel_range = Some(((r0, c0), last));
                        }
                    }
                }
            }
            if let Some(req) = moved {
                ui.memory_mut(|m| m.data.insert_temp(reveal_id, req));
            }
            if release_focus {
                ui.memory_mut(|mem| mem.surrender_focus(grid_id));
            }
            if copy_text.is_none() && editing.is_none() && !field_focused {
                if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::C)) && sel_spanning
                {
                    // 矩形选区:复制 行×可见列 TSV
                    if let Some(r) = *sel_range {
                        let ((r1, c1), (r2, c2)) = norm_range(r);
                        let mut lines = Vec::new();
                        for ri in r1..=r2.min(rows.len().saturating_sub(1)) {
                            if let Some(row) = rows.get(ri) {
                                let cells: Vec<String> = (c1..=c2)
                                    .filter_map(|ci| vis_idx.get(ci))
                                    .filter_map(|&vi| row.get(vi))
                                    .map(|v| {
                                        v.as_deref()
                                            .unwrap_or("NULL")
                                            .replace('\t', " ")
                                            .replace('\n', " ")
                                    })
                                    .collect();
                                lines.push(cells.join("\t"));
                            }
                        }
                        copy_text = Some(lines.join("\n"));
                    }
                } else if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::C))
                    && multi_sel.len() > 1
                {
                    // 多选:复制整行 TSV(可见列)
                    let lines: Vec<String> = multi_sel
                        .iter()
                        .filter_map(|&ri| rows.get(ri))
                        .map(|r| {
                            vis_idx
                                .iter()
                                .filter_map(|&vi| r.get(vi))
                                .map(|v| {
                                    v.as_deref()
                                        .unwrap_or("NULL")
                                        .replace('\t', " ")
                                        .replace('\n', " ")
                                })
                                .collect::<Vec<_>>()
                                .join("\t")
                        })
                        .collect();
                    copy_text = Some(lines.join("\n"));
                } else if let Some((sr, sc)) = *selected {
                    if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::C)) {
                        // selected 存的是可视列下标,须映射回全量列(隐藏列存在时两者不同)
                        let full_sc = vis_idx.get(sc).copied().unwrap_or(sc);
                        if let Some(r) = rows.get(sr) {
                            if let Some(v) = r.get(full_sc) {
                                // NULL 单元格复制为 "NULL" 文本(此前静默不复制)
                                copy_text = Some(v.clone().unwrap_or_else(|| "NULL".into()));
                            }
                        }
                    }
                }
            }
            if let Some(t) = copy_text {
                ui.ctx().copy_text(t);
            }

            if let Some(c) = sort_click {
                let next = match &*sort {
                    Some((sc, true)) if sc == &c => Some((c.clone(), false)),
                    Some((sc, false)) if sc == &c => None,
                    _ => Some((c, true)),
                };
                actions.push(TabAction::SetSort {
                    tab_id: tab_id_s.clone(),
                    sort: next,
                });
            }
            // 网格内 ci 是可视列下标:映射回全量列,否则隐藏列存在时写错列(数据损坏级)
            if let Some((ri, ci, val)) = commit {
                let in_range = sel_range
                    .map(|r| {
                        let ((r1, c1), (r2, c2)) = norm_range(r);
                        ri >= r1 && ri <= r2 && ci >= c1 && ci <= c2
                    })
                    .unwrap_or(false);
                if sel_spanning && in_range && !pk_cols.is_empty() {
                    // 批量填充:同一值落到整个选区(主键列跳过防键冲突;空值=置 NULL)
                    let Some(((r1, c1), (r2, c2))) = sel_range.map(norm_range) else {
                        unreachable!()
                    };
                    let new_val = (!val.is_empty()).then_some(val);
                    for r in r1..=r2.min(rows.len().saturating_sub(1)) {
                        for c in c1..=c2 {
                            let Some(&full_c) = vis_idx.get(c) else {
                                continue;
                            };
                            if pk_cols.contains(&columns[full_c]) {
                                continue;
                            }
                            let cname = columns[full_c].clone();
                            rows[r][full_c] = new_val.clone();
                            changes.retain(|(rr, cn, _)| !(*rr == r && cn == &cname));
                            changes.push((r, cname, new_val.clone()));
                        }
                    }
                } else {
                    let full_ci = vis_idx.get(ci).copied().unwrap_or(ci);
                    stage_cell(
                        rows,
                        columns,
                        pk_cols,
                        &mut tab.orig_pks,
                        changes,
                        ri,
                        full_ci,
                        val,
                    );
                }
            }
            if let Some((ri, ci)) = set_null {
                let full_ci = vis_idx.get(ci).copied().unwrap_or(ci);
                let col_name = columns[full_ci].clone();
                rows[ri][full_ci] = None;
                changes.retain(|(r, cn, _)| !(*r == ri && cn == &col_name));
                changes.push((ri, col_name, None));
            }
        });

    // ---- 查看完整内容弹窗
    if let Some((col, text)) = tab.view_cell.clone() {
        let mut close = false;
        let mut copy_it = false;
        let modal = egui::Modal::new(egui::Id::new("view-cell-modal"))
            .frame(theme::modal_frame())
            .backdrop_color(p.overlay)
            .show(ctx, |ui| {
                ui.set_width(540.0);
                theme::modal_title(
                    ui,
                    &ui_kit::tf!("{col} · Full Content", "{col} · 完整内容"),
                );
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&text)
                                    .font(theme::mono(12.0))
                                    .color(p.cell_text),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    });
                theme::modal_footer(ui, |ui| {
                    if theme::button(ui, ui_kit::t!("Copy", "复制"), theme::BtnKind::Primary)
                        .clicked()
                    {
                        copy_it = true;
                    }
                    ui.add_space(6.0);
                    if theme::button(ui, ui_kit::t!("Close", "关闭"), theme::BtnKind::Secondary)
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
        if copy_it {
            ctx.copy_text(text);
        }
        if close || modal.should_close() {
            tab.view_cell = None;
        }
    }

    // ---- 新增行表单
    if tab.insert_form.is_some() {
        let mut close = false;
        let mut submit = false;
        let modal = egui::Modal::new(egui::Id::new("insert-row-modal"))
            .frame(theme::modal_frame())
            .backdrop_color(p.overlay)
            .show(ctx, |ui| {
                ui.set_width(520.0);
                theme::modal_title(
                    ui,
                    &ui_kit::tf!("{} · Add Row", "{} · 新增行", tab.table),
                );
                ui.label(
                    RichText::new(ui_kit::t!(
                        "Empty fields use the database default / NULL",
                        "留空的字段取数据库默认值 / NULL"
                    ))
                    .size(theme::fs_aux())
                    .color(p.muted),
                );
                ui.add_space(12.0);
                egui::ScrollArea::vertical()
                    .id_salt("insert-row-scroll")
                    .max_height(360.0)
                    // 纵向随内容收缩:字段少时不在底栏上方留一大块空白(列多时到 360 封顶滚动)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 12.0;
                        if let Some(form) = tab.insert_form.as_mut() {
                            for (i, (c, v)) in form.iter_mut().enumerate() {
                                // 占位提示写列类型(主键列再标"主键"):新增时不必切到结构页查类型
                                let ty = tab.col_types.get(c).map(String::as_str).unwrap_or("");
                                let pk = tab.pk_cols.iter().any(|k| k == c);
                                let pk_label = ui_kit::t!("PK", "主键");
                                let hint = match (ty.is_empty(), pk) {
                                    (false, true) => format!("{ty} · {pk_label}"),
                                    (false, false) => ty.to_string(),
                                    (true, true) => pk_label.to_string(),
                                    (true, false) => String::new(),
                                };
                                let id = format!("ins-{i}");
                                theme::form_row(ui, c, |ui| {
                                    theme::field_hint(
                                        ui,
                                        &id,
                                        v,
                                        ui.available_width(),
                                        false,
                                        &hint,
                                    )
                                });
                            }
                        }
                    });
                theme::modal_footer(ui, |ui| {
                    if theme::button(ui, ui_kit::t!("Insert", "插入"), theme::BtnKind::Primary)
                        .clicked()
                    {
                        submit = true;
                    }
                    ui.add_space(6.0);
                    if theme::button(ui, ui_kit::t!("Cancel", "取消"), theme::BtnKind::Secondary)
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
        if submit {
            let values: Vec<(String, String)> = tab
                .insert_form
                .take()
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, v)| !v.trim().is_empty())
                .map(|(c, v)| (c, v.trim().to_string()))
                .collect();
            actions.push(TabAction::InsertRow {
                tab_id: tab_id_s.clone(),
                values,
            });
        } else if close || modal.should_close() {
            tab.insert_form = None;
        }
    }

    actions
}

/// 状态栏竖直分隔符

fn centered_state(ui: &mut egui::Ui, loading: bool, msg: Option<&str>) {
    let p = theme::c();
    ui.centered_and_justified(|ui| {
        ui.vertical_centered(|ui| {
            if loading {
                ui.add(egui::Spinner::new().size(theme::fs_px(18.0)).color(p.muted));
                ui.add_space(10.0);
                ui.label(
                    RichText::new(ui_kit::t!("Loading…", "加载中…"))
                        .size(theme::fs_px(12.0))
                        .color(p.muted),
                );
            } else {
                let text = msg.unwrap_or(ui_kit::t!("No data", "无数据"));
                ui.label(RichText::new(text).size(theme::fs_px(12.0)).color(p.muted));
            }
        });
    });
}

// ---------------------------------------------------------------- 数据表

/// 启发式列宽:表头与数据采样(前 80 行最长值);ASCII 6.8pt / CJK 13pt
/// (13px 比例字体的实测均值)。查询结果网格的单行列头用:名称 + 26 内边距

/// 免投影版本:直接在全量行上按可见列下标采样(避免每帧深拷贝整页数据)。
/// 表数据页的两行列头右侧要让出排序箭头 + 漏斗(36pt),名称另加 20pt 余量


/// 已有基础列宽 → 按可用宽度摊开(多余空间按比例分给各列,单列封顶 720)


/// 诊断:数据页上一帧的 (列宽, 内容左缘, 表头顶 y)。kittest 按真实布局算点击坐标
#[cfg(test)]
pub(crate) fn debug_data_geom(
    ctx: &egui::Context,
    tab_id: &str,
) -> Option<(Vec<f32>, f32, Option<f32>)> {
    ctx.data(|d| d.get_temp(egui::Id::new(("data-geom", tab_id))))
}

/// 列的适配宽:数据采样(80 行)与表头标题取大者,夹在最小可读宽与 720 之间。
/// 双击列缘 / 重排 refit 用
pub(crate) fn fit_width(rows: &[Vec<Option<String>>], columns: &[String], vi: usize) -> f32 {
    let sample = theme::suggested_widths_vis(rows, columns, std::slice::from_ref(&vi))[0];
    let header = theme::text_width(&columns[vi]) + theme::HEAD_PAD_X * 2.0 + 20.0;
    sample.max(header).clamp(56.0, 720.0)
}

/// 数据表(TableBuilder):表头粘顶 + 行发丝线,由水平 ScrollArea 包裹
#[allow(clippy::too_many_arguments)]
/// 把一个格子记为改动(空串 = 置 NULL)。与原值相同不记改动;写主键列前先快照
/// 整行原始主键(保存时的 WHERE 用)。`col` 是全量列下标
pub(crate) fn stage_cell(
    rows: &mut [Vec<Option<String>>],
    columns: &[String],
    pk_cols: &[String],
    orig_pks: &mut std::collections::HashMap<usize, Vec<(String, String)>>,
    changes: &mut Vec<(usize, String, Option<String>)>,
    r: usize,
    col: usize,
    val: String,
) {
    let Some((col_name, cur)) = columns.get(col).zip(rows.get(r).and_then(|row| row.get(col))) else {
        return;
    };
    // 与原值相同不记改动(此前双击后原样回车也会产生假"未保存 1 处")
    if cur.as_deref() == Some(val.as_str()) || (cur.is_none() && val.is_empty()) {
        changes.retain(|(rr, cn, _)| !(*rr == r && cn == col_name));
        return;
    }
    if pk_cols.contains(col_name) && !orig_pks.contains_key(&r) {
        orig_pks.insert(
            r,
            pk_cols
                .iter()
                .map(|pc| {
                    (
                        pc.clone(),
                        columns
                            .iter()
                            .position(|c| c == pc)
                            .and_then(|pi| rows[r].get(pi).cloned().flatten())
                            .unwrap_or_default(),
                    )
                })
                .collect(),
        );
    }
    let new_val = (!val.is_empty()).then_some(val);
    rows[r][col] = new_val.clone();
    changes.retain(|(rr, cn, _)| !(*rr == r && cn == col_name));
    changes.push((r, col_name.clone(), new_val));
}

/// 把剪贴板的矩形块贴到以 (r0, c0) 为左上角的位置(c 是可见列下标)。行/列越界的
/// 部分丢弃,主键列跳过(防键冲突),空单元格 = 置 NULL。返回实际贴到的右下角
pub(crate) fn paste_block(
    rows: &mut [Vec<Option<String>>],
    columns: &[String],
    pk_cols: &[String],
    orig_pks: &mut std::collections::HashMap<usize, Vec<(String, String)>>,
    changes: &mut Vec<(usize, String, Option<String>)>,
    vis_idx: &[usize],
    (r0, c0): (usize, usize),
    block: &[Vec<String>],
) -> Option<(usize, usize)> {
    let mut last = None;
    for (dr, line) in block.iter().enumerate() {
        let rr = r0 + dr;
        if rr >= rows.len() {
            break;
        }
        for (dc, val) in line.iter().enumerate() {
            let cc = c0 + dc;
            let Some(&full) = vis_idx.get(cc) else {
                break;
            };
            if pk_cols.contains(&columns[full]) {
                continue;
            }
            stage_cell(rows, columns, pk_cols, orig_pks, changes, rr, full, val.clone());
            last = Some((rr, cc));
        }
    }
    last
}

/// 冻结列覆盖层需要的渲染几何(每帧由 draw_data_table 填充)
#[derive(Default)]
pub(crate) struct FrozenGeom {
    /// 表头带顶部 y(屏幕坐标)
    pub header_top: Option<f32>,
    /// 本帧实际渲染的 (行号, 行带顶部真实屏幕 y)。
    /// 行虚拟化首行可能带裁剪(滚动偏移非行高整数倍),y 必须逐行记录不可推算
    pub vis_rows: Vec<(usize, f32)>,
}

#[allow(clippy::too_many_arguments)]
fn draw_data_table(
    ui: &mut egui::Ui,
    pointer: Option<egui::Pos2>,
    tab_id: &str,
    rows: &[Vec<Option<String>>],
    columns: &[String],
    col_types: &std::collections::HashMap<String, String>,
    col_comments: &std::collections::HashMap<String, String>,
    conds: &[(String, String, String)],
    vis_idx: &[usize],
    editing: &mut Option<(usize, usize)>,
    draft: &mut String,
    changes: &mut Vec<(usize, String, Option<String>)>,
    pk_cols: &[String],
    selected: &mut Option<(usize, usize)>,
    multi_sel: &mut Vec<usize>,
    sort: &mut Option<(String, bool)>,
    sc: &mut Option<String>,
    cr: &mut Option<(usize, usize, String)>,
    new_selection: &mut Option<Option<(usize, usize)>>,
    copy_text: &mut Option<String>,
    menu_action: &mut Option<TabAction>,
    view_cell: &mut Option<(String, String)>,
    set_null: &mut Option<(usize, usize)>,
    detail: &mut bool,
    col_widths: &[f32],
    set_sort: &mut Option<(String, bool)>,
    clear_sort: &mut bool,
    col_where_out: &mut Option<(String, String, String)>,
    col_stat_col: &mut Option<String>,
    mysql_q: bool,
    show_rowno: bool,
    frozen_vis: usize,
    geom: &mut FrozenGeom,
    actual_widths: &std::cell::Cell<Vec<f32>>,
    frozen_out: &mut Option<i64>,
    sel_range: &mut Option<((usize, usize), (usize, usize))>,
    drag_sel: &mut Option<(usize, usize)>,
    drag_row: &mut Option<usize>,
    // 键盘交互:要滚入视野的行 / 编辑提交后的去向 / 是否把焦点还给网格
    reveal: Option<(usize, usize, bool)>,
    after_edit: &std::cell::Cell<Option<GridMotion>>,
    refocus: &std::cell::Cell<bool>,
    // 列操作:Some 给出本帧该列的精确宽度(双击列缘自适应/拖动重排后列宽搬运),
    // None 照旧取状态里的宽度;列缘按压制松误选,由外层转成自适应请求
    col_exact: &[Option<f32>],
    edge_hit: &mut Option<usize>,
) {
    *geom = FrozenGeom::default();
    let p = theme::c();
    // 改动索引:批量粘贴/填充会一次记下成百上千处改动,逐格线性扫
    // changes 是万格×千改动的每帧开销,按行分桶后每格一次哈希查找
    let changed_ix: std::collections::HashMap<usize, std::collections::HashSet<&str>> = changes
        .iter()
        .fold(Default::default(), |mut m, (r, c, _)| {
            m.entry(*r).or_default().insert(c.as_str());
            m
        });
    // 指针状态在 TableBuilder 借用 ui 之前采样(body 闭包内拿不到外层 ui)
    let (p_down, p_pressed, p_released) = ui.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.primary_pressed(),
            i.pointer.primary_released(),
        )
    });
    let pointer_pos_dv = ui.input(|i| i.pointer.latest_pos());
    let (pointer_cmd_dv, pointer_shift_dv) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
    // body 闭包里外层 ui 被 builder 借用,context 先取出来
    let pointer_ctx = ui.ctx().clone();
    // 按压点必须在本网格层(模态/菜单在其上层,几何命中需手动避让)
    let pointer_on_grid_layer = pointer_pos_dv
        .map(|pt| {
            ui.ctx()
                .memory(|m| m.layer_id_at(pt) == Some(ui.layer_id()))
        })
        .unwrap_or(false);
    // TableBuilder 的行/列间距取自 item_spacing:清零才能得到原型的连续表头与 32pt 行高
    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
    let srt = &*sort;
    let table_left = ui.max_rect().left();
    let table_right = ui.max_rect().right();
    // body 闭包内外层 ui 被 builder 借用,先 clone painter/ctx 供空行延伸与测试诊断
    let body_painter = ui.painter().clone();
    let body_ctx = ui.ctx().clone();
    let builder = egui_extras::TableBuilder::new(ui)
        .id_salt(format!("data-table-{tab_id}"))
        .striped(false)
        .sense(Sense::hover())
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .vscroll(true)
        .drag_to_scroll(false)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
    // 行是虚拟化的(滚出视口的不渲染),键盘移到的行靠表格自己的"滚到第 N 行"进视野:
    // 逐格移动刚好露出即可,翻页/首尾跳转居中
    let builder = match reveal {
        Some((row, _, center)) => builder.scroll_to_row(row, center.then_some(egui::Align::Center)),
        None => builder,
    };
    // 编辑行是否本帧被渲染(行虚拟化:滚出视口的行不渲染,
    // editing 悬死会让 Enter 失效、拖拽平移被永久禁用)
    // 编辑态是否在进入本帧前就已存在:双击/右键菜单会在行循环中途才置 editing,
    // 此时"行未渲染"的帧末取消检查必须跳过,否则同帧就把新编辑杀掉(双击编辑失效)
    let editing_at_frame_start = editing.is_some();
    let editing_row_rendered = std::cell::Cell::new(false);
    let mut tb = if show_rowno {
        builder.column(Column::exact(48.0))
    } else {
        builder
    };
    // 所有真实列都按内容宽度布局,末尾再补一个 remainder 占位列:
    // 内容窄时占位列把右侧铺满;内容宽时占位列收缩为 0,表格整体溢出并出现横向滚动条。
    for (vw, &vi) in vis_idx.iter().enumerate() {
        // initial(而非 exact):exact 把 width_range 钉死在 w..=w,拖拽调宽被钳到 0。
        // 首帧用启发式宽度建状态,之后由 TableState 保持(可拖宽)。
        // 最小宽度按列名算:宽表被压到最窄时,标题 + 一个漏斗仍放得下
        // (一律压到 40 时 id 列的类型注记只剩一个省略号,长列名只剩两个字母)
        let min_w =
            (theme::text_width(&columns[vi]) + theme::HEAD_PAD_X * 2.0 + 20.0).clamp(56.0, 120.0);
        // 精确宽度帧(自适应/重排后列宽搬运):Column::exact 会把宽度写进 egui_extras 的
        // 状态持久化,下一帧起恢复 initial+可拖
        tb = tb.column(if let Some(w) = col_exact.get(vw).copied().flatten() {
            Column::exact(w)
        } else {
            Column::initial(col_widths[vw])
                .resizable(true)
                .clip(true)
                .at_least(min_w)
        });
    }
    tb = tb.column(Column::remainder().at_least(0.0));
    // 数字列右对齐:按列类型类别预判(整数/小数),免得逐格重复分类
    let num_flags: Vec<bool> = vis_idx
        .iter()
        .map(|&vi| {
            columns
                .get(vi)
                .and_then(|c| col_types.get(c))
                .map(|t| {
                    matches!(
                        theme::classify_type(t),
                        theme::TypeKind::Integer | theme::TypeKind::Numeric
                    )
                })
                .unwrap_or(false)
        })
        .collect();
    tb.header(theme::data_header_h(), |mut header| {
        if show_rowno {
            header.col(|ui| {
                let rect = ui.max_rect();
                theme::paint_rowno_head(ui.painter(), rect);
            });
        }
        let anno = ColAnno {
            types: col_types,
            comments: col_comments,
            pk_cols,
        };
        for (vw, &vi) in vis_idx.iter().enumerate() {
            let c = &columns[vi];
            let sorted = srt
                .as_ref()
                .and_then(|(scn, asc)| (*scn == *c).then_some(*asc));
            header.col(|ui| {
                let rect = ui.max_rect();
                if geom.header_top.is_none() {
                    geom.header_top = Some(rect.top());
                }
                // 视口外的列头同样不排版不画(列名/类型/注释三段每帧都要排版;
                // 排序点击/漏斗/右键菜单 egui 本就被 clip 拦住)。冻结列头滚出时
                // 由 draw_frozen_overlay 重绘
                if !ui.is_rect_visible(rect) {
                    return;
                }
                let painter = ui.painter().with_clip_rect(rect);
                // 列头底色:整体 header 一档;排序列再亮一档(hover)以示状态
                painter.rect_filled(
                    rect,
                    0,
                    if sorted.is_some() { p.hover } else { p.header },
                );
                let has_cond = conds.iter().any(|(cc, _, _)| cc == c);
                let pointer_here = ui
                    .input(|i| i.pointer.latest_pos())
                    .map(|pt| rect.contains(pt))
                    .unwrap_or(false);
                let funnel_rect = paint_col_head(
                    &painter,
                    rect,
                    c,
                    sorted,
                    &anno,
                    has_cond,
                    pointer_here,
                );
                // 列间竖线:列头与数据格共用同一条分隔线
                ui.painter().line_segment(
                    [rect.right_top(), rect.right_bottom()],
                    egui::Stroke::new(1.0, p.border),
                );
                let resp = ui.allocate_rect(rect, Sense::click());
                // 漏斗命中判定优先于整列排序点击
                if resp.clicked() {
                    if let Some(pt) = resp.interact_pointer_pos() {
                        if funnel_rect.contains(pt) {
                            *col_where_out = Some((c.clone(), "contains".into(), String::new()));
                        } else {
                            *sc = Some(c.clone());
                        }
                    } else {
                        *sc = Some(c.clone());
                    }
                }
                // 悬停提示:字段注释(用户要看的)+ 空行 + 操作说明(兜底教学)
                {
                    let mut tip = String::new();
                    if let Some(cm) = col_comments.get(c).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                        tip.push_str(cm);
                        tip.push_str("\n\n");
                    }
                    tip.push_str(ui_kit::t!(
                        "Click to sort: asc → desc → clear · funnel: filter this column · drag column edge to resize",
                        "点击排序:升序 → 降序 → 取消 · 漏斗:按本列筛选 · 拖动列边缘调宽"
                    ));
                    resp.clone().tip(tip);
                }
                // 列头右键:排序/按列筛选/列统计/冻结(与冻结覆盖层共用)
                header_col_menu(
                    &resp,
                    c,
                    vw,
                    vis_idx.len(),
                    frozen_vis,
                    rows,
                    columns,
                    set_sort,
                    clear_sort,
                    col_where_out,
                    col_stat_col,
                    frozen_out,
                );
                theme::header_bottom_line(ui);
            });
        }
        // 末尾占位列表头:保持表头背景和底边线连续
        header.col(|ui| {
            let rect = ui.max_rect();
            ui.painter().rect_filled(rect, 0, p.header);
            theme::header_bottom_line(ui);
        });
    })
    .body(|body| {
        // 表格实际渲染列宽(TableState 可能保持/被拖宽,与启发式不同);冻结覆盖层用其对齐
        actual_widths.set(body.widths().to_vec());
        let ws_snapshot: Vec<f32> = body.widths().to_vec();
        // 诊断:测试按真实布局算点击坐标(列宽/内容左缘/表头顶)
        #[cfg(test)]
        {
            let geom_top = geom.header_top;
            let body_left = body.max_rect().left();
            body_ctx.data_mut(|d| {
                d.insert_temp(
                    egui::Id::new(("data-geom", tab_id)),
                    (ws_snapshot.clone(), body_left, geom_top),
                )
            });
        }
        let sel_norm = (*sel_range).map(norm_range);
        let range_flags = |ri: usize, ci: usize| -> (bool, (bool, bool, bool, bool)) {
            match sel_norm {
                Some(((r1, c1), (r2, c2))) => {
                    let hit = ri >= r1 && ri <= r2 && ci >= c1 && ci <= c2;
                    (
                        hit,
                        (
                            hit && ri == r1,
                            hit && ri == r2,
                            hit && ci == c1,
                            hit && ci == c2,
                        ),
                    )
                }
                None => (false, (false, false, false, false)),
            }
        };
        // 行悬停:每格用自身矩形判定(同行的格共享同一 y 波段);
        // 此前跨行累积并集会把悬停行下方全部行点亮
        let hovers = |rect: egui::Rect| {
            pointer
                .map(|pt| {
                    pt.y >= rect.top()
                        && pt.y < rect.bottom()
                        && pt.x >= table_left
                        && pt.x <= table_right
                })
                .unwrap_or(false)
        };
        // rows() 消费 body:先取数据区矩形供空行延伸
        let brect = body.max_rect();
        body.rows(theme::row_h(), rows.len(), |mut row| {
            let ri = row.index();
            let row_y = std::cell::Cell::new(f32::NAN);
            let rowdata = &rows[ri];
            let is_editing_row = matches!(*editing, Some((er, _)) if er == ri);
            if is_editing_row {
                editing_row_rendered.set(true);
            }
            let row_selected = matches!(*selected, Some((sr, _)) if sr == ri)
                || multi_sel.binary_search(&ri).is_ok();
            let row_no = ri + 1;
            let mut hovered = false;
            if show_rowno {
                row.col(|ui| {
                    let rect = ui.max_rect();
                    row_y.set(rect.top());
                    hovered = hovers(rect);
                    if row_selected {
                        ui.painter().rect_filled(rect, 0, p.selected_row);
                    } else if hovered {
                        ui.painter().rect_filled(rect, 0, p.row_hover);
                    } else if ri % 2 == 1 {
                        ui.painter().rect_filled(rect, 0, p.stripe);
                    }
                    ui.painter().text(
                        egui::pos2(rect.right() - 14.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        format!("{row_no}"),
                        egui::FontId::proportional(theme::fs_px(11.0)),
                        if row_selected { p.accent } else { p.muted },
                    );
                    theme::col_right_line(ui);
                    let resp = ui.allocate_rect(rect, Sense::click());
                    // 行号点击选择:单击=单选;⌘=切换多选;Shift=范围选(直接操作,不走弹窗)
                    let (cmd, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
                    if resp.clicked() {
                        *new_selection = Some(Some((ri, 0)));
                        if cmd {
                            if let Some(pos) = multi_sel.iter().position(|&r| r == ri) {
                                multi_sel.remove(pos);
                            } else {
                                multi_sel.push(ri);
                                multi_sel.sort_unstable();
                            }
                        } else if shift {
                            let anchor = multi_sel.last().copied().unwrap_or(ri);
                            let (lo, hi) = (anchor.min(ri), anchor.max(ri));
                            *multi_sel = (lo..=hi).collect();
                        } else {
                            multi_sel.clear();
                        }
                    }
                    if resp.clicked() &&
                        !pk_cols.is_empty() &&
                        crate::grid::cell_double_clicked(
                            ui,
                            egui::Id::new(("rowno-dbl", tab_id)),
                            (ri, 0),
                        )
                    {
                        *detail = true;
                    }
                });
            }

            for (ci, &vi) in vis_idx.iter().enumerate() {
                let col_name = &columns[vi];
                // 冻结列已横向滚出视口:编辑框改由覆盖层绘制,底层画普通格避免双 TextEdit 抢焦点
                let frozen_scrolled = frozen_vis > 0
                    && ci < frozen_vis
                    && LAST_HSCROLL_X.load(std::sync::atomic::Ordering::Relaxed) as f32 > 0.5;
                let cell_editing =
                    matches!(*editing, Some((er, ec)) if er == ri && ec == ci) && !frozen_scrolled;
                let changed = changed_ix
                    .get(&ri)
                    .is_some_and(|s| s.contains(col_name.as_str()));
                if cell_editing {
                    row.col(|ui| {
                        let rect = ui.max_rect();
                        ui.painter().rect_filled(rect, 0, p.bg);
                        let inner = rect.shrink2(egui::vec2(4.0, 3.0));
                        let resp = ui
                            .allocate_new_ui(
                                egui::UiBuilder::new()
                                    .max_rect(inner)
                                    .layout(Layout::left_to_right(Align::Center)),
                                |ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(draft)
                                            .frame(false)
                                            .margin(egui::Margin::symmetric(6, 0))
                                            .font(egui::FontId::proportional(theme::fs_data()))
                                            .desired_width(inner.width()),
                                    )
                                },
                            )
                            .inner;
                        resp.request_focus();
                        // Tab 留给网格:提交后移到下一格,而不是被 egui 拿去遍历焦点
                        ui.memory_mut(|mem| mem.set_focus_lock_filter(resp.id, EDIT_FOCUS_KEYS));
                        ui.painter().rect_stroke(
                            rect.shrink(1.0),
                            egui::CornerRadius::same(3),
                            egui::Stroke::new(1.0, p.accent),
                            egui::StrokeKind::Inside,
                        );
                        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let (tab, shift) =
                            ui.input(|i| (i.key_pressed(egui::Key::Tab), i.modifiers.shift));
                        if esc {
                            *editing = None;
                            refocus.set(true);
                        } else if enter || tab {
                            *cr = Some((ri, ci, draft.clone()));
                            *editing = None;
                            // 单格编辑:回车向下、Tab 向右(Shift 反向),顺着一路录;
                            // 往整个选区批量填充后留在原处
                            let spanning = sel_range
                                .as_ref()
                                .map(|rr| {
                                    let (a, b) = norm_range(*rr);
                                    a != b
                                })
                                .unwrap_or(false);
                            if !spanning {
                                after_edit.set(Some(if enter {
                                    GridMotion::Rows(1)
                                } else {
                                    GridMotion::Tab(if shift { -1 } else { 1 })
                                }));
                            }
                            refocus.set(true);
                        } else if resp.lost_focus() {
                            *cr = Some((ri, ci, draft.clone()));
                            *editing = None;
                        }
                    });
                } else {
                    let v = &rowdata[vi];
                    let is_sel = matches!(*selected, Some((sr, sc)) if sr == ri && sc == ci);
                    let (range_hit, range_edges) = range_flags(ri, ci);
                    row.col(|ui| {
                        hovered = hovers(ui.max_rect());
                        draw_data_cell(
                            ui,
                            v,
                            changed,
                            !pk_cols.is_empty(),
                            pk_cols.contains(col_name),
                            ri,
                            ci,
                            is_sel,
                            row_selected,
                            hovered,
                            editing,
                            draft,
                            selected,
                            new_selection,
                            copy_text,
                            columns,
                            rowdata,
                            menu_action,
                            tab_id,
                            view_cell,
                            set_null,
                            detail,
                            col_name,
                            num_flags[ci],
                            col_where_out,
                            mysql_q,
                            multi_sel,
                            range_hit,
                            range_edges,
                        );
                    });
                }
            }
            // 末尾占位列:延续行背景/悬停/选中和行线
            row.col(|ui| {
                hovered = hovers(ui.max_rect());
                let rect = ui.max_rect();
                if !show_rowno {
                    row_y.set(rect.top());
                }
                if row_selected {
                    ui.painter().rect_filled(rect, 0, p.selected_row);
                } else if hovered {
                    ui.painter().rect_filled(rect, 0, p.row_hover);
                } else if ri % 2 == 1 {
                    ui.painter().rect_filled(rect, 0, p.stripe);
                }
                if ui.allocate_rect(rect, Sense::click()).clicked() {
                    *new_selection = Some(Some((ri, 0)));
                }
            });
            geom.vis_rows.push((ri, row_y.get()));
            let _ = is_editing_row;
        });
        // 空白区网格延续(Notion/Linear 式):数据行下方到网格底部画空行
        // 斑马纹+行线——评审两轮共指"5 行数据下方 500px 纯背景的断裂感"。
        // 放在逐行闭包之外(此前写在闭包内,每渲染一行就把整个空白区重画一遍,
        // 冗余倍数 = 可见行数)
        {
            let mut y = brect.top() + rows.len() as f32 * theme::row_h();
            let mut empty_ri = rows.len();
            while y + theme::row_h() <= brect.bottom() + 0.5 {
                let band = egui::Rect::from_min_max(
                    egui::pos2(brect.left(), y),
                    egui::pos2(brect.right(), y + theme::row_h()),
                );
                if empty_ri % 2 == 1 {
                    body_painter.rect_filled(band, 0, p.stripe);
                }
                // 列分隔线延续到空白区:竖线位置与数据列右缘对齐
                let mut ex = band.left();
                for w in ws_snapshot.iter() {
                    ex += w;
                    if ex >= band.right() - 1.0 {
                        break;
                    }
                    body_painter.line_segment(
                        [egui::pos2(ex - 0.5, band.top()), egui::pos2(ex - 0.5, band.bottom())],
                        egui::Stroke::new(1.0, p.row_line),
                    );
                }
                y += theme::row_h();
                empty_ri += 1;
            }
        }
        // —— 矩形拖选状态机(直接操作):按住数据格拖 = 选区;按住行号拖 = 行多选。
        // 命中用几何反推;钉住覆盖层滚动时做逆映射(按上一帧横向偏移)
        {
            let pointer_pos = pointer_pos_dv;
            let ws = &ws_snapshot;
            let rowno_w = if show_rowno {
                ws.first().copied().unwrap_or(48.0)
            } else {
                0.0
            };
            let w_of = |i: usize| -> f32 {
                ws.get(if show_rowno { 1 + i } else { i })
                    .copied()
                    .unwrap_or(120.0)
            };
            let body_top = geom.header_top.unwrap_or(f32::NEG_INFINITY) + theme::data_header_h();
            let off_x = LAST_HSCROLL_X.load(std::sync::atomic::Ordering::Relaxed) as f32;
            // 屏幕 y → 行号(行虚拟化首行带裁剪,须按记录的真实行带查)
            let row_at = |py: f32| -> Option<usize> {
                geom.vis_rows
                    .iter()
                    .find(|(_, y)| py >= *y && py < *y + theme::row_h())
                    .map(|(ri, _)| *ri)
            };
            // 屏幕坐标 → (行, 可视列);行号列返回 None 由行号分支处理
            let hit = |pt: egui::Pos2| -> Option<(usize, usize)> {
                if pt.y < body_top {
                    return None;
                }
                let ri = row_at(pt.y)?;
                if ri >= rows.len() {
                    return None;
                }
                if frozen_vis > 0 && off_x > 0.5 {
                    let viewport_left = table_left + off_x;
                    let region_w = rowno_w + (0..frozen_vis).map(w_of).sum::<f32>();
                    if pt.x >= viewport_left && pt.x < viewport_left + region_w {
                        if pt.x < viewport_left + rowno_w {
                            return None;
                        }
                        let fx = pt.x - viewport_left - rowno_w;
                        let mut acc = 0.0;
                        let mut ci = frozen_vis - 1;
                        for i in 0..frozen_vis {
                            let w2 = w_of(i);
                            if fx < acc + w2 {
                                ci = i;
                                break;
                            }
                            acc += w2;
                        }
                        return Some((ri, ci));
                    }
                }
                let cx = pt.x - table_left;
                if cx < rowno_w {
                    return None;
                }
                let mut acc = rowno_w;
                for i in 0..vis_idx.len() {
                    let w2 = w_of(i);
                    if cx < acc + w2 {
                        return Some((ri, i));
                    }
                    acc += w2;
                }
                None
            };
            let rowno_hit = |pt: egui::Pos2| -> Option<usize> {
                if rowno_w <= 0.0 || pt.y < body_top {
                    return None;
                }
                let ri = row_at(pt.y)?;
                if ri >= rows.len() {
                    return None;
                }
                if frozen_vis > 0 && off_x > 0.5 {
                    let viewport_left = table_left + off_x;
                    ((pt.x >= viewport_left) && (pt.x < viewport_left + rowno_w)).then_some(ri)
                } else {
                    ((pt.x >= table_left) && (pt.x < table_left + rowno_w)).then_some(ri)
                }
            };
            if p_pressed && pointer_on_grid_layer {
                if let Some(pt) = pointer_pos {
                    let (cmd, shift) = (pointer_cmd_dv, pointer_shift_dv);
                    // 列缘(±4px):交给外层做双击自适应。仍按普通格选中(无害),
                    // 但不给拖选设锚——按住列缘移动是 egui_extras 的拖宽,不该拉出选区
                    {
                        let header_top = geom.header_top.unwrap_or(f32::INFINITY);
                        let y_ok = pt.y >= header_top && pt.y <= brect.bottom() - 16.0;
                        // 边界 b 是列 b-1 的右缘:拖它改的是左列宽,双击自适应的也必须是左列
                        let mut x = table_left + rowno_w + w_of(0);
                        let on_edge = (y_ok && vis_idx.len() > 0).then(|| {
                            let mut hit_b = None;
                            for b in 1..=vis_idx.len() {
                                if (pt.x - x).abs() <= 4.0 {
                                    hit_b = Some(b);
                                }
                                x += w_of(b);
                            }
                            hit_b
                        });
                        // 列缘是列的把手(拖宽 / 双击自适应):不点选、不给拖选设锚——
                        // 按住列缘移动是 egui_extras 的拖宽,双击是自适应,都不该落到旁边的格上
                        if let Some(Some(b)) = on_edge {
                            *edge_hit = Some(b);
                            *sel_range = None;
                        } else if let Some(ri) = rowno_hit(pt) {
                        *drag_row = Some(ri);
                        *sel_range = None;
                        if !cmd && !shift {
                            multi_sel.clear();
                        }
                    } else if let Some((ri, ci)) = hit(pt) {
                        let anchor = if shift {
                            (*selected).unwrap_or((ri, ci))
                        } else {
                            (ri, ci)
                        };
                        *sel_range = Some(norm_range((anchor, (ri, ci))));
                        *drag_sel = Some(anchor);
                        *selected = Some((ri, ci));
                        if !shift {
                            multi_sel.clear();
                        }
                    } else {
                        // 按在占位列/表尾空白:解除矩形选区(拖选高亮不残留)
                        *sel_range = None;
                    }
                    }
                }
            } else if p_down {
                if let Some(pt) = pointer_pos {
                    if let (Some(a), Some(ri)) = (*drag_row, rowno_hit(pt)) {
                        let (lo, hi) = (a.min(ri), a.max(ri));
                        *multi_sel = (lo..=hi).collect();
                    } else if let (Some(anchor), Some((ri, ci))) = (*drag_sel, hit(pt)) {
                        let next = norm_range((anchor, (ri, ci)));
                        if *sel_range != Some(next) {
                            *sel_range = Some(next);
                        }
                        if next.0 != next.1 {
                            // 拖出了多格选区:起点那一下不再算双击的前半程
                            crate::grid::reset_double_click(
                                &pointer_ctx,
                                egui::Id::new(("cell-dbl", tab_id)),
                            );
                        }
                    }
                }
            }
            if p_released {
                *drag_sel = None;
                *drag_row = None;
            }
        }
    });
    // 编辑行滚出视口(本帧未渲染):取消编辑,避免悬死状态
    if editing_at_frame_start && editing.is_some() && !editing_row_rendered.get() {
        *editing = None;
    }
}

/// 冻结列覆盖层:横向滚动时把「行号 + 前 frozen_vis 个可见列」钉在视口左侧重绘。
/// 底层这些格已随内容滚出视口;覆盖层按表格实际渲染列宽对齐,
/// 交互(排序/选中/多选/编辑/右键菜单)与普通格完全一致。
#[allow(clippy::too_many_arguments)]
fn draw_frozen_overlay(
    ui: &mut egui::Ui,
    tab_id: &str,
    rows: &[Vec<Option<String>>],
    columns: &[String],
    col_types: &std::collections::HashMap<String, String>,
    col_comments: &std::collections::HashMap<String, String>,
    vis_idx: &[usize],
    frozen_vis: usize,
    offset_x: f32,
    prev_hscroll: f32,
    actual_widths: &std::cell::Cell<Vec<f32>>,
    show_rowno: bool,
    geom: &FrozenGeom,
    editing: &mut Option<(usize, usize)>,
    draft: &mut String,
    changes: &[(usize, String, Option<String>)],
    pk_cols: &[String],
    selected: &mut Option<(usize, usize)>,
    multi_sel: &mut Vec<usize>,
    sort: &Option<(String, bool)>,
    sc: &mut Option<String>,
    cr: &mut Option<(usize, usize, String)>,
    new_selection: &mut Option<Option<(usize, usize)>>,
    copy_text: &mut Option<String>,
    menu_action: &mut Option<TabAction>,
    view_cell: &mut Option<(String, String)>,
    set_null: &mut Option<(usize, usize)>,
    detail: &mut bool,
    set_sort: &mut Option<(String, bool)>,
    clear_sort: &mut bool,
    col_where_out: &mut Option<(String, String, String)>,
    col_stat_col: &mut Option<String>,
    mysql_q: bool,
    frozen_out: &mut Option<i64>,
    sel_range: &Option<((usize, usize), (usize, usize))>,
    // 键盘交互:编辑提交后的去向 / 是否把焦点还给网格
    after_edit: &std::cell::Cell<Option<GridMotion>>,
    refocus: &std::cell::Cell<bool>,
) {
    if frozen_vis == 0 || offset_x <= 0.5 {
        return;
    }
    let changed_ix: std::collections::HashMap<usize, std::collections::HashSet<&str>> = changes
        .iter()
        .fold(Default::default(), |mut m, (r, c, _)| {
            m.entry(*r).or_default().insert(c.as_str());
            m
        });
    let widths = actual_widths.replace(Vec::new());
    let rowno_w = if show_rowno {
        widths.first().copied().unwrap_or(48.0)
    } else {
        0.0
    };
    let frozen_ws: Vec<f32> = (0..frozen_vis)
        .map(|v| {
            widths
                .get(if show_rowno { 1 + v } else { v })
                .copied()
                .unwrap_or(120.0)
        })
        .collect();
    let p = theme::c();
    let left = ui.max_rect().left();
    let top = geom.header_top.unwrap_or_else(|| ui.max_rect().top());
    // 底部让开常驻横向滚动条条带(bar_width 12 + 边距),否则最左段被底色涂没
    let bottom = (ui.max_rect().bottom() - 16.0).max(top);
    let region_w = rowno_w + frozen_ws.iter().sum::<f32>();
    if region_w < 1.0 || !(bottom > top) {
        return;
    }
    let region =
        egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(region_w, bottom - top));
    let painter = ui.painter().with_clip_rect(region);
    // 先整块铺底色,再逐带画(行带之间与末行以下的空隙保持表底色)
    painter.rect_filled(region, 0, p.bg);
    let pointer = ui.input(|i| i.pointer.latest_pos());

    // ---- 钉住的表头(与底层列头同一套两行三段式绘制)
    let header_rect =
        egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(region_w, theme::data_header_h()));
    painter.rect_filled(header_rect, 0, p.header);
    if show_rowno {
        painter.text(
            egui::pos2(left + rowno_w - 14.0, top + theme::HEAD_PAD_Y + theme::HEAD_LINE1 / 2.0),
            egui::Align2::RIGHT_CENTER,
            "#",
            egui::FontId::proportional(theme::fs_px(11.0)),
            p.muted,
        );
        painter.line_segment(
            [
                egui::pos2(left + rowno_w - 0.5, top),
                egui::pos2(left + rowno_w - 0.5, header_rect.bottom()),
            ],
            egui::Stroke::new(1.0, p.border),
        );
    }
    let anno = ColAnno {
        types: col_types,
        comments: col_comments,
        pk_cols,
    };
    let mut hx = left + rowno_w;
    for (vw, &vi) in vis_idx.iter().enumerate().take(frozen_vis) {
        let c = &columns[vi];
        let w = frozen_ws[vw];
        let rect = egui::Rect::from_min_size(egui::pos2(hx, top), egui::vec2(w, theme::data_header_h()));
        let cp = painter.with_clip_rect(rect);
        let sorted = sort
            .as_ref()
            .and_then(|(scn, asc)| (*scn == *c).then_some(*asc));
        if sorted.is_some() {
            cp.rect_filled(rect, 0, p.hover);
        }
        paint_col_head(&cp, rect, c, sorted, &anno, false, false);
        painter.line_segment(
            [rect.right_top(), rect.right_bottom()],
            egui::Stroke::new(1.0, p.border),
        );
        // 与底层列头一致的交互:点击排序、右键同款菜单
        let resp = ui.interact(rect, egui::Id::new(("fz-h", tab_id, vw)), Sense::click());
        let _ = resp.clone().tip(ui_kit::t!(
            "Click to sort: asc → desc → clear; drag column edge to resize",
            "点击排序:升序 → 降序 → 取消;拖动列边缘调宽"
        ));
        if resp.clicked() {
            *sc = Some(c.clone());
        }
        header_col_menu(
            &resp,
            c,
            vw,
            vis_idx.len(),
            frozen_vis,
            rows,
            columns,
            set_sort,
            clear_sort,
            col_where_out,
            col_stat_col,
            frozen_out,
        );
        hx += w;
    }
    painter.line_segment(
        [
            egui::pos2(left, header_rect.bottom() - 0.5),
            egui::pos2(header_rect.right(), header_rect.bottom() - 0.5),
        ],
        egui::Stroke::new(1.0, p.border),
    );

    // ---- 钉住的数据行(y 用渲染时记录的真实行带;滚动偏移非行高整数倍时不可推算)
    for &(ri, y) in geom.vis_rows.iter() {
        if ri >= rows.len() || y.is_nan() {
            continue;
        }
        if y >= bottom {
            break;
        }
        let rowdata = &rows[ri];
        let row_selected =
            matches!(*selected, Some((sr, _)) if sr == ri) || multi_sel.binary_search(&ri).is_ok();
        let hovered = pointer
            .map(|pt| {
                pt.y >= y && pt.y < y + theme::row_h() && pt.x >= left && pt.x < left + region_w
            })
            .unwrap_or(false);
        let band =
            egui::Rect::from_min_size(egui::pos2(left, y), egui::vec2(region_w, theme::row_h()));
        if row_selected {
            painter.rect_filled(band, 0, p.selected_row);
        } else if hovered {
            painter.rect_filled(band, 0, p.row_hover);
        }
        // 行号格(交互与底层行号列一致:单击单选 / ⌘ 切换 / Shift 范围)
        if show_rowno {
            painter.text(
                egui::pos2(left + rowno_w - 14.0, y + theme::row_h() / 2.0),
                egui::Align2::RIGHT_CENTER,
                format!("{}", ri + 1),
                egui::FontId::proportional(theme::fs_px(11.0)),
                if row_selected { p.accent } else { p.muted },
            );
            painter.line_segment(
                [
                    egui::pos2(left, y + theme::row_h() - 0.5),
                    egui::pos2(left + region_w, y + theme::row_h() - 0.5),
                ],
                egui::Stroke::new(1.0, p.row_line),
            );
            let r =
                egui::Rect::from_min_size(egui::pos2(left, y), egui::vec2(rowno_w, theme::row_h()));
            let resp = ui.interact(r, egui::Id::new(("fz-r", tab_id, ri)), Sense::click());
            let (cmd, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
            if resp.clicked() {
                *new_selection = Some(Some((ri, 0)));
                if cmd {
                    if let Some(pos) = multi_sel.iter().position(|&x| x == ri) {
                        multi_sel.remove(pos);
                    } else {
                        multi_sel.push(ri);
                        multi_sel.sort_unstable();
                    }
                } else if shift {
                    let anchor = multi_sel.last().copied().unwrap_or(ri);
                    let (lo, hi) = (anchor.min(ri), anchor.max(ri));
                    *multi_sel = (lo..=hi).collect();
                } else {
                    multi_sel.clear();
                }
            }
            if resp.clicked() &&
                !pk_cols.is_empty() &&
                crate::grid::cell_double_clicked(ui, egui::Id::new(("rowno-dbl", tab_id)), (ri, 0))
            {
                *detail = true;
            }
        }
        // 冻结数据格:子 ui 定位到钉住矩形后复用 draw_data_cell(选中/编辑入口/右键菜单全套)
        let mut x = left + rowno_w;
        for (ci, &vi) in vis_idx.iter().enumerate().take(frozen_vis) {
            let col_name = &columns[vi];
            let w = frozen_ws[ci];
            let rect = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, theme::row_h()));
            let v = rowdata.get(vi).unwrap_or(&None);
            let (range_hit, range_edges) = match sel_range.map(norm_range) {
                Some(((r1, c1), (r2, c2))) => {
                    let hit = ri >= r1 && ri <= r2 && ci >= c1 && ci <= c2;
                    (
                        hit,
                        (
                            hit && ri == r1,
                            hit && ri == r2,
                            hit && ci == c1,
                            hit && ci == c2,
                        ),
                    )
                }
                None => (false, (false, false, false, false)),
            };
            let changed = changed_ix
                .get(&ri)
                .is_some_and(|s| s.contains(col_name.as_str()));
            let cell_editing = matches!(*editing, Some((er, ec)) if er == ri && ec == ci);
            let mut cell_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            if cell_editing && prev_hscroll > 0.5 {
                // 编辑框由覆盖层持有(底层此刻画普通格,避免双 TextEdit 抢焦点)
                cell_ui.painter().rect_filled(rect, 0, p.bg);
                let inner = rect.shrink2(egui::vec2(4.0, 3.0));
                let mut eui = cell_ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(inner)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                let resp = eui.add(
                    egui::TextEdit::singleline(draft)
                        .frame(false)
                        .margin(egui::Margin::symmetric(6, 0))
                        .font(egui::FontId::proportional(theme::fs_data()))
                        .desired_width(inner.width()),
                );
                resp.request_focus();
                ui.memory_mut(|mem| mem.set_focus_lock_filter(resp.id, EDIT_FOCUS_KEYS));
                cell_ui.painter().rect_stroke(
                    rect.shrink(1.0),
                    egui::CornerRadius::same(3),
                    egui::Stroke::new(1.0, p.accent),
                    egui::StrokeKind::Inside,
                );
                let esc = cell_ui.input(|i| i.key_pressed(egui::Key::Escape));
                let enter = cell_ui.input(|i| i.key_pressed(egui::Key::Enter));
                let (tab, shift) =
                    cell_ui.input(|i| (i.key_pressed(egui::Key::Tab), i.modifiers.shift));
                if esc {
                    *editing = None;
                    refocus.set(true);
                } else if enter || tab {
                    *cr = Some((ri, ci, draft.clone()));
                    *editing = None;
                    after_edit.set(Some(if enter {
                        GridMotion::Rows(1)
                    } else {
                        GridMotion::Tab(if shift { -1 } else { 1 })
                    }));
                    refocus.set(true);
                } else if resp.lost_focus() {
                    *cr = Some((ri, ci, draft.clone()));
                    *editing = None;
                }
            } else {
                let is_sel = matches!(*selected, Some((sr, sc2)) if sr == ri && sc2 == ci);
                draw_data_cell(
                    &mut cell_ui,
                    v,
                    changed,
                    !pk_cols.is_empty(),
                    pk_cols.contains(col_name),
                    ri,
                    ci,
                    is_sel,
                    row_selected,
                    hovered,
                    editing,
                    draft,
                    selected,
                    new_selection,
                    copy_text,
                    columns,
                    rowdata,
                    menu_action,
                    tab_id,
                    view_cell,
                    set_null,
                    detail,
                    col_name,
                    col_types
                        .get(col_name)
                        .map(|t| {
                            matches!(
                                theme::classify_type(t),
                                theme::TypeKind::Integer | theme::TypeKind::Numeric
                            )
                        })
                        .unwrap_or(false),
                    col_where_out,
                    mysql_q,
                    multi_sel,
                    range_hit,
                    range_edges,
                );
            }
            x += w;
        }
    }
    // 与滚动区分界的右缘竖线
    painter.line_segment(
        [
            egui::pos2(left + region_w - 0.5, top),
            egui::pos2(left + region_w - 0.5, bottom),
        ],
        egui::Stroke::new(2.0, p.border),
    );
}

/// 列头右键菜单(底层列头与冻结覆盖层共用;动作经 out 参数由调用方落地)
#[allow(clippy::too_many_arguments)]
fn header_col_menu(
    resp: &egui::Response,
    col: &str,
    vw: usize,
    vis_len: usize,
    frozen_vis: usize,
    rows: &[Vec<Option<String>>],
    columns: &[String],
    set_sort: &mut Option<(String, bool)>,
    clear_sort: &mut bool,
    col_where_out: &mut Option<(String, String, String)>,
    col_stat_col: &mut Option<String>,
    frozen_out: &mut Option<i64>,
) {
    let mut col_menu: Option<u8> = None;
    let _ = resp.clone().context_menu(|ui| {
        if theme::menu_item(ui, &ui_kit::t!("Sort Ascending", "升序排序"))
            .clicked()
        {
            col_menu = Some(0);
            ui.close_menu();
        }
        if theme::menu_item(ui, &ui_kit::t!("Sort Descending", "降序排序"))
            .clicked()
        {
            col_menu = Some(1);
            ui.close_menu();
        }
        if theme::menu_item(ui, &ui_kit::t!("Clear Sort", "取消排序")).clicked() {
            col_menu = Some(2);
            ui.close_menu();
        }
        ui.separator();
        if theme::menu_item(ui, &ui_kit::t!(
                "Filter by This Value (= first row)",
                "筛选此值(=当前页首行值)"
            ))
            .clicked()
        {
            col_menu = Some(3);
            ui.close_menu();
        }
        if theme::menu_item(ui, &ui_kit::t!("Filter NULL Values", "筛选 NULL 值"))
            .clicked()
        {
            col_menu = Some(4);
            ui.close_menu();
        }
        if theme::menu_item(ui, &ui_kit::t!("Filter Non-NULL Values", "筛选非空值"))
            .clicked()
        {
            col_menu = Some(5);
            ui.close_menu();
        }
        ui.separator();
        if theme::menu_item(ui, &ui_kit::t!("Column Stats (Current Page)", "列统计(当前页)"))
            .clicked()
        {
            col_menu = Some(6);
            ui.close_menu();
        }
        ui.separator();
        if vw + 1 < vis_len
            && theme::menu_item(ui, &ui_kit::t!("Freeze to This Column", "冻结到此列"))
                .clicked()
        {
            col_menu = Some(7);
            ui.close_menu();
        }
        if frozen_vis > 0
            && theme::menu_item(ui, &ui_kit::t!("Unfreeze Columns", "取消冻结列"))
                .clicked()
        {
            col_menu = Some(8);
            ui.close_menu();
        }
    });
    if let Some(act) = col_menu {
        let col = col.to_string();
        match act {
            0 => *set_sort = Some((col, true)),
            1 => *set_sort = Some((col, false)),
            2 => *clear_sort = true,
            3 => {
                if let Some(v) = rows.first().and_then(|r| {
                    columns
                        .iter()
                        .position(|x| x == &col)
                        .and_then(|i| r[i].clone())
                }) {
                    *col_where_out = Some((col, "=".to_string(), v));
                }
            }
            4 => {
                *col_where_out = Some((col, "IS NULL".to_string(), String::new()));
            }
            5 => {
                *col_where_out = Some((col, "IS NOT NULL".to_string(), String::new()));
            }
            6 => {
                *col_stat_col = Some(col);
            }
            7 => {
                *frozen_out = Some(vw as i64 + 1);
            }
            _ => {
                *frozen_out = Some(-1);
            }
        }
    }
}


/// 数据格右侧竖线(DBX:列间有分隔线,行间只靠斑马纹)

// ---------------------------------------------------------------- 列头(DBX 两行三段式)


/// 列头标注素材:类型小字/注释/主键(第二、三行的内容)
#[derive(Clone, Copy)]
struct ColAnno<'a> {
    types: &'a std::collections::HashMap<String, String>,
    comments: &'a std::collections::HashMap<String, String>,
    pk_cols: &'a [String],
}

/// 主键钥匙小图标(圆环 + 钥匙柄),约 9×5

/// 未排序的双向小箭头(↑↓ 并排),提示本列可点排序
fn paint_sort_pair(p: &egui::Painter, center: egui::Pos2, color: Color32) {
    let st = egui::Stroke::new(1.1, color);
    let (x, y) = (center.x, center.y);
    p.line_segment([egui::pos2(x - 2.0, y + 4.0), egui::pos2(x - 2.0, y - 4.0)], st);
    p.line_segment([egui::pos2(x - 2.0, y - 4.0), egui::pos2(x - 4.4, y - 1.6)], st);
    p.line_segment([egui::pos2(x - 2.0, y - 4.0), egui::pos2(x + 0.4, y - 1.6)], st);
    p.line_segment([egui::pos2(x + 2.6, y - 4.0), egui::pos2(x + 2.6, y + 4.0)], st);
    p.line_segment([egui::pos2(x + 2.6, y + 4.0), egui::pos2(x + 0.2, y + 1.6)], st);
    p.line_segment([egui::pos2(x + 2.6, y + 4.0), egui::pos2(x + 5.0, y + 1.6)], st);
}

/// 行号列头(表数据页与结果网格共用):"#" 对齐列名的名称行,
/// 右缘一道分隔线 + 底线

/// 结果网格的列头(不能排序/筛选):只有 名称 + 类型 两行

/// DBX 式列头:第一行 名称 + 排序 + 漏斗;第二行 🔑 + 类型(按类别着色);
/// 第三行 注释(有才显示)。返回漏斗控件的命中矩形
fn paint_col_head(
    painter: &egui::Painter,
    rect: egui::Rect,
    name: &str,
    sorted: Option<bool>,
    anno: &ColAnno,
    has_cond: bool,
    hovered: bool,
) -> egui::Rect {
    let p = theme::c();
    let cy1 = rect.top() + theme::HEAD_PAD_Y + theme::HEAD_LINE1 / 2.0;
    // 标题优先:列被压窄(宽表)时按"标题放不放得下"逐级让出控件的位置。
    // 宽裕:箭头 + 漏斗;窄:已排序的只留箭头,否则只留漏斗;
    // 最窄:平时什么都不画,悬停/已有条件时才叠一个漏斗
    let title_w = painter
        .layout_no_wrap(name.to_string(), theme::bold(theme::fs_header()), p.text)
        .size()
        .x;
    let full = rect.width() - theme::HEAD_PAD_X * 2.0;
    // 降噪:未排序的双箭头只在悬停时出现(此前常驻);已排序列的箭头常驻(状态要有归属);
    // 漏斗只在悬停或该列已有筛选条件时出现(此前常驻灰漏斗)。注释挪到悬停提示,
    // 表头只剩 名称 + 类型 两行
    let (reserve, show_pair, show_funnel) = if sorted.is_some() {
        if full - 20.0 >= title_w {
            (20.0, false, false)
        } else {
            (16.0, false, false)
        }
    } else if full - 36.0 >= title_w && hovered {
        (36.0, true, true)
    } else if full - 20.0 >= title_w {
        (20.0, false, hovered || has_cond)
    } else {
        (0.0, false, hovered || has_cond)
    };
    let roomy = reserve >= 36.0;
    let sort_center = egui::pos2(
        if roomy { rect.right() - 20.0 } else { rect.right() - 10.0 },
        cy1,
    );
    let funnel_rect = egui::Rect::from_center_size(
        egui::pos2(
            if roomy { rect.right() - 6.0 } else { rect.right() - 10.0 },
            cy1,
        ),
        egui::vec2(16.0, 16.0),
    );
    // 名称右侧让出控件的位置
    theme::paint_col_title(painter, rect, name, reserve);
    match sorted {
        Some(asc) => paint_sort_arrow(painter, sort_center.x, cy1, asc, p.accent),
        None if show_pair => paint_sort_pair(painter, sort_center, p.muted),
        None => {}
    }
    // 漏斗:常显(灰);该列已有条件点亮,悬停提亮
    if show_funnel {
        icons::funnel_glyph(
            painter,
            funnel_rect.center(),
            if has_cond {
                p.accent
            } else if hovered {
                p.text2
            } else {
                p.muted
            },
        );
    }
    let ty = anno.types.get(name).map(String::as_str).filter(|t| !t.is_empty());
    // 注释不再画在表头第三行(挤),挪到列头悬停提示(调用方组装)
    theme::paint_col_anno(painter, rect, ty, None, anno.pk_cols.iter().any(|k| k == name));
    // 漏斗不显示时返回空矩形:点击列头就是排序
    if show_funnel {
        funnel_rect
    } else {
        egui::Rect::NOTHING
    }
}

/// 第一行:列名(13px 粗体);`reserve_right` 是名称右侧让给控件的宽度

/// 第二行:主键钥匙 + 类型小字(按类别着色);第三行:列注释(灰字,有才显示)

fn paint_sort_arrow(p: &egui::Painter, x: f32, y: f32, asc: bool, color: Color32) {
    let s = 3.0;
    let pts = if asc {
        vec![
            egui::pos2(x - s, y + s / 2.0),
            egui::pos2(x + s, y + s / 2.0),
            egui::pos2(x, y - s),
        ]
    } else {
        vec![
            egui::pos2(x - s, y - s / 2.0),
            egui::pos2(x + s, y - s / 2.0),
            egui::pos2(x, y + s),
        ]
    };
    p.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
}

/// 诊断(视口剔除回归):数据格绘制/被剔除计数,kittest 断言"滚出视口的格子不排版"
pub(crate) static CELL_PAINTED: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);
pub(crate) static CELL_CULLED: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);

/// 普通数据格:单击选中行,双击编辑(有主键),右键菜单
#[allow(clippy::too_many_arguments)]
fn draw_data_cell(
    ui: &mut egui::Ui,
    v: &Option<String>,
    changed: bool,
    has_pk: bool,
    col_is_pk: bool,
    ri: usize,
    ci: usize,
    is_sel: bool,
    row_selected: bool,
    hovered_row: bool,
    editing: &mut Option<(usize, usize)>,
    draft: &mut String,
    selected: &mut Option<(usize, usize)>,
    new_selection: &mut Option<Option<(usize, usize)>>,
    copy_text: &mut Option<String>,
    columns: &[String],
    rowdata: &[Option<String>],
    menu_action: &mut Option<TabAction>,
    tab_id: &str,
    view_cell: &mut Option<(String, String)>,
    set_null: &mut Option<(usize, usize)>,
    detail: &mut bool,
    col_name: &str,
    numeric: bool,
    col_where_out: &mut Option<(String, String, String)>,
    _mysql_q: bool,
    multi_sel: &[usize],
    range_hit: bool,
    range_edges: (bool, bool, bool, bool),
) {
    let p = theme::c();
    let rect = ui.max_rect();
    // 视口外的格子不排版不画:行已按视口虚拟化,列没有——130 列宽表每帧仍会为
    // 每个滚出的格子做一次 ~KB 级文本排版(galley 分配)。点击/悬停 egui 本就被
    // clip_rect 拦住,这些格子也画不出一个像素;冻结列滚出时由 draw_frozen_overlay
    // 重绘(覆盖层的 ui 裁剪恒非空,不受此影响)
    if !ui.is_rect_visible(rect) {
        CELL_CULLED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return;
    }
    CELL_PAINTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let painter = ui.painter().with_clip_rect(rect);
    // 行底色优先级:选中 > 悬停 > 奇偶斑马纹(Navicat 式可辨节奏)
    if row_selected {
        painter.rect_filled(rect, 0, p.selected_row);
    } else if hovered_row {
        painter.rect_filled(rect, 0, p.row_hover);
    } else if ri % 2 == 1 {
        painter.rect_filled(rect, 0, p.stripe);
    }
    let _ = is_sel; // 原型为整行淡蓝底,不再单独加重单元格
    if changed {
        painter.rect_filled(rect.shrink2(egui::vec2(2.0, 3.0)), 3, p.change_bg);
    }
    if range_hit {
        // 选区浸染 + 边缘描线(拖选/Shift 点选的矩形单元格选区)
        painter.rect_filled(rect, 0, range_tint(p.accent));
        let (t, b, l, r) = range_edges;
        let st = egui::Stroke::new(1.5, p.accent);
        if t {
            painter.line_segment([rect.left_top(), rect.right_top()], st);
        }
        if b {
            painter.line_segment([rect.left_bottom(), rect.right_bottom()], st);
        }
        if l {
            painter.line_segment([rect.left_top(), rect.left_bottom()], st);
        }
        if r {
            painter.line_segment([rect.right_top(), rect.right_bottom()], st);
        }
    }

    // 状态徽章已按用户要求撤掉(批次131·三):status 类列的 0/1 就是普通值,
    // 不再特殊标识(此前按列名画语义色小色块)
    {
        let text = icons::cell_text(v.as_deref(), 512);
        let color = icons::cell_text_color(v.as_deref(), changed);
        let font = egui::FontId::proportional(theme::fs_data());
        let g = icons::text_galley(&painter, text, font, color, rect.width() - 24.0);
        // 数字列右对齐(DBX 式:数值按个位对齐,量级一眼可比;NULL 仍靠左)
        let x = if numeric && v.is_some() {
            rect.right() - 12.0 - g.size().x
        } else {
            rect.left() + 12.0
        };
        painter.galley(
            egui::pos2(x, rect.center().y - g.size().y / 2.0),
            g,
            color,
        );
    }
    theme::col_right_line(ui);

    let resp = ui.allocate_rect(rect, Sense::click());
    if resp.clicked() {
        *new_selection = Some(Some((ri, ci)));
        *detail = true; // 点击行数据:左侧拉起详情页
    }
    // 双击要落在同一格:egui 自带判定只看间隔不看位置,快速连点两格的第二下会直接进编辑
    if has_pk && resp.clicked() &&
        crate::grid::cell_double_clicked(ui, egui::Id::new(("cell-dbl", tab_id)), (ri, ci))
    {
        *editing = Some((ri, ci));
        *draft = v.as_deref().unwrap_or("").to_string();
    }
    let menu_resp = resp.clone();
    menu_resp.context_menu(|ui| {
        *selected = Some((ri, ci));
        // 快速筛选(把条件写入筛选栏)
        ui.label(
            egui::RichText::new(ui_kit::t!("Quick Filter", "快速筛选"))
                .size(theme::fs_px(10.5))
                .color(p.muted),
        );
        if ui
            .add_enabled(
                v.is_some(),
                egui::Button::new(
                    egui::RichText::new(ui_kit::t!("= This Value", "= 此值")).size(theme::fs_px(12.0)),
                ),
            )
            .clicked()
        {
            let val = v.clone().unwrap_or_default();
            *col_where_out = Some((col_name.to_string(), "=".to_string(), val));
            ui.close_menu();
        }
        if ui
            .add_enabled(
                v.is_some(),
                egui::Button::new(
                    egui::RichText::new(ui_kit::t!("Contains Value (LIKE)", "包含此值 (LIKE)"))
                        .size(theme::fs_px(12.0)),
                ),
            )
            .clicked()
        {
            let val = v.clone().unwrap_or_default();
            *col_where_out = Some((col_name.to_string(), "LIKE".to_string(), val));
            ui.close_menu();
        }
        if theme::menu_item_rich(ui, RichText::new(ui_kit::t!("IS NULL", "此列为 NULL")).size(theme::fs_px(12.0)))
            .clicked()
        {
            *col_where_out = Some((col_name.to_string(), "IS NULL".to_string(), String::new()));
            ui.close_menu();
        }
        if theme::menu_item_rich(ui, RichText::new(ui_kit::t!("IS NOT NULL", "此列非空")).size(theme::fs_px(12.0)))
            .clicked()
        {
            *col_where_out = Some((
                col_name.to_string(),
                "IS NOT NULL".to_string(),
                String::new(),
            ));
            ui.close_menu();
        }
        ui.separator();
        if theme::menu_item(ui, &ui_kit::t!("View Full Content…", "查看完整内容…"))
            .clicked()
        {
            let text = v.as_deref().unwrap_or("").to_string();
            *view_cell = Some((col_name.to_string(), text));
            ui.close_menu();
        }
        if theme::menu_item(ui, &ui_kit::t!("View Row Details…", "查看整行详情…"))
            .clicked()
        {
            *detail = true;
            ui.close_menu();
        }
        if theme::menu_item(ui, &ui_kit::t!("Copy Cell", "复制单元格")).clicked() {
            *copy_text = v.clone();
            ui.close_menu();
        }
        if theme::menu_item(ui, &ui_kit::t!("Copy Row (TSV)", "复制整行 (TSV)"))
            .clicked()
        {
            let tsv: Vec<String> = rowdata
                .iter()
                .map(|c| c.as_deref().unwrap_or("NULL"))
                .map(|s| s.replace('\t', " ").replace('\n', " "))
                .collect();
            *copy_text = Some(tsv.join("\t"));
            ui.close_menu();
        }
        ui.separator();
        if ui
            .add_enabled(
                has_pk,
                egui::Button::new(ui_kit::t!("Edit Cell", "编辑此格")),
            )
            .clicked()
        {
            *editing = Some((ri, ci));
            *draft = v.as_deref().unwrap_or("").to_string();
            ui.close_menu();
        }
        if ui
            .add_enabled(
                has_pk && !col_is_pk && v.is_some(),
                egui::Button::new(ui_kit::t!("Set NULL", "设为 NULL")),
            )
            .clicked()
        {
            *set_null = Some((ri, ci));
            ui.close_menu();
        }
        if multi_sel.len() > 1 && multi_sel.binary_search(&ri).is_ok() {
            // 多选上下文:批量删除(直接操作)
            let del_label = ui_kit::tf!("Delete Selected {} Rows…", "删除选中 {} 行…", multi_sel.len());
            if ui
                .add_enabled(has_pk, egui::Button::new(del_label))
                .clicked()
            {
                *menu_action = Some(TabAction::DeleteRows {
                    tab_id: tab_id.to_string(),
                    ris: multi_sel.to_vec(),
                });
                ui.close_menu();
            }
        } else if ui
            .add_enabled(
                has_pk,
                egui::Button::new(ui_kit::t!("Delete Row…", "删除此行…")),
            )
            .clicked()
        {
            *menu_action = Some(TabAction::DeleteRow {
                tab_id: tab_id.to_string(),
                ri,
            });
            ui.close_menu();
        }
        ui.label(
            egui::RichText::new(format!(
                "{} · {} {}",
                columns.get(ci).map(|s| s.as_str()).unwrap_or("?"),
                ui_kit::t!("Row", "行"),
                ri + 1
            ))
            .size(theme::fs_px(11.0))
            .color(p.muted),
        );
    });
}

/// 画状态徽章(语义色 16% 底 + 语义色文字),原型 status 列样式

/// 短状态值 → 徽章(仅 status/state/enabled/active/deleted 类列)

fn app_tabs_set_saving(app: &mut ShujingApp, tab_id: &str, saving: bool) {
    if let Some(t) = app.tabs.iter_mut().find(|t| t.id == tab_id) {
        if let crate::app::TabKind::Designer(d) = &mut t.kind {
            d.saving = saving;
            if saving {
                d.error = None;
                d.info = None;
            }
        }
    }
}

/// 确认后执行批量删行(DeleteRows/DeleteRow 确认弹窗的落地路径)。
/// gen = 打开确认弹窗时的数据代次:弹窗期间若有慢查询落地替换了行数据,行号已失效,拒绝执行
pub(crate) fn run_delete_rows(app: &mut ShujingApp, tab_id: &str, gen: u64, ris: &[usize]) {
    let Some(t) = app.table_tab_mut(tab_id) else {
        return;
    };
    if t.rows_gen != gen {
        app.toast_error(
            ui_kit::t!(
                "Data refreshed, please reselect the rows to delete",
                "数据已刷新,请重新选择要删除的行"
            )
            .to_string(),
        );
        return;
    }
    if t.pk_cols.is_empty() {
        app.toast_error(
            ui_kit::t!(
                "This table has no primary key, cannot delete rows",
                "该表没有主键,无法删除行"
            )
            .to_string(),
        );
        return;
    }
    // 删行会改行数:COUNT 缓存作废
    t.count_where = None;
    let pk_idxs: Vec<usize> = t
        .pk_cols
        .iter()
        .filter_map(|p| t.columns.iter().position(|c| c == p))
        .collect();
    if pk_idxs.len() != t.pk_cols.len() {
        app.toast_error(
            ui_kit::t!(
                "Primary key columns are missing from the current page, cannot delete rows",
                "当前页缺少完整主键列,无法删除行"
            )
            .to_string(),
        );
        return;
    }
    let mut deletes: Vec<Vec<(String, String)>> = Vec::new();
    let mut skipped = 0usize;
    for ri in ris {
        let Some(row) = t.rows.get(*ri) else { continue };
        // 主键用原始值快照:该行有未保存的主键编辑时,内存行已是新值,按新值删会静默 0 行
        let pk: Vec<(String, String)> = match t.orig_pks.get(ri) {
            Some(orig) => orig.clone(),
            None => pk_idxs
                .iter()
                .map(|&i| (t.columns[i].clone(), row[i].clone().unwrap_or_default()))
                .collect(),
        };
        if pk.iter().any(|(_, v)| v.is_empty()) {
            skipped += 1;
            continue;
        }
        deletes.push(pk);
    }
    if deletes.is_empty() {
        app.toast_error(
            ui_kit::t!(
                "Selected rows have no valid primary key, cannot delete",
                "选中行均无有效主键,无法删除"
            )
            .to_string(),
        );
        return;
    }
    let conn_id = t.conn_id.clone();
    let table = t.table.clone();
    let database = t.database.clone();
    t.loading = true;
    let tx = app.event_tx.clone();
    let service = app.service.clone();
    let tid = tab_id.to_string();
    net::spawn(async move {
        let result = service
            .apply_changes(&conn_id, &table, database.as_deref(), &[], &deletes, &[])
            .await;
        let _ = tx.send(BgEvent::ChangesSaved {
            tab_id: tid,
            result: result.map(|r| r.affected),
        });
    });
    if skipped > 0 {
        let msg = ui_kit::tf!("Skipped {skipped} rows (empty primary key)", "跳过 {skipped} 行(主键值为空)");
        app.toast_error(msg);
    }
}

pub(crate) fn execute_tab_action(app: &mut ShujingApp, ctx: &egui::Context, action: TabAction) {
    // 未保存修改防护:会重载数据的动作先拦截
    let tab_id_for_gate = match &action {
        TabAction::Reload { tab_id }
        | TabAction::SetPage { tab_id, .. }
        | TabAction::ApplyTableFilter { tab_id, .. }
        | TabAction::SetSort { tab_id, .. }
        | TabAction::ApplyConds { tab_id, .. }
        | TabAction::SetPageSize { tab_id, .. }
        | TabAction::ApplyFilterBar { tab_id }
        | TabAction::ClearFilterBar { tab_id } => Some(tab_id.clone()),
        _ => None,
    };
    if let Some(tid) = tab_id_for_gate {
        let dirty = app
            .table_tab(&tid)
            .map(|t| !t.changes.is_empty())
            .unwrap_or(false);
        if dirty && app.pending.is_none() && !app.dirty_override {
            app.pending = Some(crate::app::PendingAction::Proceed(Box::new(action)));
            return;
        }
    }
    match action {
        TabAction::Reload { tab_id } => {
            let is_struct = app
                .tabs
                .iter()
                .any(|t| t.id == tab_id && matches!(t.kind, TabKind::Structure(_)));
            if is_struct {
                app.load_structure(&tab_id);
            } else {
                // 显式刷新:COUNT 缓存一并作废(外部改的行数也借这次刷新回来)
                if let Some(t) = app.table_tab_mut(&tab_id) {
                    t.count_where = None;
                }
                app.load_rows(&tab_id);
            }
        }
        TabAction::SetPage { tab_id, page } => {
            if let Some(t) = app.table_tab_mut(&tab_id) {
                t.page = page;
            }
            app.load_rows(&tab_id);
        }
        TabAction::ApplyTableFilter { tab_id, filter } => {
            if let Some(t) = app.table_tab_mut(&tab_id) {
                t.active_filter = filter.clone();
                if filter.is_none() {
                    t.filter.clear();
                }
                t.page = 1;
            }
            app.load_rows(&tab_id);
        }
        TabAction::SetSort { tab_id, sort } => {
            if let Some(t) = app.table_tab_mut(&tab_id) {
                t.sort = sort;
                t.page = 1;
            }
            app.load_rows(&tab_id);
        }
        TabAction::ApplyConds {
            tab_id,
            conds,
            free_where,
        } => {
            let dialect = app
                .table_tab(&tab_id)
                .map(|t| crate::app::sql_dialect(&app.conns, &t.conn_id))
                .unwrap_or(shujing_core::edits::Dialect::Mysql);
            let built =
                crate::app::build_cond_where(&conds, &free_where, dialect);
            if let Some(t) = app.table_tab_mut(&tab_id) {
                t.filter_error = None;
                t.conds = conds;
                t.free_where = free_where;
                t.applied_where = built;
                t.page = 1;
            }
            app.load_rows(&tab_id);
        }
        TabAction::SetPageSize { tab_id, size } => {
            if let Some(t) = app.table_tab_mut(&tab_id) {
                t.page_size = size;
                t.page = 1;
            }
            app.load_rows(&tab_id);
        }
        TabAction::DiscardChanges { tab_id } => {
            if let Some(t) = app.table_tab_mut(&tab_id) {
                t.changes.clear();
                t.editing = None;
                t.selected = None;
            }
            app.load_rows(&tab_id);
        }
        TabAction::ExportCsv { tab_id } => {
            if let Some(t) = app.table_tab(&tab_id) {
                export_csv_bg(&t.columns, &t.rows, app.event_tx.clone());
            }
        }
        TabAction::ExportSql { tab_id } => {
            let Some(t) = app.table_tab(&tab_id) else {
                return;
            };
            let default_name = format!("{}_schema.sql", t.table);
            let Some(path) = rfd::FileDialog::new()
                .set_file_name(&default_name)
                .add_filter("SQL", &["sql"])
                .save_file()
            else {
                return;
            };
            let conn_id = t.conn_id.clone();
            let table = t.table.clone();
            let database = t.database.clone();
            let tx = app.event_tx.clone();
            let service = app.service.clone();
            net::spawn(async move {
                // 写盘走 tokio::fs:数百 MB 的 SQL 导出不再阻塞仅有的 async worker
                let result = match service
                    .export_table_sql(&conn_id, database, &table, true)
                    .await
                {
                    Ok((sql, _rows)) => tokio::fs::write(&path, sql)
                        .await
                        .map(|_| path.display().to_string())
                        .map_err(|e| {
                            ui_kit::tf!("Write failed: {e}", "写入失败: {e}")
                        }),
                    Err(e) => Err(e),
                };
                let _ = tx.send(BgEvent::ExportDone { result });
            });
        }
        TabAction::SaveChanges { tab_id } => {
            let Some(t) = app.table_tab(&tab_id) else {
                return;
            };
            if t.pk_cols.is_empty() {
                app.toast_error(
                    ui_kit::t!(
                        "This table has no primary key, cannot write back",
                        "该表没有主键,无法回写"
                    )
                    .to_string(),
                );
                return;
            }
            let pk_idxs: Vec<usize> = t
                .pk_cols
                .iter()
                .filter_map(|p| t.columns.iter().position(|c| c == p))
                .collect();
            if pk_idxs.len() != t.pk_cols.len() {
                app.toast_error(
                    ui_kit::t!(
                        "Primary key columns not in result set, cannot write back",
                        "主键列不在结果集中,无法回写"
                    )
                    .to_string(),
                );
                return;
            }
            // 按行合批:同一行的多列改动合并成一条 UPDATE;
            // 定位主键用 orig_pks 快照(编辑提交时内存行已被覆写,拿新值定位会静默 0 行或错行)
            let mut by_row: std::collections::BTreeMap<usize, Vec<(String, Option<String>)>> =
                Default::default();
            for (ri, col, val) in &t.changes {
                by_row
                    .entry(*ri)
                    .or_default()
                    .push((col.clone(), val.clone()));
            }
            let mut updates = Vec::new();
            let mut skipped_empty_pk = 0usize;
            for (ri, sets) in by_row {
                let Some(row) = t.rows.get(ri) else { continue };
                let pk: Vec<(String, String)> = match t.orig_pks.get(&ri) {
                    Some(orig) => orig.clone(),
                    None => pk_idxs
                        .iter()
                        .map(|&i| (t.columns[i].clone(), row[i].clone().unwrap_or_default()))
                        .collect(),
                };
                if pk.iter().any(|(_, v)| v.is_empty()) {
                    skipped_empty_pk += 1;
                    continue;
                }
                updates.push(shujing_core::edits::CellUpdate { pk, sets });
            }
            let conn_id = t.conn_id.clone();
            let table = t.table.clone();
            let database = t.database.clone();
            if skipped_empty_pk > 0 {
                let msg = ui_kit::tf!("Skipped {skipped_empty_pk} rows (empty primary key, cannot locate)", "跳过 {skipped_empty_pk} 行(主键值为空,无法定位)");
                app.toast_error(msg);
            }
            if updates.is_empty() {
                if skipped_empty_pk == 0 {
                    app.toast_error(
                        ui_kit::t!("No changes to save", "没有可保存的修改").to_string(),
                    );
                }
                return;
            }
            // 保存前 SQL 预览:展示将执行的语句,确认后才落库(一次性直通避免二次弹)
            if !app.skip_edit_preview {
                let conn_info = app.conns.iter().find(|c| c.id == conn_id).cloned();
                let stmts = conn_info.and_then(|ci| {
                    shujing_core::edits::build_change_stmts(
                        &ci,
                        &table,
                        database.as_deref(),
                        &updates,
                        &[],
                        &[],
                    )
                    .ok()
                });
                if let Some(stmts) = stmts {
                    let preview_msg = ui_kit::tf!("The following {} statements will be executed (single transaction, rollback on failure):", "将执行以下 {} 条语句(单事务,失败整体回滚):", stmts.len());
                    app.confirm = Some(crate::app::ConfirmState {
                        title: ui_kit::t!("SQL Preview Before Save", "保存前 SQL 预览").into(),
                        message: preview_msg,
                        expect: None,
                        input: String::new(),
                        conn_id: conn_id.clone(),
                        sql: String::new(),
                        database: database.clone(),
                        preview_sql: Some(stmts.join(";\n") + ";"),
                        action: Some(format!("save-changes:{tab_id}")),
                    });
                    return;
                }
            }
            app.skip_edit_preview = false;
            let tx = app.event_tx.clone();
            let service = app.service.clone();
            net::spawn(async move {
                let result = service
                    .apply_changes(&conn_id, &table, database.as_deref(), &updates, &[], &[])
                    .await;
                let _ = tx.send(BgEvent::ChangesSaved {
                    tab_id: tab_id.clone(),
                    result: result.map(|r| r.affected),
                });
            });
        }
        TabAction::PreviewParquet => app.preview_parquet_file(),
        TabAction::HashPickFile { tab_id } => app.toolbox_hash_pick(&tab_id),
        TabAction::HashFile { tab_id, path } => app.toolbox_hash_start(&tab_id, path),
        TabAction::HttpSend { tab_id } => app.toolbox_http_send(&tab_id),
        TabAction::RsaGenerate { tab_id, bits } => app.toolbox_rsa_generate(&tab_id, bits),
        TabAction::WsConnect { tab_id } => app.toolbox_ws_connect(&tab_id),
        TabAction::WsDisconnect { tab_id } => app.toolbox_ws_disconnect(&tab_id),
        TabAction::WsSend { tab_id } => app.toolbox_ws_send(&tab_id),
        TabAction::WsPing { tab_id } => app.toolbox_ws_ping(&tab_id),
        TabAction::QrSave { tab_id, fmt } => app.toolbox_qr_save(&tab_id, fmt),
        TabAction::ImgPickFile { tab_id } => app.toolbox_img_pick_file(&tab_id),
        TabAction::QrPickFile { tab_id } => app.toolbox_qr_pick_file(&tab_id),
        TabAction::QrDecodeFile { tab_id, path } => app.toolbox_qr_open_file(&tab_id, path),
        TabAction::ImgFile { tab_id, path } => app.toolbox_img_open_file(&tab_id, path),
        TabAction::ImgConvert { tab_id } => app.toolbox_img_convert(&tab_id),
        TabAction::ImgSave { tab_id } => app.toolbox_img_save(&tab_id),
        TabAction::OpenTransfer { conn_id, db, table } => {
            app.open_transfer(&conn_id, db.as_deref(), &table)
        }
        TabAction::RedisBatchDelete { tab_id } => app.open_redis_batch_delete(&tab_id),
        TabAction::OpenDataDiff { conn_id, db, table } => {
            app.open_data_diff(&conn_id, db.as_deref(), &table)
        }
        TabAction::MongoInsertDoc { tab_id } => app.open_mongo_insert(&tab_id),
        TabAction::MongoIndexes { tab_id } => app.open_mongo_indexes(&tab_id),
        TabAction::MongoImport { tab_id } => app.open_mongo_import(&tab_id),
        TabAction::MongoExportJson { tab_id } => app.mongo_export_json(&tab_id),
        TabAction::PluginRun { tab_id } => app.open_plugin_run(&tab_id),
        TabAction::OpenQueryHistory { tab_id } => app.open_query_history(&tab_id),
        TabAction::RedisStreamAdd { tab_id, key } => app.redis_stream_add(&tab_id, &key),
        TabAction::RedisStreamGroups { tab_id, key } => app.redis_stream_groups(&tab_id, &key),
        TabAction::OpenSessions { conn_id } => app.open_sessions(&conn_id),
        TabAction::SessionsRefresh { tab_id } => app.open_sessions_refresh(&tab_id),
        TabAction::SessionKill {
            tab_id,
            sid,
            query_only,
        } => app.session_kill(&tab_id, &sid, query_only),
        TabAction::OpenRedisInfo { conn_id } => app.open_redis_info(&conn_id),
        TabAction::OpenKvConsole { conn_id } => app.open_kv(&conn_id),
        TabAction::KvLoad { tab_id } => app.kv_load(&tab_id),
        TabAction::KvSave {
            tab_id,
            key,
            value,
        } => app.kv_save(&tab_id, &key, &value),
        TabAction::KvDelete { tab_id, key } => app.kv_delete(&tab_id, &key),
        TabAction::OpenMqttConsole { conn_id } => app.open_mqtt(&conn_id),
        TabAction::MqttBrowse { tab_id } => app.mqtt_browse(&tab_id),
        TabAction::MqttPublish {
            tab_id,
            topic,
            retain,
        } => app.mqtt_publish(&tab_id, &topic, retain),
        TabAction::OpenRabbitConsole { conn_id } => app.open_rabbit(&conn_id),
        TabAction::RabbitLoadQueues { tab_id } => app.rabbit_load_queues(&tab_id),
        TabAction::RabbitGetMsgs {
            tab_id,
            vhost,
            queue,
        } => app.rabbit_fetch_msgs(&tab_id, &vhost, &queue),
        TabAction::RabbitSend { tab_id, queue } => app.rabbit_send(&tab_id, &queue),
        TabAction::RabbitPurge { tab_id, queue } => app.rabbit_purge(&tab_id, &queue),
        TabAction::KafkaLoadMsgs { tab_id } => app.kafka_load_msgs(&tab_id),
        TabAction::KafkaSend {
            tab_id,
            topic: _,
        } => app.kafka_send(&tab_id),
        TabAction::KafkaLoadGroups { tab_id } => app.kafka_load_groups(&tab_id),
        TabAction::KafkaCreateTopic {
            tab_id,
            name,
            parts,
            repl,
        } => app.kafka_create_topic_commit(&tab_id, &name, &parts, &repl),
        TabAction::KafkaDeleteTopic { tab_id } => app.kafka_delete_topic_commit(&tab_id),
        TabAction::MongoEditDoc { tab_id } => app.open_mongo_edit(&tab_id),
        TabAction::MongoDeleteDoc { tab_id } => {
            // 删除需确认:复用 ConfirmState(action mongo-del),expect=文档 _id
            let Some(t) = app.table_tab(&tab_id) else {
                return;
            };
            let Some((ri, _)) = t.selected else {
                app.toast_error(
                    ui_kit::t!("Select a document row first", "先点选一行文档").to_string(),
                );
                return;
            };
            let Some(id_col) = t.columns.iter().position(|c| c == "_id") else {
                app.toast_error(
                    ui_kit::t!("Result set has no _id column", "结果集中没有 _id 列").to_string(),
                );
                return;
            };
            let Some(id) = t
                .rows
                .get(ri)
                .and_then(|r| r.get(id_col))
                .cloned()
                .flatten()
            else {
                app.toast_error(ui_kit::t!("This row's _id is empty", "该行 _id 为空").to_string());
                return;
            };
            let del_msg = ui_kit::tf!("Confirm deleting document _id={id}? Type the _id to confirm:", "确认删除 _id={id} 的文档?输入 _id 以确认:");
            app.confirm = Some(crate::app::ConfirmState {
                title: ui_kit::t!("Delete Mongo Document", "删除 Mongo 文档").into(),
                message: del_msg,
                expect: Some(id.clone()),
                input: String::new(),
                conn_id: String::new(),
                sql: String::new(),
                database: None,
                preview_sql: None,
                action: Some(format!("mongo-del:{}|{}", tab_id, id)),
            });
        }
        TabAction::OpenAiAssist { tab_id, mode } => app.open_ai_assist(&tab_id, mode),
        TabAction::OpenSchemaDiff { conn_id, db, table } => {
            app.open_schema_diff(&conn_id, db.as_deref(), &table)
        }
        TabAction::OpenDesigner {
            conn_id,
            table,
            database,
        } => {
            app.open_designer(&conn_id, Some(&table), database);
        }
        TabAction::OpenStructure {
            conn_id,
            table,
            database,
        } => {
            app.open_structure(&conn_id, &table, database);
        }
        TabAction::RedisScan { tab_id, reset } => app.redis_scan(&tab_id, reset),
        TabAction::RedisScanPattern {
            tab_id,
            pattern,
            reset,
        } => {
            if let Some(rt) = app.redis_tab_mut(&tab_id) {
                rt.pattern = pattern;
            }
            app.redis_scan(&tab_id, reset);
        }
        TabAction::RedisSelectKey { tab_id, key } => app.redis_fetch_detail(&tab_id, &key),
        TabAction::RedisSetTtl {
            tab_id,
            key,
            seconds,
        } => {
            let conn = redis_conn_of(app, &tab_id);
            let db = redis_db_of(app, &tab_id);
            if let Some((conn_id, service, tx)) = conn {
                let tid = tab_id.clone();
                app.tabs_mark_redis_op(&tab_id);
                net::spawn(async move {
                    let result = service.redis_set_ttl(&conn_id, db, &key, seconds).await;
                    let _ = tx.send(BgEvent::RedisOpDone {
                        tab_id: tid,
                        op: RedisOp::Refresh { key },
                        result,
                    });
                });
            }
        }
        TabAction::RedisSetString { tab_id, key, value } => {
            let conn = redis_conn_of(app, &tab_id);
            let db = redis_db_of(app, &tab_id);
            if let Some((conn_id, service, tx)) = conn {
                let tid = tab_id.clone();
                app.tabs_mark_redis_op(&tab_id);
                net::spawn(async move {
                    let result = service.redis_set(&conn_id, db, &key, &value).await;
                    let _ = tx.send(BgEvent::RedisOpDone {
                        tab_id: tid,
                        op: RedisOp::Refresh { key },
                        result,
                    });
                });
            }
        }
        TabAction::RedisOp { tab_id, op } => {
            let conn = redis_conn_of(app, &tab_id);
            let db = redis_db_of(app, &tab_id);
            if let Some((conn_id, service, tx)) = conn {
                match op {
                    RedisOp::Del { key } => {
                        let tid = tab_id.clone();
                        app.tabs_mark_redis_op(&tab_id);
                        net::spawn(async move {
                            let result = service.redis_del(&conn_id, db, &key).await;
                            let _ = tx.send(BgEvent::RedisOpDone {
                                tab_id: tid,
                                op: RedisOp::Del { key },
                                result: result.map(|_| ()),
                            });
                        });
                    }
                    RedisOp::Rename { from, to } => {
                        let tid = tab_id.clone();
                        app.tabs_mark_redis_op(&tab_id);
                        net::spawn(async move {
                            let result = service.redis_rename(&conn_id, db, &from, &to).await;
                            let _ = tx.send(BgEvent::RedisOpDone {
                                tab_id: tid,
                                op: RedisOp::Rename { from, to },
                                result,
                            });
                        });
                    }
                    other => {
                        // Refresh/NewKey 由对应动作自己发事件,这里不需网络
                        let _ = other;
                    }
                }
            }
        }
        TabAction::RedisMemberOp {
            tab_id,
            key,
            key_type,
            op,
            member,
            extra,
        } => {
            let conn = redis_conn_of(app, &tab_id);
            let db = redis_db_of(app, &tab_id);
            if let Some((conn_id, service, tx)) = conn {
                let tid = tab_id.clone();
                app.tabs_mark_redis_op(&tab_id);
                net::spawn(async move {
                    let result = service
                        .redis_member_op(&conn_id, db, &key, &key_type, &op, &member, &extra)
                        .await;
                    let _ = tx.send(BgEvent::RedisOpDone {
                        tab_id: tid,
                        op: RedisOp::Refresh { key },
                        result,
                    });
                });
            }
        }
        TabAction::RedisNewKey {
            tab_id,
            key,
            key_type,
            text,
            pairs,
        } => {
            let conn = redis_conn_of(app, &tab_id);
            let db = redis_db_of(app, &tab_id);
            if let Some((conn_id, service, tx)) = conn {
                let tid = tab_id.clone();
                app.tabs_mark_redis_op(&tab_id);
                net::spawn(async move {
                    let result = service
                        .redis_new_key(&conn_id, db, &key, &key_type, &text, &pairs)
                        .await;
                    let _ = tx.send(BgEvent::RedisOpDone {
                        tab_id: tid,
                        op: RedisOp::NewKey { key },
                        result,
                    });
                });
            }
        }
        TabAction::RedisAnalyze { tab_id } => {
            let Some(tab) = app.tabs.iter().find(|t| t.id == tab_id) else {
                return;
            };
            let crate::app::TabKind::Redis(rt) = &tab.kind else {
                return;
            };
            let Some(a) = rt.analyze.as_ref() else {
                return;
            };
            let (mode, sample) = (if a.mode == 1 { "hot" } else { "big" }, a.sample);
            let conn_id = rt.conn_id.clone();
            let db = rt.db;
            let tid = tab_id.clone();
            let tx = app.event_tx.clone();
            let service = app.service.clone();
            net::spawn(async move {
                let result = service.redis_analyze(&conn_id, db, sample, mode).await;
                let _ = tx.send(BgEvent::RedisAnalyzeDone {
                    tab_id: tid,
                    result,
                });
            });
        }
        TabAction::ReloadDesigner { tab_id } => app.load_designer_structure(&tab_id),
        TabAction::AcLoadColumns { tab_id, table } => {
            // 补全列名懒加载:按查询页所在连接+库拉一次结构,缓存进 ac_columns
            let Some(tab) = app.tabs.iter().find(|t| t.id == tab_id) else {
                return;
            };
            let crate::app::TabKind::Query(q) = &tab.kind else {
                return;
            };
            let conn_id = q.conn_id.clone();
            let db = q
                .database
                .clone()
                .or_else(|| app.trees.get(&conn_id).and_then(|t| t.expanded_db.clone()));
            let key = format!("{conn_id}|{}|{table}", db.clone().unwrap_or_default());
            if app.ac_columns.contains_key(&key) {
                return;
            }
            // 占位防重复拉取
            app.ac_columns.insert(key.clone(), vec![]);
            app.ac_rev += 1;
            let tx = app.event_tx.clone();
            let service = app.service.clone();
            net::spawn(async move {
                let cols = service
                    .get_table_structure(&conn_id, &table, db)
                    .await
                    .map(|st| st.columns.into_iter().map(|c| c.name).collect())
                    .unwrap_or_default();
                let _ = tx.send(BgEvent::AcColumnsDone { key, cols });
            });
        }
        TabAction::SaveDesigner { tab_id } => {
            let Some(tab) = app.tabs.iter().find(|t| t.id == tab_id) else {
                return;
            };
            let crate::app::TabKind::Designer(d) = &tab.kind else {
                return;
            };
            // 校验(与 dbclient saveDesigner 一致)
            let err = if d.table_name.trim().is_empty() {
                Some(ui_kit::t!("Table name is required", "请填写表名"))
            } else if d.columns.is_empty() {
                Some(ui_kit::t!(
                    "At least one column is required",
                    "至少需要一个字段"
                ))
            } else if d.columns.iter().any(|c| c.name.trim().is_empty()) {
                Some(ui_kit::t!("Some columns are unnamed", "存在未命名字段"))
            } else {
                None
            };
            if let Some(e) = err {
                let tid = tab_id.clone();
                if let Some(t) = app.tabs.iter_mut().find(|t| t.id == tid) {
                    if let crate::app::TabKind::Designer(d) = &mut t.kind {
                        d.error = Some(e.to_string());
                        d.info = None;
                    }
                }
                return;
            }
            let Some(conn) = app.conns.iter().find(|c| c.id == d.conn_id) else {
                return;
            };
            let db_type = conn.db_type;
            let out = shujing_core::designer::designer_sql(
                db_type,
                d.is_create(),
                &d.table_name,
                &d.columns,
                &d.baseline,
            );
            let mut stmts: Vec<String> = Vec::new();
            if let Some(create) = &out.create {
                stmts.push(create.clone());
            }
            stmts.extend(out.alters.iter().cloned());
            let warnings = out.warnings.clone();
            let info = if d.is_create() {
                ui_kit::tf!("Table {} created", "表 {} 创建成功", d.table_name)
            } else {
                ui_kit::tf!("Executed {} ALTER statements", "已执行 {} 条 ALTER 语句", stmts.len())
            };
            if stmts.is_empty() {
                let tid = tab_id.clone();
                if let Some(t) = app.tabs.iter_mut().find(|t| t.id == tid) {
                    if let crate::app::TabKind::Designer(d) = &mut t.kind {
                        d.info = Some(if warnings.is_empty() {
                            ui_kit::t!("No changes to save", "没有可保存的变更").to_string()
                        } else {
                            warnings.join(";")
                        });
                    }
                }
                return;
            }
            let conn_id = d.conn_id.clone();
            // 保存必须带库:多库连接下 CREATE/ALTER 落到标签页所在库
            let database = d.database.clone();
            let tid = tab_id.clone();
            let tx = app.event_tx.clone();
            let service = app.service.clone();
            app_tabs_set_saving(app, &tab_id, true);
            net::spawn(async move {
                let mut exec_result: Result<(), String> = Ok(());
                for stmt in &stmts {
                    let rs = service
                        .run_sql_db(&conn_id, stmt.clone(), Some(1), database.as_deref())
                        .await;
                    if let Err(e) = rs {
                        exec_result = Err(e);
                        break;
                    }
                }
                let _ = tx.send(BgEvent::DesignerSaved {
                    tab_id: tid,
                    result: exec_result.map(|_| info),
                    warnings,
                });
            });
        }
        TabAction::RunQuery { tab_id } => app.run_query(&tab_id),
        TabAction::RunRedisCmd { tab_id } => app.run_redis_cmd(&tab_id),
        TabAction::ApplyFilterBar { tab_id } => app.apply_filter_bar(&tab_id),
        TabAction::Toast { msg } => app.toast_error(msg),
        TabAction::CopyToClipboard { text, toast } => {
            ctx.copy_text(text);
            app.toast_error(toast);
        }
        TabAction::ReloadDdl { tab_id } => app.load_ddl(&tab_id),
        TabAction::ClearFilterBar { tab_id } => app.clear_filter_bar(&tab_id),
        TabAction::SaveQueryChanges { tab_id } => {
            let Some(tab) = app.tabs.iter().find(|t| t.id == tab_id) else {
                return;
            };
            let crate::app::TabKind::Query(q) = &tab.kind else {
                return;
            };
            let Some(table) = q.result_table.clone() else {
                return;
            };
            let database = q.result_db.clone();
            if q.q_changes_set != q.active_set {
                app.toast_error(
                    ui_kit::t!(
                        "Unsaved changes belong to another result set, switch back before saving",
                        "未保存修改属于其他结果集,请切回后再保存"
                    )
                    .to_string(),
                );
                return;
            }
            let Some(r) = q.results.get(q.active_set) else {
                return;
            };
            let pk_cols = q.result_pk.clone();
            if pk_cols.is_empty() {
                app.toast_error(
                    ui_kit::t!(
                        "This table has no primary key, cannot write back",
                        "该表没有主键,无法回写"
                    )
                    .to_string(),
                );
                return;
            }
            let pk_idxs: Vec<usize> = pk_cols
                .iter()
                .filter_map(|p| r.columns.iter().position(|c| c == p))
                .collect();
            if pk_idxs.len() != pk_cols.len() {
                app.toast_error(
                    ui_kit::t!(
                        "Result set does not contain all primary key columns, cannot write back",
                        "结果集未包含全部主键列,无法回写"
                    )
                    .to_string(),
                );
                return;
            }
            // 按行合批:查询页 rows 不被覆写,pk 恒为旧值;
            // 不合批时"先改主键再改同行他列"的第二条 UPDATE 会静默 0 行
            let mut by_row: std::collections::BTreeMap<usize, Vec<(String, Option<String>)>> =
                Default::default();
            for (ri, col, val) in &q.q_changes {
                by_row
                    .entry(*ri)
                    .or_default()
                    .push((col.clone(), val.clone()));
            }
            let mut updates = Vec::new();
            for (ri, sets) in by_row {
                if ri >= r.rows.len() { continue; }
                let pk: Vec<(String, String)> = pk_idxs
                    .iter()
                    .map(|&i| (r.columns[i].clone(), r.rows.cell(ri, i).unwrap_or_default().to_string()))
                    .collect();
                if pk.iter().any(|(_, v)| v.is_empty()) {
                    continue;
                }
                updates.push(shujing_core::edits::CellUpdate { pk, sets });
            }
            if updates.is_empty() {
                app.toast_error(ui_kit::t!("No changes to save", "没有可保存的修改").to_string());
                return;
            }
            // 回写必须走产生该结果集的连接(执行时快照),不能读工具栏当前连接
            let conn_id = q
                .result_conn_id
                .clone()
                .unwrap_or_else(|| q.conn_id.clone());
            let tx = app.event_tx.clone();
            let service = app.service.clone();
            let tid = tab_id.clone();
            net::spawn(async move {
                let result = service
                    .apply_changes(&conn_id, &table, database.as_deref(), &updates, &[], &[])
                    .await;
                let _ = tx.send(BgEvent::ChangesSaved {
                    tab_id: tid,
                    result: result.map(|r| r.affected),
                });
            });
        }
        TabAction::ExplainQuery { tab_id } => app.run_explain(&tab_id),
        TabAction::SnippetSave { sql } => app.snippet_save(sql),
        TabAction::SnippetDelete { idx } => app.snippet_delete(idx),
        TabAction::RunQuerySql { tab_id, sql } => app.run_query_sql(&tab_id, sql),
        TabAction::CancelQuery { tab_id } => {
            let Some(tab) = app.tabs.iter().find(|t| t.id == tab_id) else {
                return;
            };
            let crate::app::TabKind::Query(q) = &tab.kind else {
                return;
            };
            let conn_id = q.conn_id.clone();
            let service = app.service.clone();
            net::spawn(async move {
                let _ = service.cancel_query(&conn_id).await;
            });
        }
        TabAction::OptimizeQuery { tab_id } => app.run_optimize(&tab_id),
        TabAction::ErOpenTable {
            conn_id,
            table,
            database,
        } => {
            let db =
                database.or_else(|| app.trees.get(&conn_id).and_then(|t| t.expanded_db.clone()));
            app.open_table(&conn_id, &table, db);
        }
        TabAction::ExportXlsx {
            suggest,
            columns,
            rows,
        } => {
            let Some(path) = rfd::FileDialog::new()
                .set_file_name(&suggest)
                .add_filter("Excel", &["xlsx"])
                .save_file()
            else {
                return;
            };
            let path = path.display().to_string();
            let tx = app.event_tx.clone();
            net::spawn(async move {
                let result =
                    shujing_core::excel::export_xlsx(&columns, &rows, &path).map(|_| path.clone());
                let _ = tx.send(BgEvent::ExportDone { result });
            });
        }
        TabAction::ExportParquet {
            suggest,
            columns,
            rows,
        } => {
            let Some(path) = rfd::FileDialog::new()
                .set_file_name(&suggest)
                .add_filter("Parquet", &["parquet"])
                .save_file()
            else {
                return;
            };
            let path = path.display().to_string();
            let tx = app.event_tx.clone();
            net::spawn(async move {
                let result = shujing_core::parquet_preview::export_parquet(
                    &columns,
                    &rows,
                    std::path::Path::new(&path),
                )
                .map(|n| format!("{path} · {n} rows"));
                let _ = tx.send(BgEvent::ExportDone { result });
            });
        }
        TabAction::SaveResultAsTableOpen { tab_id } => {
            app.save_result_modal = Some((tab_id, String::new()));
        }
        TabAction::SaveResultAsTableCommit { tab_id, name } => {
            app.save_result_as_table_commit(&tab_id, &name);
        }
        TabAction::ExportQueryJson { tab_id } => {
            let Some(tab) = app.tabs.iter().find(|t| t.id == tab_id) else {
                return;
            };
            let crate::app::TabKind::Query(q) = &tab.kind else {
                return;
            };
            let Some(r) = q.results.get(q.active_set) else {
                return;
            };
            if r.columns.is_empty() {
                return;
            }
            let default_name = format!("query-results-{}.json", q.active_set + 1);
            export_json_bg(&r.columns, &r.rows, &default_name, app.event_tx.clone());
        }
        TabAction::ExportQueryCsv { tab_id } => {
            let Some(tab) = app.tabs.iter().find(|t| t.id == tab_id) else {
                return;
            };
            let crate::app::TabKind::Query(q) = &tab.kind else {
                return;
            };
            let Some(r) = q.results.get(q.active_set) else {
                return;
            };
            if r.columns.is_empty() {
                return;
            }
            export_csv_bg(&r.columns, &r.rows, app.event_tx.clone());
        }
        TabAction::RedisLoadMore { tab_id, key } => app.redis_fetch_detail_more(&tab_id, &key),
        TabAction::DeleteRows { tab_id, ris } => {
            // 删除直接写库且不可撤销:先确认(菜单文案的"…"暗示有确认)
            let Some(t) = app.table_tab_mut(&tab_id) else {
                return;
            };
            let n = ris.len();
            let del_msg = ui_kit::tf!("Confirm deleting the selected {n} rows? DELETE will be executed directly on the database, this cannot be undone.", "确认删除选中的 {n} 行?将直接对数据库执行 DELETE,不可撤销。");
            app.confirm = Some(crate::app::ConfirmState {
                title: ui_kit::t!("Delete Selected Rows", "删除选中行").into(),
                message: del_msg,
                expect: None,
                input: String::new(),
                conn_id: String::new(),
                sql: String::new(),
                database: None,
                preview_sql: None,
                action: Some(format!(
                    "delete-rows:{}:{}:{}",
                    tab_id,
                    t.rows_gen,
                    ris.iter()
                        .map(|r| r.to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                )),
            });
        }
        TabAction::DeleteRow { tab_id, ri } => {
            let Some(t) = app.table_tab_mut(&tab_id) else {
                return;
            };
            let del_msg = ui_kit::tf!("Confirm deleting row {}? DELETE will be executed directly on the database, this cannot be undone.", "确认删除第 {} 行?将直接对数据库执行 DELETE,不可撤销。", ri + 1);
            app.confirm = Some(crate::app::ConfirmState {
                title: ui_kit::t!("Delete Row", "删除行").into(),
                message: del_msg,
                expect: None,
                input: String::new(),
                conn_id: String::new(),
                sql: String::new(),
                database: None,
                preview_sql: None,
                action: Some(format!("delete-rows:{}:{}:{}", tab_id, t.rows_gen, ri)),
            });
        }
        TabAction::InsertRow { tab_id, values } => {
            if values.is_empty() {
                app.toast_error(
                    ui_kit::t!("Please fill in at least one field", "请至少填写一个字段")
                        .to_string(),
                );
                return;
            }
            // 插行会改行数:COUNT 缓存作废
            if let Some(t) = app.table_tab_mut(&tab_id) {
                t.count_where = None;
            }
            let Some(t) = app.table_tab(&tab_id) else {
                return;
            };
            let conn_id = t.conn_id.clone();
            let table = t.table.clone();
            let database = t.database.clone();
            let tx = app.event_tx.clone();
            let service = app.service.clone();
            net::spawn(async move {
                let result = service
                    .apply_changes(&conn_id, &table, database.as_deref(), &[], &[], &[values])
                    .await;
                let _ = tx.send(BgEvent::ChangesSaved {
                    tab_id: tab_id.clone(),
                    result: result.map(|r| r.affected),
                });
            });
        }
    }
}

/// 导出任意结果集为 CSV,返回目标路径或错误
/// 导出函数接受 RowAccess(查询页 RowStore / 表页 Vec 通吃):
/// 大结果集直接从扁平池逐格读,不再 to_vecs 复制一份(5 万行会瞬时多出 ~57MB)
pub fn export_rows_csv<R: RowAccess + ?Sized>(
    columns: &[String],
    rows: &R,
) -> Result<String, String> {
    let path = std::env::temp_dir().join(format!(
        "shujing_export_{}.csv",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    export_rows_csv_to(columns, rows, &path)
}

/// 写到指定路径(导出对话框选的目标)
pub fn export_rows_csv_to<R: RowAccess + ?Sized>(
    columns: &[String],
    rows: &R,
    path: &std::path::Path,
) -> Result<String, String> {
    let mut out = String::from("\u{FEFF}");
    out.push_str(&columns.join(","));
    out.push('\n');
    for r in 0..rows.row_count() {
        let cells: Vec<String> = (0..columns.len())
            .map(|i| {
                let s = rows.cell_str(r, i).unwrap_or("");
                if s.contains([',', '"', '\n']) {
                    format!("\"{}\"", s.replace('"', "\"\""))
                } else {
                    s.to_string()
                }
            })
            .collect();
        out.push_str(&cells.join(","));
        out.push('\n');
    }
    std::fs::write(path, out).map_err(|e| {
        ui_kit::tf!("Export failed: {e}", "导出失败: {e}")
    })?;
    Ok(path.display().to_string())
}

/// 后台导出公共尾:拼串+写盘+回报事件全在后台线程。UI 线程只付一次
/// RowStore 克隆过桥(memcpy,几 ms)——此前 MB 级 JSON/CSV 的格式化与
/// 写盘都在 UI 线程,大结果导出时整帧卡住
pub fn export_bg_write<R: RowAccess + Clone + Send + 'static>(
    columns: Vec<String>,
    rows: R,
    path: std::path::PathBuf,
    as_json: bool,
    tx: std::sync::mpsc::Sender<BgEvent>,
) {
    crate::net::spawn(async move {
        let result = if as_json {
            let json = export_rows_json(&columns, &rows);
            std::fs::write(&path, json)
                .map(|_| path.display().to_string())
                .map_err(|e| ui_kit::tf!("Export failed: {e}", "导出失败: {e}"))
        } else {
            export_rows_csv_to(&columns, &rows, &path)
        };
        let _ = tx.send(BgEvent::ExportDone { result });
    });
}

/// 带保存对话框的后台 CSV 导出:对话框必须在 UI 线程弹,拿到路径后
/// 数据克隆过桥、拼串写盘全部后台。返回 false = 用户取消(不提示)
pub fn export_csv_bg<R: RowAccess + Clone + Send + 'static>(
    columns: &[String],
    rows: &R,
    tx: std::sync::mpsc::Sender<BgEvent>,
) -> bool {
    let Some(path) = rfd::FileDialog::new()
        .set_file_name("export.csv")
        .add_filter("CSV", &["csv"])
        .save_file()
    else {
        return false;
    };
    export_bg_write(columns.to_vec(), rows.clone(), path, false, tx);
    true
}

/// 带保存对话框的后台 JSON 导出(查询结果集用,文件名带结果集序号)
pub fn export_json_bg<R: RowAccess + Clone + Send + 'static>(
    columns: &[String],
    rows: &R,
    default_name: &str,
    tx: std::sync::mpsc::Sender<BgEvent>,
) -> bool {
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(default_name)
        .add_filter("JSON", &["json"])
        .save_file()
    else {
        return false;
    };
    export_bg_write(columns.to_vec(), rows.clone(), path, true, tx);
    true
}

// ---------------------------------------------------------------- 连接弹窗

pub fn draw_conn_modal(ctx: &egui::Context, m: &mut ConnModal) -> Option<ConnAction> {
    let mut action = None;
    let p = theme::c();
    let mut cancel = false;
    let mut test = false;
    let mut save = false;

    let modal = egui::Modal::new(egui::Id::new("conn-modal"))
        .frame(theme::modal_frame())
        .backdrop_color(p.overlay)
        .show(ctx, |ui| {
            ui.set_width(600.0);
            theme::modal_title(ui, ui_kit::t!("Connection Settings", "连接配置"));
            // 分区 tab(DBX 式):连接信息 / SSH 隧道 / 高级;本地文件库没有隧道
            let sqlite = matches!(
                m.db_type,
                shujing_core::DbType::Sqlite | shujing_core::DbType::DuckDB
            );
            let mut tabs: Vec<&str> = vec![ui_kit::t!("Connection", "连接信息")];
            if !sqlite {
                tabs.push(ui_kit::t!("SSH Tunnel", "SSH 隧道"));
            }
            tabs.push(ui_kit::t!("Advanced", "高级"));
            let tab_adv = tabs.len() - 1;
            let mut tab = (m.tab as usize).min(tab_adv);
            m.tab = theme::form_tabs(ui, &tabs, &mut tab) as u8;
            ui.add_space(14.0);
            // 表单体可滚动:小屏视口下不被裁
            theme::modal_scroll_style(ui);
            egui::ScrollArea::vertical()
                .id_salt("conn-modal-scroll")
                .auto_shrink([false, true])
                .max_height((ui.ctx().screen_rect().height() - 250.0).max(300.0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 14.0;
                    if tab == tab_adv {
                        conn_form_advanced(ui, m);
                    } else if tab == 1 && !sqlite {
                        conn_form_ssh(ui, m);
                    } else {
                        conn_form_basic(ui, m);
                    }
                });

            theme::modal_footer_lr(
                ui,
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if theme::button(
                        ui,
                        ui_kit::t!("Test Connection", "测试连接"),
                        theme::BtnKind::Secondary,
                    )
                    .clicked()
                    {
                        test = true;
                    }
                    // 结果恒占固定槽位:弹窗居中锚定,内容高度随异步结果突变会让
                    // 整个表单上下平移(重居中),按压中的点击落空
                    let (slot, _) = ui.allocate_exact_size(egui::vec2(240.0, 16.0), Sense::hover());
                    if m.testing {
                        let rect = egui::Rect::from_center_size(
                            slot.left_top() + egui::vec2(10.0, slot.height() / 2.0),
                            egui::vec2(12.0, 12.0),
                        );
                        egui::Spinner::new()
                            .size(theme::fs_px(12.0))
                            .color(p.muted)
                            .paint_at(ui, rect);
                    } else if let Some((txt, color)) = m.test_result.as_ref().map(|r| match r {
                        Ok(msg) => (icons::clip(msg, 40), p.green),
                        Err(e) => (icons::clip(e, 40), p.red),
                    }) {
                        ui.painter().text(
                            slot.left_top() + egui::vec2(4.0, slot.height() / 2.0),
                            egui::Align2::LEFT_CENTER,
                            txt,
                            egui::FontId::proportional(theme::fs_px(11.5)),
                            color,
                        );
                    }
                },
                |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if theme::button(ui, ui_kit::t!("Save", "保存"), theme::BtnKind::Primary)
                        .clicked()
                    {
                        save = true;
                    }
                    if theme::button(ui, ui_kit::t!("Cancel", "取消"), theme::BtnKind::Secondary)
                        .clicked()
                    {
                        cancel = true;
                    }
                },
            );
        });

    if test {
        action = Some(ConnAction::Test(app_conn_from_modal(m)));
    } else if save {
        action = Some(ConnAction::Save(app_conn_from_modal(m)));
    } else if cancel || modal.should_close() {
        action = Some(ConnAction::Cancel);
    }
    action
}

/// 数据库类型选项(标签即下拉的值;顺序 = 选中 likelihood)
const DB_TYPE_OPTS: &[(shujing_core::DbType, &str)] = &[
    (shujing_core::DbType::MySql, "MySQL"),
    (shujing_core::DbType::Sqlite, "SQLite"),
    (shujing_core::DbType::DuckDB, "DuckDB"),
    (shujing_core::DbType::Postgres, "PostgreSQL"),
    (shujing_core::DbType::Redis, "Redis"),
    (shujing_core::DbType::Mongo, "MongoDB"),
    (shujing_core::DbType::Mssql, "SQL Server"),
    (shujing_core::DbType::ClickHouse, "ClickHouse"),
    (shujing_core::DbType::Kafka, "Kafka"),
    (shujing_core::DbType::Rabbit, "RabbitMQ"),
    (shujing_core::DbType::Mqtt, "MQTT"),
    (shujing_core::DbType::Nacos, "Nacos"),
    (shujing_core::DbType::Consul, "Consul"),
    (shujing_core::DbType::Etcd, "etcd"),
    (shujing_core::DbType::Plugin, "Plugin"),
];

pub(crate) fn db_type_label(t: shujing_core::DbType) -> &'static str {
    DB_TYPE_OPTS
        .iter()
        .find(|(x, _)| *x == t)
        .map(|(_, l)| *l)
        .unwrap_or("MySQL")
}

/// 切换数据库类型后的联动:端口为空或仍是任一已知类型的默认值时跟随新默认
/// (只认 3306/5432/6379 的话,从 Kafka 9092 切 SQL Server 1433 不跟随);
/// Redis 不需要用户名,库名默认 0
fn on_db_type_change(m: &mut ConnModal) {
    let dp = default_port(m.db_type);
    if !dp.is_empty() && (m.port.is_empty() || ALL_DEFAULT_PORTS.contains(&m.port.as_str())) {
        m.port = dp.to_string();
    }
    if m.db_type == shujing_core::DbType::Redis {
        m.user.clear();
        m.database = "0".to_string();
    }
}

/// 连接信息:名称 / 类型 / 主机端口 / 认证(或 SQLite 文件路径)
fn conn_form_basic(ui: &mut egui::Ui, m: &mut ConnModal) {
    let p = theme::c();
    theme::form_row(ui, ui_kit::t!("Name", "名称"), |ui| {
        theme::field_hint(
            ui,
            "conn-name",
            &mut m.name,
            ui.available_width(),
            false,
            ui_kit::t!("Optional; generated from type and host", "可选;留空按 类型和主机 生成"),
        )
    });
    theme::form_row(ui, ui_kit::t!("Type", "类型"), |ui| {
        let opts: Vec<(String, String)> = DB_TYPE_OPTS
            .iter()
            .map(|(_, l)| (l.to_string(), l.to_string()))
            .collect();
        if let Some(picked) =
            theme::select(ui, "conn-dbtype", db_type_label(m.db_type), &opts, ui.available_width())
        {
            if let Some((t, _)) = DB_TYPE_OPTS.iter().find(|(_, l)| *l == picked) {
                if m.db_type != *t {
                    m.db_type = *t;
                    on_db_type_change(m);
                }
            }
        }
        // 兼容库提示(协议兼容的国产/分布式库直接用同协议类型连)
        let compat: &str = match m.db_type {
            shujing_core::DbType::MySql => ui_kit::t!(
                "Also connects MariaDB / TiDB / OceanBase / Doris / StarRocks",
                "兼容 MariaDB / TiDB / OceanBase / Doris / StarRocks"
            ),
            shujing_core::DbType::Postgres => ui_kit::t!(
                "Also connects KingbaseES / openGauss / GaussDB / CockroachDB",
                "兼容 KingbaseES / openGauss / GaussDB / CockroachDB"
            ),
            _ => "",
        };
        if !compat.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(compat).size(theme::fs_px(11.0)).color(p.muted));
        }
    });

    if matches!(
        m.db_type,
        shujing_core::DbType::Sqlite | shujing_core::DbType::DuckDB
    ) {
        let is_duck = m.db_type == shujing_core::DbType::DuckDB;
        theme::form_row(ui, ui_kit::t!("File Path", "文件路径"), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if theme::button(ui, ui_kit::t!("Browse…", "浏览…"), theme::BtnKind::Secondary)
                    .clicked()
                {
                    let picked = if is_duck {
                        rfd::FileDialog::new()
                            .add_filter("DuckDB", &["duckdb", "db"])
                            .pick_file()
                    } else {
                        rfd::FileDialog::new()
                            .add_filter("SQLite", &["db", "sqlite", "sqlite3"])
                            .pick_file()
                    };
                    if let Some(path) = picked {
                        m.file_path = path.display().to_string();
                    }
                }
                theme::field_hint(
                    ui,
                    "conn-file",
                    &mut m.file_path,
                    ui.available_width(),
                    false,
                    "/path/to/database.db",
                );
            });
        });
        return;
    }

    theme::form_row(ui, ui_kit::t!("Host", "主机"), |ui| {
        let w = ui.available_width();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            theme::field_hint(ui, "conn-host", &mut m.host, w - 110.0, false, "127.0.0.1");
            theme::field_hint(ui, "conn-port", &mut m.port, 102.0, false, ui_kit::t!("Port", "端口"));
        });
    });
    if m.db_type == shujing_core::DbType::Redis {
        theme::form_row(ui, ui_kit::t!("Password", "密码"), |ui| {
            theme::field_hint(
                ui,
                "conn-pwd",
                &mut m.password,
                ui.available_width(),
                true,
                ui_kit::t!("Optional", "可选"),
            )
        });
        theme::form_row(ui, ui_kit::t!("Database", "库"), |ui| {
            theme::field_hint(ui, "conn-db", &mut m.database, ui.available_width(), false, "0")
        });
    } else {
        theme::form_row(ui, ui_kit::t!("User", "用户"), |ui| {
            theme::field(ui, "conn-user", &mut m.user, ui.available_width(), false)
        });
        theme::form_row(ui, ui_kit::t!("Password", "密码"), |ui| {
            theme::field(ui, "conn-pwd", &mut m.password, ui.available_width(), true)
        });
        theme::form_row(ui, ui_kit::t!("Database", "数据库"), |ui| {
            theme::field_hint(
                ui,
                "conn-db",
                &mut m.database,
                ui.available_width(),
                false,
                ui_kit::t!("Optional", "可选"),
            )
        });
    }
}

/// SSH 隧道:开关 + 跳板机信息
fn conn_form_ssh(ui: &mut egui::Ui, m: &mut ConnModal) {
    let p = theme::c();
    theme::form_row(ui, ui_kit::t!("SSH Tunnel", "SSH 隧道"), |ui| {
        ui.horizontal(|ui| {
            theme::checkbox(
                ui,
                &mut m.ssh_enabled,
                ui_kit::t!("Connect through a jump host", "通过跳板机连接"),
            );
        })
    });
    if !m.ssh_enabled {
        ui.label(
            RichText::new(ui_kit::t!(
                "Enable to tunnel the database connection through an SSH jump host",
                "开启后,数据库连接先经跳板机转发"
            ))
            .size(theme::fs_px(11.5))
            .color(p.muted),
        );
        return;
    }
    theme::form_row(ui, ui_kit::t!("Jump Host", "跳板机主机"), |ui| {
        let w = ui.available_width();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            theme::field_hint(ui, "conn-ssh-host", &mut m.ssh_host, w - 110.0, false, "");
            theme::field_hint(ui, "conn-ssh-port", &mut m.ssh_port, 102.0, false, "22");
        });
    });
    theme::form_row(ui, ui_kit::t!("User", "用户"), |ui| {
        theme::field(ui, "conn-ssh-user", &mut m.ssh_user, ui.available_width(), false)
    });
    theme::form_row(ui, ui_kit::t!("Password", "密码"), |ui| {
        theme::field(ui, "conn-ssh-pwd", &mut m.ssh_password, ui.available_width(), true)
    });
    theme::form_row(ui, ui_kit::t!("Private Key", "私钥路径"), |ui| {
        theme::field_hint(
            ui,
            "conn-ssh-key",
            &mut m.ssh_key_path,
            ui.available_width(),
            false,
            ui_kit::t!("Optional; takes precedence over password (~/.ssh/id_ed25519)", "可选;填写后优先于密码(~/.ssh/id_ed25519)"),
        )
    });
    ui.label(
        RichText::new(ui_kit::t!(
            "Host and port on the Connection tab are read as the database address reachable from the jump host",
            "「连接信息」里的主机/端口,视为从跳板机可达的数据库地址"
        ))
        .size(theme::fs_px(11.5))
        .color(p.muted),
    );
}

/// 高级:权限 / 分组 / 标识色 / 驱动插件
fn conn_form_advanced(ui: &mut egui::Ui, m: &mut ConnModal) {
    let p = theme::c();
    // 权限三档:完整(DDL+DML)/ 仅数据操作 / 只读
    theme::form_row(ui, ui_kit::t!("Permissions", "权限"), |ui| {
        let opts: Vec<(String, String)> = vec![
            (
                "full".into(),
                ui_kit::t!("Full (DDL + DML)", "完整(DDL + DML)").to_string(),
            ),
            (
                "dml".into(),
                ui_kit::t!("Data ops only, no DDL", "仅数据操作(无 DDL)").to_string(),
            ),
            (
                "ro".into(),
                ui_kit::t!("Read-only (queries only)", "只读(仅查询)").to_string(),
            ),
        ];
        let cur = match m.perm {
            shujing_core::Perm::Full => "full",
            shujing_core::Perm::Dml => "dml",
            shujing_core::Perm::ReadOnly => "ro",
        };
        if let Some(picked) = theme::select(ui, "conn-perm", cur, &opts, ui.available_width()) {
            m.perm = match picked.as_str() {
                "dml" => shujing_core::Perm::Dml,
                "ro" => shujing_core::Perm::ReadOnly,
                _ => shujing_core::Perm::Full,
            };
        }
    });
    theme::form_row(ui, ui_kit::t!("Group", "分组"), |ui| {
        theme::field_hint(
            ui,
            "conn-group",
            &mut m.group,
            ui.available_width(),
            false,
            ui_kit::t!("Optional; groups connections in the sidebar", "可选;侧栏按此分组显示"),
        )
    });
    theme::form_row(ui, ui_kit::t!("Color", "标识色"), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let cur = m.color_idx.unwrap_or(0);
            for (i, (name, c)) in CONN_COLORS.iter().enumerate() {
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(22.0, 22.0), Sense::click());
                let selected = cur == i as u8;
                let fill = if *c == Color32::TRANSPARENT { p.elevated } else { *c };
                ui.painter().rect_filled(rect, 11, fill);
                if *c == Color32::TRANSPARENT {
                    ui.painter()
                        .rect_stroke(rect, 11, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                }
                if selected {
                    ui.painter().rect_stroke(
                        rect.expand(2.5),
                        13,
                        egui::Stroke::new(1.5, p.text2),
                        egui::StrokeKind::Inside,
                    );
                }
                if resp.clicked() {
                    m.color_idx = Some(i as u8);
                }
                // 第一项"无"是文案,其余是颜色名(语言无关)
                resp.tip(if i == 0 { ui_kit::t!("None", "无") } else { *name });
            }
        });
    });
    if m.db_type == shujing_core::DbType::Plugin {
        theme::form_row(ui, ui_kit::t!("Driver Plugin", "驱动插件"), |ui| {
            theme::field_hint(
                ui,
                "conn-driver-plugin",
                &mut m.plugin,
                ui.available_width(),
                false,
                ui_kit::t!(
                    "Name of an installed driver plugin (plugins/ dir)",
                    "已安装驱动插件的名称(plugins/ 目录)"
                ),
            )
        });
    }
}

fn default_port(t: shujing_core::DbType) -> &'static str {
    match t {
        shujing_core::DbType::MySql => "3306",
        shujing_core::DbType::Postgres => "5432",
        shujing_core::DbType::Redis => "6379",
        shujing_core::DbType::Mongo => "27017",
        shujing_core::DbType::Mssql => "1433",
        shujing_core::DbType::ClickHouse => "8123",
        shujing_core::DbType::Kafka => "9092",
        shujing_core::DbType::Rabbit => "15672",
        shujing_core::DbType::Nacos => "8848",
        shujing_core::DbType::Consul => "8500",
        shujing_core::DbType::Etcd => "2379",
        shujing_core::DbType::Mqtt => "1883",
        shujing_core::DbType::Plugin => "",
        shujing_core::DbType::Sqlite => "",
        shujing_core::DbType::DuckDB => "",
    }
}

/// 全部带默认端口类型的默认值(与 default_port 保持一致);
/// 连接弹窗切换类型时判断"当前端口仍是某类型默认值"用
const ALL_DEFAULT_PORTS: &[&str] = &[
    "3306", "5432", "6379", "27017", "1433", "8123", "9092", "15672", "8848", "8500", "2379",
    "1883",
];

/// 连接标识色板(与 dbclient 一致的 6 色 + 无色)
pub const CONN_COLORS: &[(&str, Color32)] = &[
    ("无", Color32::TRANSPARENT),
    ("Indigo", Color32::from_rgb(0x85, 0x87, 0xF6)),
    ("Violet", Color32::from_rgb(0xA7, 0x8B, 0xFA)),
    ("Cyan", Color32::from_rgb(0x4D, 0xD0, 0xE1)),
    ("Emerald", Color32::from_rgb(0x4E, 0xC9, 0x8A)),
    ("Amber", Color32::from_rgb(0xEE, 0xC1, 0x7E)),
    ("Rose", Color32::from_rgb(0xF2, 0x77, 0x8C)),
];

fn app_conn_from_modal(m: &ConnModal) -> shujing_core::ConnInfo {
    shujing_core::ConnInfo {
        id: m.editing_id.clone().unwrap_or_else(|| {
            format!(
                "c{:x}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            )
        }),
        name: {
            let n = m.name.trim();
            if !n.is_empty() {
                n.to_string()
            } else {
                // 留空自动生成:SQLite 取文件名,其余取"类型·主机"
                let label = db_type_label(m.db_type);
                let tail = if matches!(
                    m.db_type,
                    shujing_core::DbType::Sqlite | shujing_core::DbType::DuckDB
                ) {
                    std::path::Path::new(m.file_path.trim())
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default()
                } else {
                    m.host.trim().to_string()
                };
                if tail.is_empty() {
                    label.to_string()
                } else {
                    format!("{label}·{tail}")
                }
            }
        },
        db_type: m.db_type,
        host: (!m.host.is_empty()).then(|| m.host.clone()),
        port: m.port.parse().ok(),
        user: (!m.user.is_empty()).then(|| m.user.clone()),
        password: (!m.password.is_empty()).then(|| m.password.clone()),
        database: (!m.database.is_empty()).then(|| m.database.clone()),
        file_path: (!m.file_path.is_empty()).then(|| m.file_path.clone()),
        color: m.color_idx.and_then(|i| {
            CONN_COLORS.get(i as usize).and_then(|(name, c)| {
                (*c != Color32::TRANSPARENT)
                    .then(|| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b()))
            })
        }),
        // 旧布尔字段与新档位保持同步(旧版本读配置仍生效)
        read_only: m.perm == shujing_core::Perm::ReadOnly,
        perm: Some(m.perm),
        group: {
            let g = m.group.trim();
            (!g.is_empty()).then(|| g.to_string())
        },

        plugin: (!m.plugin.trim().is_empty()).then(|| m.plugin.trim().to_string()),
        ssh: m.ssh_enabled.then(|| shujing_core::SshConfig {
            host: m.ssh_host.trim().to_string(),
            port: m.ssh_port.trim().parse().unwrap_or(22),
            user: m.ssh_user.trim().to_string(),
            password: (!m.ssh_password.is_empty()).then(|| m.ssh_password.clone()),
            key_path: (!m.ssh_key_path.is_empty()).then(|| m.ssh_key_path.trim().to_string()),
        }),
    }
}

// ---------------------------------------------------------------- App

impl eframe::App for ShujingApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 每帧强制 style == 当前调色板(切换主题即刻全局生效)
        crate::theme::apply(ctx);
        // 滚轮一步到位(全应用,任何绘制之前):egui 把大步进滚轮(Point≥8)归入
        // unprocessed 分帧释放,停滚后内容还要滑 0.1-0.3s("惯性尾巴")——期间任何
        // 点击的按下/松开会命中不同 widget 而被 egui 静默取消(数据网格/查询结果/
        // 侧栏树/标签栏同病,标签栏 v0.12.4 已实测 11 帧漂移)。每帧把 smooth 覆写为
        // raw(当帧真实滚轮量):鼠标滚轮一步到位;触控板小步进 raw≈smooth 手感不变。
        // 主键按住期间一律清零(按压中内容绝不能动);⌘/Ctrl+滚轮是缩放,不喂滚动。
        ui_kit::scroll::feed_raw_wheel(ctx);
        // IME 组字中的 Esc = 「取消组字」,应用层整帧吞掉:macOS winit 组字时仍会把
        // Esc 递给应用,egui::Modal 的 should_close 把它当关闭意图——⌘K/⌘P/各弹窗
        // 会在组字取消的同时被连着关掉。组字状态自己记(egui 0.31 的 InputState 不
        // 持有 preedit);Commit/Disabled 到达即结束。key_pressed 每次实时扫 events,
        // 帧内剥掉即对全部消费方生效。
        let ime_preedit = ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::Ime(egui::ImeEvent::Preedit(_))))
        });
        let ime_ended = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Ime(egui::ImeEvent::Commit(_))
                        | egui::Event::Ime(egui::ImeEvent::Disabled)
                )
            })
        });
        let ime_key = egui::Id::new("ime-composing");
        if ime_preedit || ime_ended {
            ctx.memory_mut(|m| {
                let mut composing = m.data.get_temp::<bool>(ime_key).unwrap_or(false);
                if ime_preedit {
                    composing = true;
                }
                if ime_ended {
                    composing = false;
                }
                m.data.insert_temp(ime_key, composing);
            });
        }
        let ime_composing = ctx.memory(|m| m.data.get_temp::<bool>(ime_key).unwrap_or(false));
        if ime_composing {
            ctx.input_mut(|i| {
                i.events
                    .retain(|e| !matches!(e, egui::Event::Key { key: egui::Key::Escape, .. }))
            });
        }
        // 窗口标题与原型一致
        let title = "数镜".to_string();
        let cur = ctx.input(|i| i.viewport().title.clone());
        if cur.as_deref() != Some(title.as_str()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
        self.drain_events(ctx);
        self.autoopen();
        if self.theme_toggle_requested {
            self.theme_toggle_requested = false;
            let dark = !theme::is_dark();
            // 手动切换=解除跟随系统
            self.follow_system_theme = false;
            self.set_theme_dark(ctx, dark);
        }
        // 跟随系统外观:轮询在后台唤醒线程(shujing-wake,2s),变了才 request_repaint
        // 唤醒这里;帧内只做应用。不再 1s 空转排帧——重绘间隔 ≤1s 会把 Metal 驱动的
        // 图形私有池(~90MB,实测)钉在峰值不回收,空闲时进程应当零提交
        self.frame_count = self.frame_count.wrapping_add(1);
        if self.follow_system_theme {
            let sys_dark = crate::app::SYSTEM_THEME_DARK.load(std::sync::atomic::Ordering::Relaxed);
            if cfg!(target_os = "macos") && sys_dark != self.dark_mode {
                // 跟随模式只换外观不解除跟随
                self.set_theme_dark_inner(ctx, sys_dark);
                self.save_theme_settings();
            }
        }
        // 关标签释放大块内存:同 drain_events 末尾,空闲时 malloc 不主动归还,补一次
        if self.tabs.len() < self.prev_tab_count {
            self.trim_heap();
        }
        self.prev_tab_count = self.tabs.len();
        // 会话持久化:标签/激活位/在线数/展开库变化即标脏,1 秒节流落盘
        let sig = (
            self.tabs.len(),
            self.active_tab,
            self.tabs
                .iter()
                .any(|t| matches!(&t.kind, TabKind::Query(q) if !q.history.is_empty())),
            self.trees.iter().filter(|(_, t)| t.online).count(),
            self.trees
                .values()
                .map(|t| t.expanded_db.clone())
                .collect::<Vec<_>>(),
        );
        if sig != self.last_session_sig {
            self.last_session_sig = sig;
            self.mark_session_dirty();
        }
        if let Some(rem) = self.save_session_if_due() {
            ctx.request_repaint_after(rem);
        }
        if !self.auto_connect_done {
            self.auto_connect_done = true;
            let conns = std::rc::Rc::clone(&self.conns);
            for c in conns.iter() {
                self.toggle_connect(c);
            }
        }
        if !self.update_check_done {
            self.update_check_done = true;
            let tx = self.event_tx.clone();
            net::spawn(async move {
                // 让路启动连接;失败静默(更新检查不该打扰使用)
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                if let Ok(Some((tag, url))) =
                    shujing_core::updater::check_latest_release(env!("CARGO_PKG_VERSION")).await
                {
                    let _ = tx.send(BgEvent::UpdateAvailable { tag, url });
                }
            });
        }
        if std::env::var("SHUJING_OPEN_QUERY").is_ok() && !self.autoopen_done {
            self.autoopen_done = true;
            self.open_query_tab(None);
        }
        self.screenshot_tick(ctx);
        // 定时自动备份:轮询交给后台唤醒线程(shujing-wake 到点 request_repaint),
        // 帧内只做「到点执行 + 把下次到期时间写给线程」。不再 1s 空转排帧(理由同上)。
        if self.auto_backup.enabled {
            self.auto_backup_tick();
            let interval_ms = (self.auto_backup.interval_hours.max(1) as i64) * 3_600_000;
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let mut due = self.auto_backup.last_run_ms + interval_ms;
            if due <= now_ms {
                // 到点但没执行(无在线连接/正在跑):60s 后再试(旧实现是 1Hz 帧轮询)
                due = now_ms + 60_000;
            }
            crate::app::BACKUP_DUE_MS.store(due, std::sync::atomic::Ordering::Relaxed);
        } else {
            crate::app::BACKUP_DUE_MS.store(0, std::sync::atomic::Ordering::Relaxed);
        }

        // 弹窗打开时屏蔽全局快捷键(输入框打字时 ⌘W/⌘S/⌘F 不应作用于底层界面)
        let modal_open = self.confirm.is_some()
            || self.pending.is_some()
            || self.quick_open.is_some()
            || self.palette.is_some()
            || self.import.is_some()
            || self.new_table.is_some()
            || self.conn_modal.is_some()
            || self.global_search.is_some()
            || self.settings_open
            || self.shortcuts_open
            || self.db_filter.is_some()
            || self.parquet_preview.is_some()
            || self.schema_diff.is_some()
            || self.ai_assist.is_some()
            || self.mongo_doc.is_some()
            || self.mongo_indexes.is_some()
            || self.mongo_import.is_some()
            || self.save_result_modal.is_some()
            || self.query_history.is_some()
            || self.redis_info.is_some()
            || self.redis_batch_del.is_some()
            || self.backup.is_some()
            || self.plugin_run.is_some()
            || self.plugin_manager_open
            || self.conn_crypto.is_some()
            || self.transfer.is_some()
            || self.data_diff.is_some()
            || self
                .tabs
                .iter()
                .any(|t| matches!(&t.kind, TabKind::Table(tb) if tb.insert_form.is_some()))
            || self
                .tabs
                .iter()
                .any(|t| matches!(&t.kind, TabKind::Redis(r) if r.edit_value.is_some()))
            // 列统计/表统计弹窗(读活动标签态,切走标签后残留会"复活")
            || self.stats.is_some()
            || self
                .tabs
                .get(self.active_tab)
                .is_some_and(|t| {
                    matches!(&t.kind, TabKind::Table(tb) if tb.col_stats.is_some())
                });
        // ⌘T 新建查询:弹窗打开时不穿透(此前完全没门控,开着查询历史按 ⌘T
        // 会在底下静默开标签)
        if !modal_open && ui_input_new_query(ctx) {
            self.open_query_tab(None);
        }
        if !modal_open && ctx.input(|i| i.key_pressed(egui::Key::N) && i.modifiers.command) {
            if self.conn_modal.is_none() {
                self.conn_modal = Some(ConnModal::new());
            }
        }
        // 只拦「瞬态草稿」编辑器:单元格编辑(draft 未提交)与标签重命名——
        // ⌘W/⌘R 会静默丢它们的草稿。SQL 编辑器/筛选框的文本随标签持久化,不拦
        // (此前拦一切焦点框,导致查询页打字时 ⌘R 跑不了查询)
        let transient_editing = self.tabs.iter().any(|t| match &t.kind {
            TabKind::Table(tb) => tb.editing.is_some() || tb.insert_form.is_some(),
            TabKind::Query(q) => q.q_editing.is_some(),
            TabKind::Redis(r) => {
                r.edit_value.is_some()
                    || r.list_edit.is_some()
                    || r.ttl_draft.is_some()
                    || r.rename_draft.is_some()
                    || r.member_add.is_some()
            }
            _ => false,
        }) || ctx.memory(|m| {
            m.data
                .get_temp::<(usize, String)>(egui::Id::new("tab-rename"))
                .is_some()
        });
        if !modal_open
            && !transient_editing
            && ctx.input(|i| i.key_pressed(egui::Key::W) && i.modifiers.command)
            && !self.tabs.is_empty()
        {
            self.close_tab(self.active_tab);
        }
        if !modal_open
            && !transient_editing
            && ctx.input(|i| i.key_pressed(egui::Key::R) && i.modifiers.command)
            && !self.tabs.is_empty()
        {
            let id = self.tabs[self.active_tab].id.clone();
            let is_struct = matches!(self.tabs[self.active_tab].kind, TabKind::Structure(_));
            let is_query = matches!(self.tabs[self.active_tab].kind, TabKind::Query(_));
            if is_struct {
                self.load_structure(&id);
            } else if is_query {
                self.run_query(&id);
            } else {
                // 表标签:走动作通道(带未保存修改拦截;直接 load_rows 会静默清空改动)
                execute_tab_action(self, ctx, TabAction::Reload { tab_id: id });
            }
        }
        if !modal_open
            && !transient_editing
            && ctx.input(|i| i.key_pressed(egui::Key::F) && i.modifiers.command)
            // 焦点目标必须真实存在:筛选框只在表页工具栏渲染。活动标签不是表页
            // (查询/结构/工具/空态)时 request_focus 指向本帧不存在的 widget,
            // Memory::end_pass 的死人开关对"本帧刚获得"的焦点网开一面,悬空焦点
            // 随 a11y 更新发出,accesskit_consumer 对"焦点不在节点表"直接 panic
            // (真机 accesskit_macos 用同款 consumer——读屏/AX 查询在场时,
            // 在查询页按 ⌘F 必闪退)。
            && matches!(
                self.tabs.get(self.active_tab).map(|t| &t.kind),
                Some(TabKind::Table(_))
            )
        {
            ctx.memory_mut(|m| m.request_focus(egui::Id::new("table-filter")));
        }
        if !modal_open
            && ctx
                .input(|i| i.key_pressed(egui::Key::L) && i.modifiers.command && i.modifiers.shift)
        {
            let dark = !theme::is_dark();
            self.set_theme_dark(ctx, dark);
        }
        // ⌘⇧/(美式键盘即 ⌘?):开关快捷键速查弹窗。弹窗自己开着时也放行,否则关不掉
        if (!modal_open || self.shortcuts_open)
            && ctx.input(
                |i| i.key_pressed(egui::Key::Slash) && i.modifiers.command && i.modifiers.shift,
            )
        {
            self.shortcuts_open = !self.shortcuts_open;
        }
        if !modal_open && ctx.input(|i| i.key_pressed(egui::Key::P) && i.modifiers.command) {
            self.quick_open = Some(crate::app::QuickOpen {
                query: String::new(),
                sel: 0,
                last_query: String::new(),
                // 候选全集开时建一次(此前每帧遍历全部树+排序)
                all: crate::modals::quick_open_all(&self.trees, &self.conns),
                sig: crate::modals::tree_signature(&self.trees),
            });
        }
        // ⌘K 命令面板:开着时再按 = 关闭;其他弹窗开着时忽略(modal_open 已含
        // palette 自身,靠 || 放行自己)
        if (!modal_open || self.palette.is_some())
            && ctx.input(|i| i.key_pressed(egui::Key::K) && i.modifiers.command)
        {
            if self.palette.is_some() {
                self.palette = None;
            } else {
                self.palette = Some(crate::app::PaletteState {
                    query: String::new(),
                    sel: 0,
                    last_query: String::new(),
                });
            }
        }
        if !modal_open
            && ctx
                .input(|i| i.key_pressed(egui::Key::F) && i.modifiers.command && i.modifiers.shift)
        {
            self.global_search = Some(crate::app::GlobalSearchState {
                all_dbs: false,
                conn_id: String::new(),
                db: None,
                keyword: String::new(),
                searching: false,
                searched: false,
                hits: vec![],
                error: None,
            });
        }
        // ⌘1-9 切换到第 N 个标签
        for n in 1..=9usize {
            let key = [
                egui::Key::Num1,
                egui::Key::Num2,
                egui::Key::Num3,
                egui::Key::Num4,
                egui::Key::Num5,
                egui::Key::Num6,
                egui::Key::Num7,
                egui::Key::Num8,
                egui::Key::Num9,
            ][n - 1];
            if !modal_open
                && ctx.input(|i| i.key_pressed(key) && i.modifiers.command)
                && self.tabs.len() >= n
            {
                self.active_tab = n - 1;
            }
        }
        if !modal_open
            && ctx.input(|i| i.key_pressed(egui::Key::S) && i.modifiers.command)
            && !self.tabs.is_empty()
        {
            let id = self.tabs[self.active_tab].id.clone();
            let table_dirty = self
                .table_tab(&id)
                .map(|t| !t.changes.is_empty())
                .unwrap_or(false);
            let query_dirty = self
                .tabs
                .get(self.active_tab)
                .map(|t| matches!(&t.kind, TabKind::Query(q) if !q.q_changes.is_empty()))
                .unwrap_or(false);
            if table_dirty {
                execute_tab_action(self, ctx, TabAction::SaveChanges { tab_id: id });
            } else if query_dirty {
                execute_tab_action(self, ctx, TabAction::SaveQueryChanges { tab_id: id });
            }
        }

        // 顶部应用工具栏 + 侧栏 + 标签栏
        self.draw_app_toolbar(ctx);
        self.draw_sidebar_panel(ctx);
        draw_tabs(self, ctx);

        if self.tabs.is_empty() {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::c().bg))
                .show(ctx, |ui| {
                    ui.centered_and_justified(|ui| {
                        draw_empty_state(ui);
                    });
                });
        } else {
            let idx = self.active_tab.min(self.tabs.len() - 1);
            self.active_tab = idx;
            let tab_id = self.tabs[idx].id.clone();
            let actions = match &mut self.tabs[idx].kind {
                TabKind::Table(t) => {
                    // draw_table_view 是自由函数:字段级拆借用(&mut self.tabs 与
                    // &self.conns 不相交),免每帧克隆整份连接表
                    draw_table_view(ctx, &tab_id, t, &self.conns)
                }
                TabKind::Structure(s) => {
                    // 结构页按连接类型区分"没有索引 / 该数据源不提供"
                    let dt = self.conns.iter().find(|c| c.id == s.conn_id).map(|c| c.db_type);
                    structure::draw_structure_view(ctx, &tab_id, s, dt)
                }
                TabKind::Query(q) => {
                    let snippets = self.snippets.clone(); // Arc:廉价引用计数,不再深拷贝
                                                          // 补全环境:当前库表名 + 已缓存的列名
                    let ac_db = q
                        .database
                        .clone()
                        .or_else(|| {
                            self.trees
                                .get(&q.conn_id)
                                .and_then(|t| t.expanded_db.clone())
                        })
                        .or_else(|| {
                            self.trees
                                .get(&q.conn_id)
                                .and_then(|t| t.databases.first().cloned())
                        });
                    let ac_tables: Vec<String> = ac_db
                        .as_ref()
                        .and_then(|db| {
                            self.trees
                                .get(&q.conn_id)
                                .and_then(|t| t.tables_by_db.get(db))
                        })
                        .map(|v| v.iter().map(|m| m.name.clone()).collect::<Vec<_>>())
                        .unwrap_or_default();
                    let prefix = format!("{}|{}|", q.conn_id, ac_db.clone().unwrap_or_default());
                    // 补全列快照带版本缓存:免每帧 filter+深拷贝整个 HashMap
                    let ac_columns = match &self.ac_cache {
                        Some((rev, p, m)) if *rev == self.ac_rev && *p == prefix => m.clone(),
                        _ => {
                            let m: std::sync::Arc<std::collections::HashMap<String, Vec<String>>> =
                                std::sync::Arc::new(
                                    self.ac_columns
                                        .iter()
                                        .filter(|(k, _)| k.starts_with(&prefix))
                                        .map(|(k, v)| (k.clone(), v.clone()))
                                        .collect(),
                                );
                            self.ac_cache = Some((self.ac_rev, prefix.clone(), m.clone()));
                            m
                        }
                    };
                    let dbs = self
                        .trees
                        .get(&q.conn_id)
                        .map(|t| t.databases.clone())
                        .unwrap_or_default();
                    let show_db = self
                        .conns
                        .iter()
                        .find(|c| c.id == q.conn_id)
                        .map(|c| c.db_type == shujing_core::DbType::MySql)
                        .unwrap_or(false);
                    query::draw_query_view(
                        &self.conns,
                        ctx,
                        &tab_id,
                        q,
                        &snippets,
                        &dbs,
                        show_db,
                        &ac_tables,
                        &ac_columns,
                        ac_db.as_deref(),
                        // 弹窗打开时页内 ⌘Enter/⌘/ 不穿透(与全局快捷键同一道门)
                        self.confirm.is_some()
                            || self.pending.is_some()
                            || self.quick_open.is_some()
                            || self.import.is_some()
                            || self.new_table.is_some()
                            || self.conn_modal.is_some()
                            || self.global_search.is_some()
                            || self.settings_open
            || self.shortcuts_open
                            || self.db_filter.is_some(),
                    )
                }
                TabKind::Designer(d) => {
                    // 方言信息给设计器(SQL 生成用)
                    if let Some(c) = self.conns.iter().find(|c| c.id == d.conn_id) {
                        crate::designer::stash_dialect(ctx, c.db_type);
                    }
                    crate::designer::draw_designer_view(ctx, &tab_id, d)
                }
                TabKind::Redis(rt) => {
                    let read_only = self
                        .conns
                        .iter()
                        .find(|c| c.id == rt.conn_id)
                        .map(|c| !c.perm().can_dml())
                        .unwrap_or(false);
                    crate::redis::draw_redis_view(ctx, &tab_id, rt, read_only)
                }
                TabKind::Er(e) => crate::er::draw_er_view(ctx, &tab_id, e),
                TabKind::Kafka(k) => crate::kafka::draw_kafka_view(ctx, &tab_id, k),
                TabKind::Rabbit(r) => crate::rabbit::draw_rabbit_view(ctx, &tab_id, r),
                TabKind::Mqtt(m) => crate::mqtt_console::draw_mqtt_view(ctx, &tab_id, m),
                TabKind::Kv(k) => crate::kv_console::draw_kv_view(ctx, &tab_id, k),
                TabKind::Session(s) => crate::sessions::draw_sessions_view(ctx, &tab_id, s),
                TabKind::Ddl(d) => structure::draw_ddl_view(ctx, &tab_id, d),
                TabKind::Tool(tool) => {
                    // 状态共享在各工具子结构;tab 只记录"画哪个工具"
                    self.toolbox.tool = *tool;
                    let tb = &mut self.toolbox;
                    crate::toolbox::draw_tool_tab(ctx, &tab_id, tb)
                }
            };
            for a in actions {
                execute_tab_action(self, ctx, a);
            }
        }

        // 功能弹窗(浮层)
        crate::modals::draw_quick_open(self, ctx);
        crate::modals::draw_command_palette(self, ctx);
        crate::modals::draw_import_modal(self, ctx);
        crate::modals::draw_stats_modal(self, ctx);
        crate::modals::draw_new_table_modal(self, ctx);
        crate::modals::draw_global_search(self, ctx);
        crate::modals::draw_confirm_modal(self, ctx);
        crate::modals::draw_col_stats_modal(self, ctx);
        crate::modals::draw_db_filter_modal(self, ctx);
        crate::modals::draw_settings_modal(self, ctx);
        crate::modals::draw_shortcuts_modal(self, ctx);
        crate::modals::draw_parquet_modal(self, ctx);
        crate::modals::draw_schema_diff_modal(self, ctx);
        crate::modals::draw_ai_modal(self, ctx);
        crate::modals::draw_mongo_doc_modal(self, ctx);
        crate::modals::draw_mongo_indexes_modal(self, ctx);
        crate::modals::draw_mongo_import_modal(self, ctx);
        crate::modals::draw_save_result_modal(self, ctx);
        crate::modals::draw_redis_info_modal(self, ctx);
        crate::modals::draw_transfer_modal(self, ctx);
        crate::modals::draw_backup_modal(self, ctx);
        crate::modals::draw_plugin_modal(self, ctx);
        crate::modals::draw_plugin_manager_modal(self, ctx);
        crate::modals::draw_history_modal(self, ctx);
        crate::modals::draw_data_diff_modal(self, ctx);
        crate::modals::draw_conn_crypto_modal(self, ctx);
        crate::modals::draw_redis_batch_modal(self, ctx);

        if self.conn_modal.is_none() && std::env::var("SHUJING_OPEN_CONN").is_ok() {
            self.conn_modal = Some(ConnModal::new());
        }
        if self.conn_modal.is_some() {
            let mut modal = self.conn_modal.take().unwrap();
            let action = draw_conn_modal(ctx, &mut modal);
            match action {
                Some(ConnAction::Save(info)) => match self.service.save_connection(info.clone()) {
                    Ok(conns) => {
                        self.conns = std::rc::Rc::new(conns);
                        self.conn_modal = None;
                    }
                    Err(e) => {
                        self.conn_modal = Some(modal);
                        let msg = ui_kit::tf!("Save failed: {e}", "保存失败: {e}");
                        self.toast_error(msg);
                    }
                },
                Some(ConnAction::Test(info)) => {
                    modal.testing = true;
                    modal.test_result = None;
                    self.conn_modal = Some(modal);
                    let tx = self.event_tx.clone();
                    net::spawn(async move {
                        let r = Service::test_connection(info).await;
                        let payload = r.map(|ok| {
                            ui_kit::tf!("Connection successful: {}", "连接成功: {}", ok.version)
                        });
                        let _ = tx.send(BgEvent::TestDone { result: payload });
                    });
                }
                Some(ConnAction::Cancel) => self.conn_modal = None,
                None => self.conn_modal = Some(modal),
            }
        }

        // 未保存修改确认
        if self.pending.is_some() {
            let pending = self.pending.take();
            let mut resolved: Option<bool> = None;
            let p = theme::c();
            let desc = match &pending {
                Some(crate::app::PendingAction::CloseTab(_)) => {
                    ui_kit::t!("closing this tab", "关闭该标签").to_string()
                }
                Some(crate::app::PendingAction::Proceed(a)) => match &**a {
                    TabAction::SetPage { .. } => {
                        ui_kit::t!("paging/refreshing", "翻页/刷新").to_string()
                    }
                    _ => ui_kit::t!("refreshing data", "刷新数据").to_string(),
                },
                None => unreachable!(),
            };
            let modal = egui::Modal::new(egui::Id::new("dirty-confirm"))
                .frame(theme::modal_frame())
                .backdrop_color(p.overlay)
                .show(ctx, |ui| {
                    ui.set_width(380.0);
                    theme::modal_title(ui, ui_kit::t!("Unsaved Changes", "未保存的修改"));
                    let body = ui_kit::tf!(
                        "There are unsaved cell changes, {desc} will discard them.",
                        "有未保存的单元格修改,继续{desc}将丢弃它们。"
                    );
                    ui.label(RichText::new(body).size(theme::fs_px(12.5)).color(p.text2));
                    theme::modal_footer(ui, |ui| {
                        if theme::button(
                            ui,
                            ui_kit::t!("Discard and Continue", "丢弃并继续"),
                            theme::BtnKind::Danger,
                        )
                        .clicked()
                        {
                            resolved = Some(true);
                        }
                        ui.add_space(6.0);
                        if theme::button(
                            ui,
                            ui_kit::t!("Cancel", "取消"),
                            theme::BtnKind::Secondary,
                        )
                        .clicked()
                        {
                            resolved = Some(false);
                        }
                    });
                });
            if resolved.is_none() && modal.should_close() {
                resolved = Some(false);
            }
            match resolved {
                Some(true) => {
                    self.dirty_override = true;
                    match pending {
                        Some(crate::app::PendingAction::CloseTab(idx)) => self.close_tab(idx),
                        Some(crate::app::PendingAction::Proceed(a)) => {
                            execute_tab_action(self, ctx, *a)
                        }
                        None => {}
                    }
                    self.dirty_override = false;
                }
                Some(false) => {}
                None => {
                    self.pending = pending;
                }
            }
        }

        self.draw_toast(ctx);
        if let Some((_, at)) = &self.error_toast {
            if at.elapsed().as_secs() >= 6 {
                self.error_toast = None;
            }
        }
    }
}

/// 空状态:数据库图形 + 主/副文案
pub(crate) fn draw_empty_state(ui: &mut egui::Ui) {
    let p = theme::c();
    ui.vertical_centered(|ui| {
        ui.add_space(60.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(64.0, 64.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(14), p.panel);
        ui.painter().rect_stroke(
            rect,
            egui::CornerRadius::same(14),
            egui::Stroke::new(1.0, p.border),
            egui::StrokeKind::Inside,
        );
        icons::paint_table(&ui.painter().clone(), rect.shrink(17.0), p.muted);
        ui.add_space(18.0);
        ui.label(theme::strong(ui_kit::t!("No Open Tabs", "没有打开的标签"), 15.0).color(p.text));
        ui.add_space(6.0);
        ui.label(
            RichText::new(ui_kit::t!(
                "Select a table on the left to start browsing,\nor click \"New Query\" in the toolbar",
                "在左侧选择一个表开始浏览,或点击顶部「新建查询」"
            ))
            .size(theme::fs_px(12.0))
            .color(p.muted),
        );
    });
}

/// ⌘T 新建查询标签
fn ui_input_new_query(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_pressed(egui::Key::T) && (i.modifiers.command || i.modifiers.ctrl))
}

// ---------------------------------------------------------------- 多格式导出(当前结果集)

pub fn export_rows_text(columns: &[String], rows: &[Vec<Option<String>>], sep: char) -> String {
    let mut out = columns.join(&sep.to_string());
    out.push('\n');
    for r in rows {
        let line: Vec<String> = r
            .iter()
            .map(|v| v.clone().unwrap_or_default().replace(['\n', '\r'], " "))
            .collect();
        out.push_str(&line.join(&sep.to_string()));
        out.push('\n');
    }
    out
}

pub fn export_rows_markdown(columns: &[String], rows: &[Vec<Option<String>>]) -> String {
    let esc = |s: &str| s.replace('|', "\\|").replace('\n', " ");
    let mut out = format!(
        "| {} |\n| {} |\n",
        columns
            .iter()
            .map(|c| esc(c))
            .collect::<Vec<_>>()
            .join(" | "),
        columns
            .iter()
            .map(|_| "---")
            .collect::<Vec<_>>()
            .join(" | ")
    );
    for r in rows {
        let line: Vec<String> = r
            .iter()
            .map(|v| esc(v.as_deref().unwrap_or("NULL")))
            .collect();
        out.push_str(&format!("| {} |\n", line.join(" | ")));
    }
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub fn export_rows_json<R: RowAccess + ?Sized>(columns: &[String], rows: &R) -> String {
    let mut out = String::from("[\n");
    for r in 0..rows.row_count() {
        out.push_str("  {");
        for (i, c) in columns.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            // 旧实现对短行直接 r[i] 索引会 panic;cell_str 对缺格返回 None 落到 null。
            // 数值判定带 is_finite:"NaN"/"inf" 也能 parse 成 f64,裸输出会产出非法 JSON
            match rows.cell_str(r, i) {
                Some(v)
                    if v.parse::<f64>().map(|f| f.is_finite()).unwrap_or(false)
                        || v == "true"
                        || v == "false" =>
                {
                    out.push_str(&format!("\n    \"{}\": {}", json_escape(c), v))
                }
                Some(v) => out.push_str(&format!(
                    "\n    \"{}\": \"{}\"",
                    json_escape(c),
                    json_escape(v)
                )),
                None => out.push_str(&format!("\n    \"{}\": null", json_escape(c))),
            }
        }
        out.push_str("\n  },\n");
    }
    if out.ends_with("},\n") {
        out.truncate(out.len() - 2);
        out.push('\n');
    }
    out.push(']');
    out
}

pub fn export_rows_inserts<R: RowAccess + ?Sized>(
    table: &str,
    columns: &[String],
    rows: &R,
    dialect: shujing_core::edits::Dialect,
) -> String {
    let mysql = dialect == shujing_core::edits::Dialect::Mysql;
    let q = crate::app::quote_ident_by(table, mysql);
    let cols: Vec<String> = columns
        .iter()
        .map(|c| crate::app::quote_ident_by(c, mysql))
        .collect();
    let mut out = String::new();
    for r in 0..rows.row_count() {
        let vals: Vec<String> = (0..columns.len())
            .map(|i| match rows.cell_str(r, i) {
                None => "NULL".to_string(),
                // is_finite:"NaN"/"inf" 也能 parse 成 f64,裸输出会让三大库都报错
                Some(s) if s.parse::<f64>().map(|f| f.is_finite()).unwrap_or(false) => s.to_string(),
                // 字面量走方言:SQL Server 带 N 前缀(否则中文回放成 ???),MySQL 反斜杠双写
                Some(s) => shujing_core::edits::literal(s, dialect),
            })
            .collect();
        out.push_str(&format!(
            "INSERT INTO {} ({}) VALUES ({});\n",
            q,
            cols.join(", "),
            vals.join(", ")
        ));
    }
    out
}

/// 行详情悬浮层内容(列-值竖排);返回 true = 用户点了关闭
fn detail_body(
    ui: &mut egui::Ui,
    tab_id: &str,
    cols: &[String],
    row_vals: &[Option<String>],
    row_no: usize,
) -> bool {
    let p = theme::c();
    let mut close = false;
    ui.horizontal(|ui| {
        ui.label(
            theme::strong(format!("{} #{}", ui_kit::t!("Row", "行"), row_no), 14.0).color(p.text),
        );
        ui.label(
            RichText::new(ui_kit::t!("Details", "详情"))
                .size(theme::fs_px(11.0))
                .color(p.muted),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), Sense::click());
            if resp.hovered() {
                ui.painter()
                    .rect_filled(rect, egui::CornerRadius::same(5), p.elevated);
            }
            icons::paint_close(
                ui.painter(),
                rect.center(),
                4.0,
                if resp.hovered() { p.text } else { p.muted },
            );
            let _ = resp.clone().tip(ui_kit::t!("Close", "关闭"));
            if resp.clicked() {
                close = true;
            }
        });
    });
    ui.add_space(6.0);
    egui::ScrollArea::vertical()
        .id_salt(format!("detail-scroll-{tab_id}"))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (c, v) in cols.iter().zip(row_vals.iter()) {
                ui.label(RichText::new(c).font(theme::mono(11.0)).color(p.muted));
                let text = v.as_deref().unwrap_or("NULL");
                ui.add(
                    egui::Label::new(RichText::new(text).font(theme::mono(12.0)).color(
                        if v.is_none() {
                            p.null_text
                        } else {
                            p.cell_text
                        },
                    ))
                    .wrap()
                    .selectable(true),
                );
                theme::hairline_bottom(ui);
                ui.add_space(4.0);
            }
        });
    close
}

#[cfg(test)]
mod export_tests {
    use super::export_rows_inserts;
    use shujing_core::edits::Dialect;

    /// 导出的 INSERT 回放时字面量必须按方言写:SQL Server 不带 N 前缀时中文变 ???,
    /// MySQL 不双写反斜杠时 \b 被当成转义符
    #[test]
    fn inserts_literals_follow_dialect() {
        let cols = vec!["name".to_string()];
        let rows = vec![
            vec![Some("李小四".to_string())],
            vec![Some("a\\b".to_string())],
            vec![None],
        ];
        let mssql = export_rows_inserts("users", &cols, &rows, Dialect::Mssql);
        assert_eq!(
            mssql,
            "INSERT INTO \"users\" (\"name\") VALUES (N'李小四');\n\
             INSERT INTO \"users\" (\"name\") VALUES (N'a\\b');\n\
             INSERT INTO \"users\" (\"name\") VALUES (NULL);\n"
        );
        let mysql = export_rows_inserts("users", &cols, &rows, Dialect::Mysql);
        assert!(mysql.contains("VALUES ('a\\\\b');"), "{mysql}");
        assert!(mysql.contains("VALUES ('李小四');"), "{mysql}");
        let std = export_rows_inserts("users", &cols, &rows, Dialect::Standard);
        assert!(std.contains("VALUES ('a\\b');"), "{std}");
    }
}

#[cfg(test)]
mod grid_keys_tests {
    use super::*;

    /// 字面量 → 粘贴块(行 × 列)
    fn blk(v: &[&[&str]]) -> Vec<Vec<String>> {
        v.iter()
            .map(|line| line.iter().map(|s| s.to_string()).collect())
            .collect()
    }

    /// 网格夹具:3 列(id 主键 / 名 / 值)× 2 行
    fn fixture() -> (
        Vec<Vec<Option<String>>>,
        Vec<String>,
        Vec<String>,
        std::collections::HashMap<usize, Vec<(String, String)>>,
        Vec<(usize, String, Option<String>)>,
    ) {
        let rows = vec![
            vec![Some("1".into()), Some("甲".into()), None],
            vec![Some("2".into()), Some("乙".into()), Some("9".into())],
        ];
        let columns = vec!["id".into(), "名".into(), "值".into()];
        (
            rows,
            columns,
            vec!["id".to_string()],
            Default::default(),
            Vec::new(),
        )
    }

    #[test]
    fn stage_cell_records_changes_and_original_pk() {
        let (mut rows, columns, pk, mut orig, mut changes) = fixture();
        // 空值 → NULL
        stage_cell(&mut rows, &columns, &pk, &mut orig, &mut changes, 1, 2, String::new());
        assert_eq!(rows[1][2], None);
        assert_eq!(changes, vec![(1, "值".to_string(), None)]);
        // 同一格再改只替换,不重复计数
        stage_cell(&mut rows, &columns, &pk, &mut orig, &mut changes, 1, 2, "7".into());
        assert_eq!(changes, vec![(1, "值".to_string(), Some("7".into()))]);
        // 比较对象是网格里的当前值(没有原始值快照):改回原值仍留一条改动,
        // 保存时是一条等值 UPDATE
        stage_cell(&mut rows, &columns, &pk, &mut orig, &mut changes, 1, 2, "9".into());
        assert_eq!(changes, vec![(1, "值".to_string(), Some("9".into()))]);
        assert_eq!(rows[1][2].as_deref(), Some("9"));
        // 本来就是 NULL 的格再置 NULL 不算改动
        stage_cell(&mut rows, &columns, &pk, &mut orig, &mut changes, 0, 2, String::new());
        assert_eq!(changes.len(), 1);
        // 改主键:先快照整行原始主键(保存时 WHERE 用)
        stage_cell(&mut rows, &columns, &pk, &mut orig, &mut changes, 0, 0, "100".into());
        assert_eq!(orig[&0], vec![("id".to_string(), "1".to_string())]);
        assert_eq!(rows[0][0].as_deref(), Some("100"));
        // 越界下标静默忽略
        stage_cell(&mut rows, &columns, &pk, &mut orig, &mut changes, 9, 9, "x".into());
        assert_eq!(changes.len(), 2);
    }

    #[test]
    fn paste_block_clips_and_skips_pk() {
        let (mut rows, columns, pk, mut orig, mut changes) = fixture();
        let vis = [0usize, 1, 2];
        // 2×2 的块从 (0,1) 起贴:覆盖 名/值 两列两行
        let last = paste_block(
            &mut rows,
            &columns,
            &pk,
            &mut orig,
            &mut changes,
            &vis,
            (0, 1),
            &blk(&[&["a", ""], &["b", "c"]]),
        );
        assert_eq!(last, Some((1, 2)));
        assert_eq!(rows[0][1].as_deref(), Some("a"));
        assert_eq!(rows[0][2], None, "空单元格 = 置 NULL(本来就是 NULL,不计改动)");
        assert_eq!(rows[1][1].as_deref(), Some("b"));
        assert_eq!(rows[1][2].as_deref(), Some("c"));
        assert_eq!(changes.len(), 3);
        // 从主键列起贴:主键列跳过,其余照贴;越界的行列丢弃
        let (mut rows, columns, pk, mut orig, mut changes) = fixture();
        let last = paste_block(
            &mut rows,
            &columns,
            &pk,
            &mut orig,
            &mut changes,
            &vis,
            (1, 0),
            &blk(&[&["x", "y", "z"], &["p", "q"]]),
        );
        assert_eq!(last, Some((1, 2)));
        assert_eq!(rows[1][0].as_deref(), Some("2"), "主键不动");
        assert_eq!(rows[1][1].as_deref(), Some("y"));
        assert_eq!(rows[1][2].as_deref(), Some("z"));
        assert_eq!(changes.len(), 2);
    }
}

/// 导出函数对 RowStore 与 Vec 两种输入产出必须字节一致(泛型化不改行为);
/// 同时覆盖 NULL/数字/逗号引号转义/短行(短行旧行为是越界 panic,现落 null)
#[cfg(test)]
mod export_rowaccess_tests {
    use super::*;
    use shujing_core::RowStore;

    fn sample_vecs() -> Vec<Vec<Option<String>>> {
        vec![
            vec![Some("1".into()), None, Some("a,b".into()), Some("2.5".into())],
            vec![Some("2".into()), Some("中文值".into()), Some("含\"引号\"".into()), None],
            vec![Some("3".into()), Some("true".into()), Some("x".into()), Some("y".into())],
        ]
    }

    #[test]
    fn exports_are_identical_for_rowstore_and_vecs() {
        let vecs = sample_vecs();
        let mut store = RowStore::from_vecs(vecs.clone());
        let cols = vec!["id".to_string(), "flag".to_string(), "note".to_string(), "score".to_string()];

        assert_eq!(export_rows_json(&cols, &store), export_rows_json(&cols, &vecs));
        // golden 断言:等价性杀不死「两边一起错」的实现,正确性靠精确期望值守住
        assert_eq!(
            export_rows_json(&cols, &store),
            "[\n  {\n    \"id\": 1,\n    \"flag\": null,\n    \"note\": \"a,b\",\n    \"score\": 2.5\n  },\n  {\n    \"id\": 2,\n    \"flag\": \"中文值\",\n    \"note\": \"含\\\"引号\\\"\",\n    \"score\": null\n  },\n  {\n    \"id\": 3,\n    \"flag\": true,\n    \"note\": \"x\",\n    \"score\": \"y\"\n  }\n]"
        );
        // csv 返回临时文件路径,等价性要读回文件内容比
        let csv_of =
            |rows: &dyn Fn() -> Result<String, String>| -> String { std::fs::read_to_string(rows().unwrap()).unwrap() };
        let a = csv_of(&|| export_rows_csv(&cols, &store));
        let b = csv_of(&|| export_rows_csv(&cols, &vecs));
        assert_eq!(a, b, "csv 内容应一致");
        let csv_golden = "\u{FEFF}id,flag,note,score\n1,,\"a,b\",2.5\n2,中文值,\"含\"\"引号\"\"\",\n3,true,x,y\n";
        assert_eq!(a, csv_golden);
        assert_eq!(
            export_rows_inserts("t", &cols, &store, shujing_core::edits::Dialect::Standard),
            "INSERT INTO \"t\" (\"id\", \"flag\", \"note\", \"score\") VALUES (1, NULL, 'a,b', 2.5);\n\
             INSERT INTO \"t\" (\"id\", \"flag\", \"note\", \"score\") VALUES (2, '中文值', '含\"引号\"', NULL);\n\
             INSERT INTO \"t\" (\"id\", \"flag\", \"note\", \"score\") VALUES (3, 'true', 'x', 'y');\n"
        );
        for d in [shujing_core::edits::Dialect::Mysql, shujing_core::edits::Dialect::Standard] {
            assert_eq!(export_rows_inserts("t", &cols, &store, d), export_rows_inserts("t", &cols, &vecs, d));
        }

        // 截断后的 RowStore(truncate 掉尾行)与等量 Vec 也一致
        store.truncate(2);
        assert_eq!(export_rows_json(&cols, &store), export_rows_json(&cols, &vecs[..2]));

        // 短行(行短于列数):旧行为越界 panic,新行为缺格落 NULL/null
        let mut short = RowStore::new();
        short.push_cell(Some("only"));
        short.end_row();
        let j = export_rows_json(&cols, &short);
        assert!(j.contains("\"flag\": null") && j.contains("\"note\": null"), "{j}");
        let c = csv_of(&|| export_rows_csv(&cols, &short));
        assert!(c.contains("only,,,"), "{c}");
    }
}

/// 字符串列里的 "NaN"/"inf" 不能裸输出(json 非法 / SQL 三库报错),按字符串引起来
#[cfg(test)]
mod export_nonfinite_tests {
    use super::*;
    use shujing_core::RowStore;

    #[test]
    fn nonfinite_strings_export_as_strings() {
        let mut store = RowStore::new();
        for v in ["NaN", "inf", "1e999", "2.5"] {
            store.push_cell(Some(v));
            store.end_row();
        }
        let cols = vec!["v".to_string()];
        let j = export_rows_json(&cols, &store);
        assert!(j.contains("\"v\": \"NaN\"") && j.contains("\"v\": \"inf\"") && j.contains("\"v\": \"1e999\""), "{j}");
        assert!(j.contains("\"v\": 2.5"), "{j}");
        assert!(!j.contains(": NaN") && !j.contains(": inf"), "{j}");
        let ins = export_rows_inserts("t", &cols, &store, shujing_core::edits::Dialect::Standard);
        assert!(ins.contains("'NaN'") && ins.contains("'inf'"), "{ins}");
    }
}
