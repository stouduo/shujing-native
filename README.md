# 数镜(shujing-native)

数镜的 Rust 原生版本:egui + eframe,无 WebView。目标:低内存(数据量增大时占用有上界)、原生渲染。
发布在 GitHub Releases(dmg + DuckDB 驱动插件),应用内「设置 → 关于」可检查更新。

## 结构

- `crates/core` — 核心库(自 dbclient/src-tauri 迁移):连接池(MySQL/PG/SQLite/Redis/MSSQL/ClickHouse/Mongo,
  Kafka/Rabbit/MQTT/Consul/Nacos/Etcd 走中间件面板)、SQL 执行、编辑回写、结构查询、全局搜索、
  数据对比、备份、结果集扁平字符串池(RowStore)
- `crates/app` — egui 界面:侧栏连接树、标签工作台、虚拟化数据网格(冻结列/矩形选区/批量编辑)、
  查询页(行数上限/自动补全/SQL 高亮/回写)、ER 图、表设计器、工具箱(20+ 小工具)、插件管理
- `crates/plugin-duckdb` — DuckDB 驱动插件(sidecar 子进程,JSON-RPC;主程序不带 DuckDB)
- `crates/ui-kit` — 设计系统(CPUI 风格原语/主题/图标/中文 i18n)
- `crates/cli` / `crates/mcp-server` — 精简构建的命令行与 MCP 服务(不含重型中间件驱动)

- [experiments/ui-lab](experiments/ui-lab/README.md) — 独立的 CPUI 与 GPUI 验证版，共用只读 SQLite 示例库，含构建脚本和内存对比。

## 运行

```bash
cargo run --release -p shujing-app
# 压测:启动即连接并打开测试库全部表
SHUJING_AUTOOPEN=/tmp/shujing_big.db cargo run --release -p shujing-app
```

## 界面

v0.4.0 起界面按高保真原型重做,统一设计令牌(深浅双主题):

- 色板「石墨蓝 / 雾白」:背景 `#0C0E12` / 卡片 `#15181E` / 凸起 `#1F232A` / 分隔 `#2A2F38`,
  强调 `#5B8CFF`、成功 `#3DD68C`、危险 `#EF4444`;浅色对应 `#F4F6F9` / `#FFFFFF` / `#EAEDF2` / `#D9DEE6` / `#3B82F6`
- 字体:拉丁 SF Pro / 粗体 Helvetica Neue Bold / 中文冬青黑体 W3·W6 / 数据 Menlo
- 节奏:行高 32、工具条 44、标签栏 38、列头 36、状态栏 34;圆角 6/8/9/12
- 结构:侧栏连接树(搜索/展开收起/选中药丸)、标签栏、表工具条(筛选/刷新/更多/保存/丢弃)、
  虚拟化数据网格(排序、NULL 弱化、长文本省略、矩形选区、冻结列)、状态栏分页、弹窗统一 Modal

界面截图见 `docs/ui/`(由 `cargo test -p shujing-app render_` 离屏渲染生成),
其中 `compare_dark.png` / `compare_light.png` 是与原型的并排对比。

## 状态

- M0–M2 ✓ workspace + core 抽取、连接管理、虚拟化数据网格、UI 全面对齐原型(设计令牌/深浅主题)
- v0.5–v0.10 ✓ ER 图、表设计器、Redis 面板、筛选栏、SQL 导入/导出、外观强调色、窄窗口响应式
- v0.11–v0.13 ✓ MongoDB/ClickHouse/SQL Server、Kafka/Rabbit/MQTT/KV 中间件面板、全局搜索、数据对比、备份
- v0.14 ✓ DuckDB 分离为驱动插件(主程序瘦身,应用内一键装驱动)、CLI/MCP 精简构建
- v0.15–v0.16 ✓ 工具箱(常驻侧栏,20+ 工具)、设计系统入 ui-kit、macOS 静置内存 138→87MB
- v0.17 ✓ macOS 渲染切 wgpu(frame latency=1)、视口外网格行不排版
- v0.18 ✓ 时间戳工具对照 tool.lu 重排(实时条/批量转换/可搜索时区)
- v0.19 ✓ 内存优化:空闲零重绘(Metal 驱动池 ~90MB 不再常驻)、查询结果扁平字符串池(5 万行 57→20MB)、
  查询默认行数上限、数据落地后归还堆空闲页;静置内存 ≈ 框架空白窗口地板
- v0.19.1 ✓ 导出大结果集不再瞬时复制、NaN/inf 文本导出修正、后台任务 panic 恢复
- v0.20 ✓ 修复批:EXPLAIN 结果不再误判为可回写(计划格改值可能打到真实表)、JSON→YAML 数字
  精度保全、事件竞态 13 处(扫描/读取在途换 pattern·topic 不再静默丢请求、对比弹窗按钮不再
  永久失效、关工具页不再误停其他工具的任务、重定向 10 跳内放行等);导出 JSON·CSV 全后台化
  +结果集 Arc 化(大结果克隆变引用计数)、⌘P 候选随树刷新、侧栏每帧克隆清零
- v0.21 ✓ 优化大库侧栏搜索、工作区恢复和长 SQL 编辑，改进窄窗口布局与多结果集编辑。
  表格浏览直接读取共享数据，Apple 芯片减少滚动时的 GPU 拷贝，Excel 与 Parquet 导出降低内存峰值。

## 验收

- [工作台截图、会话恢复、SQL 编辑、批量粘贴与复制、大库搜索及导出基准](docs/workspace-performance.md)
- `cargo test --locked -p shujing-core --lib` 和 `cargo test --locked -p shujing-app -p ui-kit`
  覆盖离屏渲染、翻页、拖拽、关闭标签、会话恢复、SQL 补全、选区复制、多结果集切换、SQLite 回写和导出。
- 精简核心库可单独运行 `cargo test --locked -p shujing-core --no-default-features --lib`。
- 各版本界面截图与原型对比见 `docs/ui/`
