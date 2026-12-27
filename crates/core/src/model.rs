mod page;
pub use page::TableRows;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbType {
    Sqlite,
    #[serde(rename = "duckdb")]
    DuckDB,
    MySql,
    Postgres,
    Redis,
    #[serde(rename = "mongodb")]
    Mongo,
    #[serde(rename = "sqlserver")]
    Mssql,
    #[serde(rename = "clickhouse")]
    ClickHouse,
    #[serde(rename = "kafka")]
    Kafka,
    #[serde(rename = "rabbitmq")]
    Rabbit,
        #[serde(rename = "mqtt")]
    Mqtt,
    /// 驱动插件提供的自定义类型(v2;具体是哪个插件见 ConnInfo.plugin)
    #[serde(rename = "plugin")]
    Plugin,
    #[serde(rename = "nacos")]
    Nacos,
    #[serde(rename = "consul")]
    Consul,
    #[serde(rename = "etcd")]
    Etcd,
}

/// 数据源能力矩阵(策略模式+表驱动):新数据源只在此声明一次能力,
/// 各功能面(exec/回写/传输/存表/字典/取消/会话)统一按位查询,
/// 替代此前"每加一个 DbType 要改十余处拒绝臂"的散弹式修改。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// 有 SQL 执行面(exec/回写走 SQL 文本)
    pub sql: bool,
    /// 有表结构语义(结构页/数据字典/字段来源)
    pub schema: bool,
    /// 支持跨连接数据传输(同类型;SQL 型走 transfer_table,Mongo 走
    /// transfer_collection 文档通道,SQLite/DuckDB 为文件库到文件库)
    pub transfer: bool,
    /// 支持结果集存为新表
    pub save_result: bool,
    /// 支持取消运行中的查询
    pub cancel: bool,
    /// 支持服务器会话面板(MySQL processlist / PG pg_stat_activity / SQL Server DMV)
    pub sessions: bool,
    /// 中间件型(走专属控制台,无 SQL/表结构语义)
    pub middleware: bool,
    /// 结构页能列出索引(MySQL / PG / SQLite / SQL Server / ClickHouse;其余返回空,
    /// 界面要说"不提供"而不是"没有索引")
    pub indexes: bool,
    /// 能生成建表语句(DDL)
    pub ddl: bool,
    /// 支持整库备份(逐表 DDL+INSERT 流式写盘;目前 MySQL/PG/SQLite/SQL Server)
    pub backup: bool,
}

impl Capabilities {
    pub const fn none() -> Self {
        Capabilities {
            sql: false,
            schema: false,
            transfer: false,
            save_result: false,
            cancel: false,
            sessions: false,
            middleware: false,
            indexes: false,
            ddl: false,
            backup: false,
        }
    }
}

impl DbType {
    pub fn caps(self) -> Capabilities {
        const SQL_DB: Capabilities = Capabilities {
            sql: true,
            schema: true,
            transfer: false,
            save_result: false,
            cancel: false,
            sessions: false,
            middleware: false,
            indexes: true,
            ddl: true,
            backup: false,
        };
        match self {
            DbType::MySql | DbType::Postgres => Capabilities {
                transfer: true,
                save_result: true,
                cancel: true,
                sessions: true,
                backup: true,
                ..SQL_DB
            },
            DbType::Sqlite => Capabilities {
                // 批次124:文件库到文件库的传输(同文件自传有防护)
                transfer: true,
                save_result: true,
                backup: true,
                ..SQL_DB
            },
            DbType::DuckDB => Capabilities {
                transfer: true,
                save_result: true,
                ..SQL_DB
            },
            DbType::Mssql => Capabilities {
                sessions: true,
                transfer: true,
                backup: true,
                ..SQL_DB
            },
            // 有 SQL 和表结构;索引 = 键 + 跳数索引,建表语句 = SHOW CREATE TABLE
            DbType::ClickHouse => SQL_DB,
            DbType::Mongo => Capabilities {
                sql: false,
                // 集合级文档迁移(find 游标 → insert_many,批次124)
                transfer: true,
                ..SQL_DB
            },
            DbType::Redis | DbType::Kafka | DbType::Rabbit | DbType::Mqtt => Capabilities {
                middleware: true,
                ..Capabilities::none()
            },
            // 驱动插件:能力由 agent 契约保证(SQL+结构);SQL 回写/传输等按不支持走既有拒绝
            DbType::Plugin => Capabilities {
                indexes: false,
                ddl: false,
                ..SQL_DB
            },
            DbType::Nacos | DbType::Consul | DbType::Etcd => Capabilities {
                middleware: true,
                ..Capabilities::none()
            },
        }
    }

    /// 能在查询页里跑:有 SQL 执行面,或是 Redis(查询页兼作命令通道)。
    /// 中间件/配置中心/MongoDB 都没有——它们的"查询"是各自的专属控制台或数据页,
    /// 给它们开 SQL 查询页只会在点运行时报"该数据源无 SQL 执行面"
    pub fn has_query_surface(self) -> bool {
        self.caps().sql || self == DbType::Redis
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnInfo {
    pub id: String,
    pub name: String,
    pub db_type: DbType,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub database: Option<String>,
    pub file_path: Option<String>,
    /// 侧栏标识色(连接着色)
    #[serde(default)]
    pub color: Option<String>,
    /// 只读模式:后端强制只放行查询语句(旧字段;新配置改用 perm,两者保持同步)
    #[serde(default)]
    pub read_only: bool,
    /// 权限档位:read_only 只读 / dml 仅数据操作 / full 完整。
    /// None = 旧配置,从 read_only 布尔推断(旧文件无缝兼容)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perm: Option<Perm>,
    /// 侧栏分组(文件夹);None = 不分组,排在所有组之后
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// 驱动插件名(db_type == Plugin 时指向 plugins/ 下 kind=driver 的插件)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// SSH 隧道:开启后 host/port 指的是"从 SSH 服务器可达"的数据库地址
    #[serde(default)]
    pub ssh: Option<SshConfig>,
}

/// 连接权限档位(read_only 布尔的超集;与 MCP 服务端三档取交集)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Perm {
    /// 只读:仅查询(SELECT/SHOW/EXPLAIN/查询型 PRAGMA)
    ReadOnly,
    /// 仅数据操作:查询 + INSERT/UPDATE/DELETE/REPLACE;DDL(CREATE/DROP/ALTER/TRUNCATE)拒绝
    Dml,
    /// 完整权限:DML + DDL
    Full,
}

impl Perm {
    /// 数据写操作(DML/中间件写/文档写)是否放行
    pub fn can_dml(self) -> bool {
        self != Perm::ReadOnly
    }
    /// 结构变更(DDL/建表/索引定义)是否放行
    pub fn can_ddl(self) -> bool {
        self == Perm::Full
    }
}

impl ConnInfo {
    /// 生效权限:显式 perm 优先;兼容旧配置(仅 read_only=true → ReadOnly)
    pub fn perm(&self) -> Perm {
        self.perm
            .unwrap_or(if self.read_only { Perm::ReadOnly } else { Perm::Full })
    }
}

fn ssh_port_default() -> u16 {
    22
}

/// SSH 隧道配置(密码/私钥二选一,私钥优先;password 在私钥模式下作口令)
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct SshConfig {
    pub host: String,
    #[serde(default = "ssh_port_default")]
    pub port: u16,
    pub user: String,
    #[serde(default)]
    pub password: Option<String>,
    /// 私钥文件路径(~ 展开由调用方处理)
    #[serde(default)]
    pub key_path: Option<String>,
}

/// Redis 只读连接的读命令白名单(此前黑名单漏 EVAL/Lua、GETDEL、*STORE 等大量写命令)
pub fn is_readonly_redis(cmd: &str) -> bool {
    const READ_CMDS: &[&str] = &[
        "GET", "MGET", "STRLEN", "EXISTS", "TYPE", "TTL", "PTTL", "KEYS", "SCAN", "RANDOMKEY",
        "HGET", "HMGET", "HGETALL", "HKEYS", "HVALS", "HLEN", "HEXISTS", "HSCAN",
        "LRANGE", "LLEN", "LINDEX", "SISMEMBER", "SMEMBERS", "SCARD", "SRANDMEMBER", "SSCAN",
        "ZRANGE", "ZREVRANGE", "ZRANGEBYSCORE", "ZSCORE", "ZCARD", "ZCOUNT", "ZRANK", "ZREVRANK", "ZSCAN",
        "PFCOUNT", "GEOPOS", "GEODIST", "GEORADIUS_RO", "GEORADIUSBYMEMBER_RO",
        "XRANGE", "XREVRANGE", "XLEN", "XINFO",
        "DBSIZE", "INFO", "PING", "ECHO", "TIME", "LASTSAVE", "OBJECT",
        "LPOS", "GETRANGE", "SUBSTR", "BITCOUNT", "BITPOS",
    ];
    let mut it = cmd.trim_start().split_whitespace();
    let head = it.next().unwrap_or_default().to_ascii_uppercase();
    // CLIENT/MEMORY 只放行只读子命令(KILL/NO-EVICT/PURGE 是管理/写操作);
    // XREAD/XREADGROUP 移除(BLOCK 0 会无限期占住串行锁)
    if head == "CLIENT" {
        return matches!(
            it.next().unwrap_or_default().to_ascii_uppercase().as_str(),
            "LIST" | "INFO" | "GETNAME" | "ID"
        );
    }
    if head == "MEMORY" {
        return matches!(
            it.next().unwrap_or_default().to_ascii_uppercase().as_str(),
            "USAGE" | "DOCTOR" | "STATS"
        );
    }
    READ_CMDS.contains(&head.as_str())
}

/// 只读连接允许执行的语句白名单。
/// 注意:WITH 可携带写 CTE(PG `WITH d AS (DELETE..) SELECT..`),
/// EXPLAIN ANALYZE 会实际执行被分析语句,PRAGMA 带 `=` 是写——逐项排除。
pub fn is_readonly_sql(sql: &str) -> bool {
    let s = sql.trim_start();
    let upper = s.to_ascii_uppercase();
    // WITH:顶层必须是 SELECT(粗扫首个顶层关键字;CTE 体内的写关键字出现在括号内,
    // 用"去括号后的首词"判定:逐层剥掉 WITH name AS ( ... ) 前缀)
    if upper.starts_with("WITH") {
        return with_top_is_select(s);
    }
    // EXPLAIN:带 ANALYZE(含括号选项 EXPLAIN (ANALYZE) DELETE)会真实执行内层语句。
    // 剥掉选项 token(平衡括号块/ANALYZE/VERBOSE/COSTS/BUFFERS/TIMING/SUMMARY/
    // FORMAT xxx)后对内层语句递归校验
    if upper.starts_with("EXPLAIN") {
        let mut inner = s["EXPLAIN".len()..].trim_start();
        loop {
            let up = inner.to_ascii_uppercase();
            let up = up.trim_start();
            let up_trim = inner.trim_start();
            if up_trim.starts_with('(') {
                // 剥平衡括号块(选项列表)
                let mut d = 0usize;
                let mut closed = None;
                for (i, b) in up_trim.bytes().enumerate() {
                    match b {
                        b'(' => d += 1,
                        b')' => {
                            d -= 1;
                            if d == 0 {
                                closed = Some(i + 1);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                match closed {
                    Some(c) => inner = up_trim[c..].trim_start(),
                    None => return false, // 括号不平衡,保守拒绝
                }
                continue;
            }
            let mut hit = false;
            // QUERY PLAN 是 SQLite 的 EXPLAIN 语法(只列计划不执行)
            if up.starts_with("QUERY PLAN") {
                inner = up_trim[10..].trim_start();
                continue;
            }
            for opt in ["ANALYZE", "ANALYSE", "VERBOSE", "COSTS", "BUFFERS", "TIMING", "SUMMARY"] {
                if up.starts_with(opt) {
                    let nxt = up_trim[opt.len()..].chars().next();
                    if nxt.map(|c| c.is_whitespace()).unwrap_or(true) {
                        inner = up_trim[opt.len()..].trim_start();
                        hit = true;
                        break;
                    }
                }
            }
            if hit {
                continue;
            }
            if up.starts_with("FORMAT") {
                // FORMAT xxx(剥词)
                let mut it = up_trim.split_whitespace();
                it.next();
                match it.next() {
                    Some(_) => {
                        let consumed: usize = up_trim
                            .split_whitespace()
                            .take(2)
                            .map(|w| w.len() + 1)
                            .sum::<usize>()
                            .saturating_sub(1);
                        inner = up_trim[consumed..].trim_start();
                        continue;
                    }
                    None => return false,
                }
            }
            break;
        }
        return is_readonly_sql(inner);
    }
    // 词边界:showcase/selection/description 之类表名不能被当关键字前缀
    let kw = |k: &str| {
        upper == k
            || (upper.starts_with(k)
                && upper[k.len()..]
                    .chars()
                    .next()
                    .map(|c| !c.is_alphanumeric() && c != '_')
                    .unwrap_or(false))
    };
    if kw("SELECT") {
        // SELECT ... INTO 是写:MySQL INTO OUTFILE/DUMPFILE 写文件、PG INTO 建表。
        // 仅放行 INTO @var(会话变量赋值,不落库)
        let uw = upper;
        let mut idx = 6usize;
        while let Some(p) = uw[idx..].find(" INTO ") {
            let after = uw[idx + p + 6..]
                .trim_start()
                .chars()
                .next()
                .unwrap_or(' ');
            if after != '@' {
                return false;
            }
            idx += p + 6;
        }
        return true;
    }
    if kw("SHOW") || kw("DESC") {
        return true;
    }
    // PRAGMA:仅放行查询型。`PRAGMA x = v` 与函数形式 `PRAGMA x(v)` 都是写;
    // 查询型函数(table_info(x) 等)走白名单
    if upper.starts_with("PRAGMA") {
        if upper.contains('=') {
            return false;
        }
        const QUERY_PRAGMAS: &[&str] = &[
            "TABLE_INFO", "TABLE_LIST", "INDEX_LIST", "INDEX_INFO", "INDEX_XINFO",
            "FOREIGN_KEY_LIST", "DATABASE_LIST", "COMPILE_OPTIONS", "FUNCTION_LIST",
            "MODULE_LIST", "PRAGMA_LIST", "COLLATION_LIST",
        ];
        if let Some(open) = upper.find('(') {
            let name = upper[6..open].trim().trim_end_matches('.');
            let name = name.rsplit('.').next().unwrap_or(name).trim();
            return QUERY_PRAGMAS.contains(&name);
        }
        return true;
    }
    false
}

/// 剥掉 `WITH name [(cols)] AS ( ... ), ...` 前缀后,顶层语句是否为 SELECT
fn with_top_is_select(s: &str) -> bool {
    let mut rest = s.trim_start();
    loop {
        let mut r = rest.strip_prefix("WITH").unwrap_or(rest).trim_start();
        // 修饰词:RECURSIVE / [NOT] MATERIALIZED 在名字前
        loop {
            let up = r.to_ascii_uppercase();
            if up.starts_with("RECURSIVE") && r[9..].starts_with(char::is_whitespace) {
                r = r[9..].trim_start();
            } else if up.starts_with("NOT MATERIALIZED") {
                r = r[16..].trim_start();
            } else if up.starts_with("MATERIALIZED") && r[12..].starts_with(char::is_whitespace) {
                r = r[12..].trim_start();
            } else {
                break;
            }
        }
        // 名字(可带列清单)
        let after_name = match r.find(|c: char| c == '(' || c.is_whitespace()) {
            Some(0) => return false, // WITH( 直接触发键?非标准,保守拒绝
            Some(i) => &r[i..],
            None => return false,
        };
        let after_name = after_name.trim_start();
        // 可选列清单 name(a,b) AS
        let after_name = if after_name.starts_with('(') {
            match skip_balanced(after_name) {
                Some((i, _)) => after_name[i..].trim_start(),
                None => return false,
            }
        } else {
            after_name
        };
        let after_as = match after_name.strip_prefix("AS") {
            Some(a) => a.trim_start(),
            // 没到 AS:可能还是名字的一部分,无法推进,保守拒绝
            None => return false,
        };
        // PG:AS 与括号之间可带 [NOT] MATERIALIZED
        let au = after_as.to_ascii_uppercase();
        let after_as = if au.starts_with("NOT MATERIALIZED") {
            after_as[16..].trim_start()
        } else if au.starts_with("MATERIALIZED") && after_as[12..].starts_with(char::is_whitespace) {
            after_as[12..].trim_start()
        } else {
            after_as
        };
        if !after_as.starts_with('(') {
            return false;
        }
        // 跳过匹配的括号对(引号/注释感知:字符串里的 ')' 不能配平)
        let Some((end, _)) = skip_balanced(after_as) else { return false };
        // PG 数据修改 CTE:AS ( INSERT/UPDATE/DELETE/MERGE ... ) 顶层是 SELECT 也会真实写入;
        // 嵌套 WITH x AS (WITH d AS (DELETE..) SELECT..) SELECT 同理——递归判定
        let body_head = after_as[1..end - 1].trim_start();
        let first_word: String = body_head
            .chars()
            .take_while(|c| c.is_ascii_alphabetic())
            .collect::<String>()
            .to_ascii_uppercase();
        if first_word == "WITH" {
            if !with_top_is_select(body_head) {
                return false;
            }
        } else if matches!(
            first_word.as_str(),
            "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "REPLACE" | "CREATE" | "DROP" | "ALTER"
        ) {
            return false;
        }
        let tail = after_as[end..].trim_start();
        if tail.starts_with(',') {
            rest = tail[1..].trim_start();
            // 下一段还是 name AS ( ... ),继续剥
            continue;
        }
        return tail.to_ascii_uppercase().starts_with("SELECT");
    }
}

/// 从 `(...` 开头的串里跳过首个平衡括号对(跳过字符串字面量与注释)。
/// 返回 (闭合括号后的字节偏移, 闭合括号内不含的区间),配不平返回 None
fn skip_balanced(s: &str) -> Option<(usize, ())> {
    let b = s.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            if c == b'\\' && (q == b'\'' || q == b'"') {
                i += 2; // MySQL 反斜杠转义
                continue;
            }
            if c == q {
                if b.get(i + 1) == Some(&q) {
                    i += 2; // 双写引号转义
                    continue;
                }
                quote = None;
            }
        } else {
            match c {
                b'\'' | b'"' | b'`' => quote = Some(c),
                b'-' if b.get(i + 1) == Some(&b'-') => {
                    // 行注释
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                    continue;
                }
                b'/' if b.get(i + 1) == Some(&b'*') => {
                    match s[i + 2..].find("*/") {
                        Some(p) => {
                            i += p + 4;
                            continue;
                        }
                        None => return None,
                    }
                }
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some((i + 1, ()));
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableMeta {
    pub name: String,
    /// table | view
    pub kind: String,
    /// 触发器所属表(PG 的 DROP TRIGGER 必须带 ON <表>;其余为 None)
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDef {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    /// PRI / UNI / MUL / ""
    pub key: String,
    pub default: Option<String>,
    pub extra: String,
    pub comment: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexDef {
    pub name: String,
    pub columns: String,
    pub unique: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TableStructure {
    pub columns: Vec<ColumnDef>,
    pub indexes: Vec<IndexDef>,
    pub ddl: String,
}

/// 扁平字符串池行存储:替代 `Vec<Vec<Option<String>>>`,把 5 万行×20 列的内存放大
/// 从 4.5x(56MB)压到 ~1.6x(~20MB),并消灭百万次小块 malloc/free。
///
/// 布局:
/// - `buf`:一整块连续 UTF-8 文本,存所有非 NULL 单元格
/// - `cells`:每格 `(start, len)`,`len == u32::MAX` 表示 NULL
/// - `row_starts`:每行在 `cells` 中的起始下标(长度 = 行数 + 1,哨兵末尾 = cells.len())
// 注意:不 derive PartialEq——set_cell 会把新值追加进 buf 尾部、旧值留成死空间,
// 两个内容相同的 store 会因 buf/槽位不同而"假不等"。等价比较走手写实现(逐格比内容)
#[derive(Debug, Clone)]
pub struct RowStore {
    buf: String,
    cells: Vec<(u32, u32)>,
    row_starts: Vec<u32>,
}

const NULL_LEN: u32 = u32::MAX;

impl Default for RowStore {
    fn default() -> Self {
        Self::new()
    }
}

impl RowStore {
    pub fn new() -> Self {
        Self {
            buf: String::new(),
            cells: Vec::new(),
            row_starts: vec![0],
        }
    }

    pub fn with_capacity(rows: usize, cols: usize) -> Self {
        let mut row_starts = Vec::with_capacity(rows + 1);
        row_starts.push(0);
        Self {
            buf: String::new(),
            cells: Vec::with_capacity(rows.saturating_mul(cols)),
            row_starts,
        }
    }

    pub fn len(&self) -> usize {
        self.row_starts.len().saturating_sub(1)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 开始写入新的一行(配合 `push_cell` / `end_row` 使用,主执行路径零中间分配)
    #[inline]
    pub fn push_cell(&mut self, val: Option<&str>) {
        match val {
            None => self.cells.push((0, NULL_LEN)),
            Some(s) => {
                let start = self.buf.len() as u32;
                let len = s.len() as u32;
                self.buf.push_str(s);
                self.cells.push((start, len));
            }
        }
    }

    /// 写入格式化值到当前行(直接写进连续缓冲,零临时 String 分配)
    #[inline]
    pub fn push_display(&mut self, v: impl std::fmt::Display) {
        use std::fmt::Write;
        let start = self.buf.len() as u32;
        let _ = write!(&mut self.buf, "{v}");
        let len = (self.buf.len() as u32) - start;
        self.cells.push((start, len));
    }

    /// 结束当前行(把 `cells.len()` 记为下一行起点)
    #[inline]
    pub fn end_row(&mut self) {
        self.row_starts.push(self.cells.len() as u32);
    }

    /// 追加一整行(兼容次要路径与测试)
    pub fn push_row<I, S>(&mut self, row: I)
    where
        I: IntoIterator<Item = Option<S>>,
        S: AsRef<str>,
    {
        for cell in row {
            self.push_cell(cell.as_ref().map(|s| s.as_ref()));
        }
        self.end_row();
    }

    /// 从旧格式 `Vec<Vec<Option<String>>>` 转换(测试/次要路径)
    pub fn from_vecs(rows: Vec<Vec<Option<String>>>) -> Self {
        let cols = rows.first().map(|r| r.len()).unwrap_or(0);
        let mut s = Self::with_capacity(rows.len(), cols);
        for r in rows {
            s.push_row(r);
        }
        s
    }

    /// 转为旧格式 `Vec<Vec<Option<String>>>`(仅在需要移交 TableTab 等小页数据时使用)
    pub fn to_vecs(&self) -> Vec<Vec<Option<String>>> {
        (0..self.len()).map(|r| self.row_to_vec(r)).collect()
    }

    #[inline]
    pub fn row_len(&self, row: usize) -> usize {
        if row >= self.len() {
            return 0;
        }
        (self.row_starts[row + 1] - self.row_starts[row]) as usize
    }

    #[inline]
    pub fn cell(&self, row: usize, col: usize) -> Option<&str> {
        if row >= self.len() {
            return None;
        }
        let s = self.row_starts[row] as usize;
        let e = self.row_starts[row + 1] as usize;
        let idx = s + col;
        if idx >= e {
            return None;
        }
        let (start, len) = self.cells[idx];
        if len == NULL_LEN {
            None
        } else {
            let st = start as usize;
            Some(&self.buf[st..st + len as usize])
        }
    }

    /// 原地更新单个单元格(行内编辑用:新值追加到 buf 尾部并更新槽位,O(1))
    pub fn set_cell(&mut self, row: usize, col: usize, val: Option<&str>) -> bool {
        if row >= self.len() {
            return false;
        }
        let s = self.row_starts[row] as usize;
        let e = self.row_starts[row + 1] as usize;
        let idx = s + col;
        if idx >= e {
            return false;
        }
        self.cells[idx] = match val {
            None => (0, NULL_LEN),
            Some(v) => {
                let start = self.buf.len() as u32;
                let len = v.len() as u32;
                self.buf.push_str(v);
                (start, len)
            }
        };
        true
    }

    pub fn row_iter(&self, row: usize) -> impl Iterator<Item = Option<&str>> + '_ {
        let (s, e) = if row < self.len() {
            (self.row_starts[row] as usize, self.row_starts[row + 1] as usize)
        } else {
            (0, 0)
        };
        self.cells[s..e].iter().map(|&(start, len)| {
            if len == NULL_LEN {
                None
            } else {
                let st = start as usize;
                Some(&self.buf[st..st + len as usize])
            }
        })
    }

    pub fn row_to_vec(&self, row: usize) -> Vec<Option<String>> {
        self.row_iter(row).map(|c| c.map(str::to_owned)).collect()
    }

    pub fn iter(&self) -> impl Iterator<Item = Vec<Option<&str>>> + '_ {
        (0..self.len()).map(|r| self.row_iter(r).collect())
    }

    pub fn first(&self) -> Option<Vec<Option<&str>>> {
        if self.is_empty() {
            None
        } else {
            Some(self.row_iter(0).collect())
        }
    }

    pub fn get(&self, row: usize) -> Option<Vec<Option<&str>>> {
        if row < self.len() {
            Some(self.row_iter(row).collect())
        } else {
            None
        }
    }

    pub fn first_cell(&self, col: usize) -> Option<&str> {
        self.cell(0, col)
    }

    pub fn truncate(&mut self, len: usize) {
        if len < self.len() {
            let cells_end = self.row_starts[len] as usize;
            self.cells.truncate(cells_end);
            self.row_starts.truncate(len + 1);
        }
    }
}

/// 按内容比较:逐格比 cell(),忽略 buf 里的死空间(set_cell 追加产生)与槽位起点的差异。
/// derive 出来的相等会把"编辑过但值相同"的 store 误判为不等
impl PartialEq for RowStore {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && (0..self.len()).all(|r| {
                self.row_len(r) == other.row_len(r)
                    && (0..self.row_len(r)).all(|c| self.cell(r, c) == other.cell(r, c))
            })
    }
}

impl Eq for RowStore {}

impl From<Vec<Vec<Option<String>>>> for RowStore {
    fn from(rows: Vec<Vec<Option<String>>>) -> Self {
        Self::from_vecs(rows)
    }
}

impl FromIterator<Vec<Option<String>>> for RowStore {
    fn from_iter<T: IntoIterator<Item = Vec<Option<String>>>>(iter: T) -> Self {
        let mut s = Self::new();
        for row in iter {
            s.push_row(row);
        }
        s
    }
}

impl Serialize for RowStore {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(Some(self.len()))?;
        for r in 0..self.len() {
            let row: Vec<Option<&str>> = self.row_iter(r).collect();
            seq.serialize_element(&row)?;
        }
        seq.end()
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecResult {
    /// 为空表示非查询语句(INSERT/UPDATE/...)
    pub columns: Vec<String>,
    /// Arc 共享:执行端构建完包 Arc,克隆 ExecResult/导出过桥只动引用计数——
    /// 大结果集(RowStore 的 buf 可达几十 MB)此前整份 memcpy
    pub rows: std::sync::Arc<RowStore>,
    pub affected: u64,
    pub truncated: bool,
    pub elapsed_ms: u64,
    /// 各列的类型名,与 `columns` 等长;来源是服务端自报(MySQL 列类型码 /
    /// PG 类型 OID / SQL Server TDS 类型 / ClickHouse meta.type / 插件可选
    /// `columnTypes`)。SQLite 只有表列有声明类型,表达式列按实际值推断;
    /// 驱动给不出类型的列为空串。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub column_types: Vec<String>,
}

impl ExecResult {
    /// 第 `i` 列的类型名;越界或驱动没给出时为空串
    pub fn column_type(&self, i: usize) -> &str {
        self.column_types.get(i).map(String::as_str).unwrap_or("")
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectResult {
    pub version: String,
}

pub enum Backend {
    Sqlite(rusqlite::Connection),
    /// DuckDB 引擎已分离为驱动插件(sidecar,批次126);载体换插件会话,
    /// 方言/SQL 语义仍在 core 的各 Backend::DuckDB 臂
    DuckDB(crate::plugins::DriverSession),
    MySql(MySqlPool),
    Pg(PgPool),
    Redis(RedisState),
    #[cfg(feature = "heavy-mw")]
    Mongo(MongoState),
    Mssql(MssqlState),
    ClickHouse(ClickHouseState),
    #[cfg(feature = "heavy-mw")]
    Kafka(crate::kafka::KafkaState),
    Rabbit(crate::rabbit::RabbitState),
    #[cfg(feature = "heavy-mw")]
    Mqtt(crate::mqtt::MqttState),
    /// 配置中心三件(Nacos/Consul/Etcd)共用一个 KV 后端
    Kv(crate::kv::KvState),
    /// 驱动插件(sidecar 子进程;数据库语义由插件 agent 解释)
    Plugin(crate::plugins::DriverSession),
}

/// ClickHouse 连接:HTTP 接口(8123;reqwest 自带连接池)
pub struct ClickHouseState {
    /// 形如 http://host:8123(host 栏粘 http(s):// 开头时整体作 base)
    pub base: String,
    /// (user, password);匿名时 None
    pub auth: Option<(String, String)>,
    pub http: reqwest::Client,
}

/// SQL Server 连接(具体流类型太长,别名收敛)
pub type MssqlClient = tiberius::Client<
    tokio_util::compat::Compat<tokio::net::TcpStream>,
>;

/// SQL Server:连接池(3 条会话轮发,同 PG 模式)
pub struct MssqlState {
    pub clients: Vec<tokio::sync::Mutex<MssqlClient>>,
    pub next: std::sync::atomic::AtomicUsize,
    /// 各连接当前的默认库(与 clients 等长;None = 未知,取用前先对齐)
    pub cur_db: Vec<std::sync::Mutex<Option<String>>>,
    /// 连接配置里的默认库(建连时问服务器记下):会话库清空后回到它
    pub default_db: Option<String>,
    /// 会话库 = 界面上选中的库。不带库名的语句在连接的默认库里解析,池里的连接
    /// 又是轮发的,所以取连接时要把默认库对齐过去,否则会落到别的库
    pub session_db: Option<String>,
}

/// 服务器会话(MySQL processlist / PG pg_stat_activity 行)
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: String,
    pub user: String,
    pub host: String,
    pub db: Option<String>,
    pub command: String,
    pub time_secs: i64,
    pub state: String,
    pub query: String,
}

/// MongoDB 连接状态(驱动自带连接池与重连)
#[cfg(feature = "heavy-mw")]
pub struct MongoState {
    pub client: mongodb::Client,
    /// count_rows 等无库参数的调用从结构加载时记住的当前库
    pub cur_db: tokio::sync::Mutex<Option<String>>,
}

/// Redis 连接状态:ConnectionManager 自动重连(MultiplexedConnection 的驱动任务出错即终止,不重连——
/// 此前每条命令新建一次 TCP 连接)
pub struct RedisState {
    pub(crate) client: redis::Client,
    pub(crate) con: tokio::sync::Mutex<Option<redis::aio::ConnectionManager>>,
    /// 操作串行锁:共享连接上 SELECT+命令必须成对执行,
    /// 否则两个 db 的标签页并发时 SELECT 会交错到错误的 db
    pub(crate) op_lock: tokio::sync::Mutex<()>,
}

/// PostgreSQL 连接池:多条会话轮发,单会话内的串行不再阻塞其他标签页
pub struct PgPool {
    pub(crate) clients: Vec<std::sync::Arc<tokio_postgres::Client>>,
    pub(crate) next: std::sync::atomic::AtomicUsize,
    pub(crate) session_db: Option<String>,
    /// 每个槽位已应用的 search_path(与 clients 一一对应)
    pub(crate) applied: Vec<Option<String>>,
    /// 最近 checkout 会话的 backend pid(取消用)
    pub(crate) running_pid: std::sync::Arc<std::sync::atomic::AtomicU32>,
    /// 查询代数戳(与 CancelState.gen 同源 Arc)
    pub(crate) gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

/// MySQL 连接池 + 会话库上下文(每次取连接自动 USE 恢复)
pub struct MySqlPool {
    pub(crate) pool: mysql_async::Pool,
    pub(crate) session_db: Option<String>,
    /// 最近一次取用连接的会话 ID(KILL QUERY 用)
    pub(crate) running_id: std::sync::atomic::AtomicU64,
    /// 查询代数戳(与 CancelState.gen 同源 Arc)
    pub(crate) gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

/// SQL 写操作分档(MCP 三档权限):None=只读;Some("dml")=DML;Some("ddl")=DDL/其他写。
/// WITH/EXPLAIN 内层写语句由 is_readonly_sql 判定后,此处按裸首词粗分——
/// WITH 写 CTE 保守归 ddl(safe_write 拒,high_risk 放)。
pub fn sql_write_kind(sql: &str) -> Option<&'static str> {
    if is_readonly_sql(sql) {
        return None;
    }
    let upper = sql.trim_start().to_ascii_uppercase();
    let kw = |k: &str| {
        upper.starts_with(k)
            && upper[k.len()..]
                .chars()
                .next()
                .map(|c| !c.is_alphanumeric() && c != '_')
                .unwrap_or(false)
    };
    if kw("INSERT") || kw("UPDATE") || kw("DELETE") || kw("REPLACE") {
        Some("dml")
    } else {
        Some("ddl")
    }
}

/// 从 USE / SET search_path 语句提取库名
pub fn extract_use_db(sql: &str) -> Option<String> {
    // 扫全部语句取最后一次 USE/SET search_path(此前只看整串前缀,
    // `SELECT 1; USE other` 的库切换不进会话记忆 → 连接池各连接库漂移)
    let mut last = None;
    for stmt in crate::exec::split_statements(sql) {
        if let Some(db) = extract_use_db_single(&stmt) {
            last = Some(db);
        }
    }
    last
}

fn extract_use_db_single(sql: &str) -> Option<String> {
    let s = sql.trim();
    // ascii 小写化保证与原文等长:Unicode to_lowercase('İ'→3字节)会让后续
    // find 的字节偏移错位,拿去切原串可落在多字节字符中间 → panic
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("use ") {
        let rest = s[4..].trim();
        if let (Some(a), Some(b)) = (rest.find('`'), rest.get(1..).and_then(|r| r.find('`').map(|i| i + 1))) {
            if a < b {
                return Some(rest[a + 1..b].to_string());
            }
        }
        let word = rest.split_whitespace().next().unwrap_or("").trim_matches(';');
        // SQL Server 的 [db] / "db" 引注:取出来的是库名本身
        let name = word
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_start_matches('"')
            .trim_end_matches('"');
        return (!name.is_empty()).then(|| name.to_string());
    }
    if lower.starts_with("set search_path") {
        // 按词边界找 TO 或 =(此前 find("to") 会命中 "todos" 之类的子串)
        let sep = lower
            .find(" to ")
            .map(|i| (i, 4))
            .or_else(|| lower.find('=').map(|i| (i, 1)));
        if let Some((i, w)) = sep {
            let rest = s[i + w..].trim();
            let end = rest.find(',').unwrap_or(rest.len());
            return Some(
                rest[..end]
                    .trim()
                    .trim_matches('"')
                    .trim_matches(';')
                    .to_string(),
            );
        }
    }
    None
}

pub struct LiveConn {
    pub info: ConnInfo,
    pub backend: Backend,
}

/// 取消查询所需的目标信息(独立于执行锁:正在跑的查询不会阻塞取消)
#[derive(Clone)]
pub struct CancelState {
    pub db_type: DbType,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub database: Option<String>,
    /// MySQL 当前会话 ID(KILL QUERY 用)
    pub mysql_id: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// PG 当前会话的 backend pid
    pub pg_pid: std::sync::Arc<std::sync::atomic::AtomicU32>,
    /// 查询代数戳:每次开始查询递增;取消侧核对代数防止旧 KILL 误伤新查询
    pub gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl CancelState {
    pub fn new(info: &ConnInfo, pg_pid: std::sync::Arc<std::sync::atomic::AtomicU32>) -> Self {
        Self {
            db_type: info.db_type,
            host: info.host.clone(),
            port: info.port,
            user: info.user.clone(),
            password: info.password.clone(),
            database: info.database.clone(),
            mysql_id: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            pg_pid,
            gen: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }
}

/// 单个连接条目:执行与取消通道分离(运行中的查询只持有 live 锁)
pub struct ConnEntry {
    pub live: std::sync::Arc<tokio::sync::Mutex<LiveConn>>,
    pub cancel: std::sync::Arc<CancelState>,
}

#[derive(Default)]
pub struct AppState {
    conns: Mutex<HashMap<String, Arc<ConnEntry>>>,
}

impl AppState {
    pub fn insert(&self, live: LiveConn, cancel: std::sync::Arc<CancelState>) {
        let id = live.info.id.clone();
        self.conns.lock().unwrap().insert(
            id,
            Arc::new(ConnEntry {
                live: std::sync::Arc::new(tokio::sync::Mutex::new(live)),
                cancel,
            }),
        );
    }

    pub fn remove(&self, id: &str) -> Option<Arc<ConnEntry>> {
        self.conns.lock().unwrap().remove(id)
    }

    /// 执行用的连接锁
    pub fn live(&self, id: &str) -> Option<Arc<tokio::sync::Mutex<LiveConn>>> {
        self.conns.lock().unwrap().get(id).map(|e| e.live.clone())
    }

    /// 取消通道(轻锁,运行中查询也不阻塞读取)
    pub fn cancel(&self, id: &str) -> Option<Arc<CancelState>> {
        self.conns.lock().unwrap().get(id).map(|e| e.cancel.clone())
    }

}

pub fn es<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[cfg(test)]
mod readonly_tests {
    use super::*;

    /// ExecResult.rows 是 Arc 共享:克隆是浅拷贝(引用计数),大结果集
    /// (buf 可达几十 MB)不再整份 memcpy——此前导出/流转的克隆都是深拷贝
    #[test]
    fn exec_result_clone_shares_rows() {
        let r = ExecResult {
            columns: vec!["a".into()],
            rows: std::sync::Arc::new(
                vec![vec![Some("x".into())], vec![Some("y".into())]].into(),
            ),
            affected: 0,
            truncated: false,
            elapsed_ms: 1,
            column_types: vec![],
        };
        let c = r.clone();
        assert!(
            std::sync::Arc::ptr_eq(&r.rows, &c.rows),
            "克隆应共享同一 RowStore"
        );
        assert_eq!(c.rows.cell(1, 0), Some("y"));
        // Arc 两侧都持有引用;clone 掉一份后数据仍在
        drop(r);
        assert_eq!(c.rows.cell(0, 0), Some("x"));
    }

    #[test]
    fn sql_write_kind_tiers() {
        assert_eq!(sql_write_kind("SELECT * FROM t"), None);
        assert_eq!(sql_write_kind("SHOW TABLES"), None);
        assert_eq!(sql_write_kind("INSERT INTO t VALUES(1)"), Some("dml"));
        assert_eq!(sql_write_kind("update t set a=1"), Some("dml"));
        assert_eq!(sql_write_kind("DELETE FROM t"), Some("dml"));
        assert_eq!(sql_write_kind("REPLACE INTO t VALUES(1)"), Some("dml"));
        assert_eq!(sql_write_kind("CREATE TABLE t(a int)"), Some("ddl"));
        assert_eq!(sql_write_kind("DROP TABLE t"), Some("ddl"));
        assert_eq!(sql_write_kind("ALTER TABLE t ADD c int"), Some("ddl"));
        assert_eq!(sql_write_kind("TRUNCATE TABLE t"), Some("ddl"));
        // 写型 CTE 保守归 ddl(safe_write 拒)
        assert_eq!(sql_write_kind("WITH x AS (SELECT 1) DELETE FROM t"), Some("ddl"));
        // 前缀词不算(inserts 表名)
        assert_eq!(sql_write_kind("SELECT * FROM inserts"), None);
    }

    #[test]
    fn readonly_allows_reads() {
        assert!(is_readonly_sql("SELECT * FROM t"));
        assert!(is_readonly_sql("  select 1"));
        assert!(is_readonly_sql("SHOW TABLES"));
        assert!(is_readonly_sql("DESC t"));
        assert!(is_readonly_sql("EXPLAIN SELECT * FROM t"));
        assert!(is_readonly_sql("PRAGMA table_info(t)"));
        // 纯读 CTE
        assert!(is_readonly_sql("WITH x AS (SELECT 1) SELECT * FROM x"));
    }

    #[test]
    fn readonly_blocks_writes() {
        assert!(!is_readonly_sql("DELETE FROM t"));
        assert!(!is_readonly_sql("UPDATE t SET a=1"));
        // EXPLAIN ANALYZE 会真实执行
        assert!(!is_readonly_sql("EXPLAIN ANALYZE DELETE FROM t"));
        // 数据修改 CTE:顶层 SELECT 也写入
        assert!(!is_readonly_sql("WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d"));
        assert!(!is_readonly_sql("WITH x AS (SELECT 1) DELETE FROM t"));
        // PRAGMA 赋值是写
        assert!(!is_readonly_sql("PRAGMA user_version = 5"));
        // 词边界:showcase/withdraw 不是关键字
        assert!(!is_readonly_sql("showcase"));
        assert!(!is_readonly_sql("withdraw from danger"));
    }

    #[test]
    fn extract_use_variants() {
        assert_eq!(extract_use_db("USE `shop`;"), Some("shop".into()));
        assert_eq!(extract_use_db("use shop"), Some("shop".into()));
        // "to" 子串不再误命中(search_path = todos)
        assert_eq!(
            extract_use_db("SET search_path = todos"),
            Some("todos".into())
        );
        assert_eq!(
            extract_use_db("SET search_path TO \"pub\""),
            Some("pub".into())
        );
        assert_eq!(extract_use_db("SELECT 1"), None);
        // SQL Server 的引注写法取库名本身;空库名不当作切换
        assert_eq!(extract_use_db("USE [e2e_mssql]"), Some("e2e_mssql".into()));
        assert_eq!(extract_use_db("USE \"e2e_mssql\";"), Some("e2e_mssql".into()));
        assert_eq!(extract_use_db("USE ;"), None);
    }
}

#[cfg(test)]
mod readonly_bypass_tests {
    use super::*;

    #[test]
    fn explain_option_forms_blocked() {
        assert!(!is_readonly_sql("EXPLAIN (ANALYZE) DELETE FROM t"));
        assert!(!is_readonly_sql("EXPLAIN VERBOSE ANALYZE DELETE FROM t"));
        assert!(!is_readonly_sql("EXPLAIN ANALYZE DELETE FROM t"));
        assert!(is_readonly_sql("EXPLAIN SELECT 1"));
        assert!(is_readonly_sql("EXPLAIN (COSTS) SELECT 1"));
    }

    #[test]
    fn cte_string_literal_not_confused() {
        // 字符串里的 ')' 不能让括号提前配平
        assert!(!is_readonly_sql(
            "WITH x AS (SELECT ') SELECT 1' AS c) DELETE FROM t"
        ));
        assert!(is_readonly_sql("WITH x AS (SELECT 1 AS c) SELECT * FROM x"));
    }

    #[test]
    fn nested_write_cte_blocked() {
        assert!(!is_readonly_sql(
            "WITH x AS (WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d) SELECT 1"
        ));
    }

    #[test]
    fn recursive_and_materialized_allowed() {
        assert!(is_readonly_sql(
            "WITH RECURSIVE c AS (SELECT 1) SELECT * FROM c"
        ));
        assert!(is_readonly_sql("WITH x AS MATERIALIZED (SELECT 1) SELECT * FROM x"));
        assert!(is_readonly_sql("WITH x(a, b) AS (SELECT 1, 2) SELECT * FROM x"));
    }

    #[test]
    fn select_into_blocked() {
        assert!(!is_readonly_sql("SELECT * FROM t INTO OUTFILE '/tmp/x'"));
        assert!(!is_readonly_sql("SELECT * INTO newt FROM t"));
        assert!(is_readonly_sql("SELECT c INTO @v FROM t"));
        assert!(is_readonly_sql("SELECT 1"));
    }

    #[test]
    fn pragma_function_form_blocked() {
        assert!(!is_readonly_sql("PRAGMA journal_mode(WAL)"));
        assert!(!is_readonly_sql("PRAGMA user_version(5)"));
        assert!(is_readonly_sql("PRAGMA table_info(t)"));
        assert!(is_readonly_sql("PRAGMA user_version"));
    }
}

#[cfg(test)]
mod ssh_tests {
    use super::*;

    #[test]
    fn ssh_config_serde_compat() {
        // 旧 connections.json 没有 ssh 字段:反序列化必须成功且为 None
        let old = r#"{"id":"c1","name":"x","dbType":"mysql","host":"h","port":3306,"user":"u","password":null,"database":null,"filePath":null,"color":null,"readOnly":false}"#;
        let info: ConnInfo = serde_json::from_str(old).unwrap();
        assert!(info.ssh.is_none(), "旧配置无 ssh 字段应为 None");
        // 往返
        let info2 = ConnInfo {
            ssh: Some(SshConfig {
                host: "bastion".into(),
                port: 22,
                user: "ops".into(),
                password: Some("pw".into()),
                key_path: Some("~/.ssh/id_ed25519".into()),
            }),
            ..info
        };
        let json = serde_json::to_string(&info2).unwrap();
        assert!(json.contains("\"ssh\""));
        let back: ConnInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(back.ssh, info2.ssh);
        // 端口缺省 22
        let p2: SshConfig = serde_json::from_str(r#"{"host":"b","user":"u"}"#).unwrap();
        assert_eq!(p2.port, 22);
    }
}

#[cfg(test)]
mod use_db_tests {
    use super::extract_use_db;

    /// USE 出现在任意语句位置都要进会话记忆(取最后一次)
    #[test]
    fn use_anywhere_tracked() {
        assert_eq!(
            extract_use_db("SELECT database(); USE other_db;"),
            Some("other_db".into())
        );
        assert_eq!(extract_use_db("USE a; USE b;"), Some("b".into()));
        assert_eq!(extract_use_db("SELECT 1"), None);
    }
}

#[cfg(test)]
mod caps_tests {
    use super::*;

    const ALL: [DbType; 15] = [
        DbType::Sqlite,
        DbType::DuckDB,
        DbType::MySql,
        DbType::Postgres,
        DbType::Redis,
        DbType::Mongo,
        DbType::Mssql,
        DbType::ClickHouse,
        DbType::Kafka,
        DbType::Rabbit,
        DbType::Mqtt,
        DbType::Plugin,
        DbType::Nacos,
        DbType::Consul,
        DbType::Etcd,
    ];

    /// 查询面 = SQL 型 + Redis 命令通道;中间件/配置中心/MongoDB 没有——
    /// 界面的「新建查询」入口、⌘T 的连接继承、查询页连接下拉都按这一位放行
    #[test]
    fn query_surface_is_sql_plus_redis() {
        for t in ALL {
            let want = matches!(
                t,
                DbType::Sqlite
                    | DbType::DuckDB
                    | DbType::MySql
                    | DbType::Postgres
                    | DbType::Mssql
                    | DbType::ClickHouse
                    | DbType::Plugin
                    | DbType::Redis
            );
            assert_eq!(t.has_query_surface(), want, "{t:?}");
        }
    }

    /// 整库备份:MySQL/PG/SQLite + SQL Server(批次123 补齐方言:方括号引注/
    /// OFFSET-FETCH 分页/OBJECT_DEFINITION 原文 DDL/IDENTITY_INSERT)
    #[test]
    fn backup_dialects() {
        for t in ALL {
            let want = matches!(
                t,
                DbType::MySql | DbType::Postgres | DbType::Sqlite | DbType::Mssql
            );
            assert_eq!(t.caps().backup, want, "{t:?}");
        }
    }

    /// 批次120 的能力位放开:SQL Server 补会话面板(KILL 断会话语义),
    /// ClickHouse 补索引列表(键+跳数索引)与建表语句(SHOW CREATE TABLE)。
    /// 锁住不回退,也锁住其余差异位不被顺手带开
    #[test]
    fn sessions_and_indexes_unlocked_in_batch120() {
        let m = DbType::Mssql.caps();
        assert!(m.sessions, "SQL Server 应有会话面板");
        // 批次123:传输与备份也放开了;取消/存表仍无
        assert!(m.transfer && m.backup, "SQL Server 应有传输与备份");
        // 取消不做的原因:SQL Server 没有 KILL QUERY(语句级中断,MySQL/PG 的
        // 取消等价物);KILL 整会话会断掉连接池里的连接,tiberius 池没有逐槽
        // 重建机制——做了就是把"取消查询"变成"杀掉自己的连接"
        assert!(!m.cancel && !m.save_result, "SQL Server 取消/存表仍无");
        let ch = DbType::ClickHouse.caps();
        assert!(ch.indexes && ch.ddl, "ClickHouse 应有索引列表与建表语句");
        assert!(!ch.sessions && !ch.cancel && !ch.transfer, "ClickHouse 其余差异位不变");
        // MySQL/PG 仍是全量基线
        for t in [DbType::MySql, DbType::Postgres] {
            let c = t.caps();
            assert!(c.sessions && c.cancel && c.transfer && c.save_result && c.backup, "{t:?}");
        }
        // 批次124:文件库传输(SQLite↔SQLite / DuckDB↔DuckDB,同文件自传有防护);
        // 取消仍是 MySQL/PG 专属(SQLite/DuckDB 同步进程内执行没有取消语义);
        // Mongo 的传输=集合级文档通道,但同样没有取消
        for t in [DbType::Sqlite, DbType::DuckDB] {
            let c = t.caps();
            assert!(c.transfer, "{t:?} 应有文件库传输");
            assert!(!c.cancel && !c.sessions, "{t:?} 取消/会话仍无");
        }
        let mg = DbType::Mongo.caps();
        assert!(mg.transfer && !mg.sql, "Mongo: 文档迁移开、SQL 面仍关");
        assert!(!mg.cancel && !mg.sessions && !mg.backup, "Mongo 其余位不变");
        // 会话面板仍然只有这三家
        for t in ALL {
            let want = matches!(t, DbType::MySql | DbType::Postgres | DbType::Mssql);
            assert_eq!(t.caps().sessions, want, "{t:?}");
        }
        // 索引/DDL 基座对全部 SQL 型成立(Plugin 除外,由 agent 契约外置)
        for t in ALL {
            if matches!(t, DbType::Redis | DbType::Kafka | DbType::Rabbit | DbType::Mqtt
                | DbType::Nacos | DbType::Consul | DbType::Etcd | DbType::Mongo | DbType::Plugin) {
                continue;
            }
            let c = t.caps();
            assert!(c.indexes && c.ddl, "{t:?} 应有索引/DDL 基座");
        }
    }

    #[test]
    fn row_store_roundtrip_null_edit_and_json_compat() {
        let mut rs = RowStore::with_capacity(2, 3);
        rs.push_cell(Some("alpha"));
        rs.push_cell(None);
        rs.push_display(42);
        rs.end_row();
        rs.push_cell(Some("中文"));
        rs.push_cell(Some(""));
        rs.push_cell(None);
        rs.end_row();

        assert_eq!(rs.len(), 2);
        assert_eq!(rs.cell(0, 0), Some("alpha"));
        assert_eq!(rs.cell(0, 1), None);
        assert_eq!(rs.cell(0, 2), Some("42"));
        assert_eq!(rs.cell(1, 0), Some("中文"));
        assert_eq!(rs.cell(1, 1), Some(""));
        assert_eq!(rs.cell(1, 2), None);
        assert_eq!(rs.cell(2, 0), None);
        assert_eq!(rs.cell(0, 9), None);

        // JSON 序列化与旧 Vec<Vec<Option<String>>> 格式字节级一致
        let json = serde_json::to_string(&rs).unwrap();
        assert_eq!(json, r#"[["alpha",null,"42"],["中文","",null]]"#);

        // 原地编辑 + truncate
        assert!(rs.set_cell(0, 1, Some("edited")));
        assert_eq!(rs.cell(0, 1), Some("edited"));
        assert!(rs.set_cell(0, 0, None));
        assert_eq!(rs.cell(0, 0), None);
        rs.truncate(1);
        assert_eq!(rs.len(), 1);
        assert_eq!(rs.cell(1, 0), None);
    }
}

#[cfg(test)]
mod rowstore_eq_tests {
    use super::*;

    /// set_cell 会把新值追加进 buf 留死空间:内容相同的两个 store 必须判等(不能 derive)
    #[test]
    fn eq_ignores_dead_space_after_edit() {
        let a = RowStore::from_vecs(vec![vec![Some("x".into()), Some("y".into())]]);
        let mut b = RowStore::from_vecs(vec![vec![Some("orig".into()), Some("y".into())]]);
        assert!(b.set_cell(0, 0, Some("x")));
        assert_eq!(a, b, "编辑过但值相同的 store 应判等");
        assert!(b.set_cell(0, 0, None));
        let c = RowStore::from_vecs(vec![vec![None, Some("y".into())]]);
        assert_eq!(b, c, "改成 NULL 后应与 NULL 行判等");
        b.set_cell(0, 1, Some("z"));
        assert_ne!(b, c);
        // 行数/行长不同
        let d = RowStore::from_vecs(vec![vec![Some("x".into())]]);
        assert_ne!(a, d);
    }
}
