//! Redis 专用命令通道:键空间 / SCAN / 详情 / 删除 / SET / 原始命令
use crate::model::{es, Backend, ConnInfo, DbType};
use redis::aio::ConnectionManager;
use redis::AsyncCommands;

/// 命令句柄:Deref 到多路复用连接;持有期间独占串行锁
pub(crate) struct RedisHandle<'a> {
    pub con: ConnectionManager,
    _serialize: tokio::sync::MutexGuard<'a, ()>,
}

impl redis::aio::ConnectionLike for RedisHandle<'_> {
    fn req_packed_command<'a>(
        &'a mut self,
        cmd: &'a redis::Cmd,
    ) -> redis::RedisFuture<'a, redis::Value> {
        self.con.req_packed_command(cmd)
    }

    fn req_packed_commands<'a>(
        &'a mut self,
        cmd: &'a redis::Pipeline,
        offset: usize,
        count: usize,
    ) -> redis::RedisFuture<'a, Vec<redis::Value>> {
        self.con.req_packed_commands(cmd, offset, count)
    }

    fn get_db(&self) -> i64 {
        self.con.get_db()
    }
}

impl std::ops::Deref for RedisHandle<'_> {
    type Target = ConnectionManager;
    fn deref(&self) -> &Self::Target {
        &self.con
    }
}

impl std::ops::DerefMut for RedisHandle<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.con
    }
}

async fn get_con<'a>(backend: &'a mut Backend) -> Result<RedisHandle<'a>, String> {
    // ConnectionManager:驱动自动重连(MultiplexedConnection 出错即终止不重连,
    // Redis server 重启后所有操作会一直 "connection closed");
    // SELECT 影响该共享连接,先拿串行锁保证 SELECT+命令成对执行
    let Backend::Redis(rs) = backend else {
        return Err(i18n::t!("Not a Redis connection", "非 Redis 连接").into());
    };
    let serialize = rs.op_lock.lock().await;
    let mut guard = rs.con.lock().await;
    if let Some(con) = guard.as_ref() {
        return Ok(RedisHandle {
            con: con.clone(),
            _serialize: serialize,
        });
    }
    let con = redis::aio::ConnectionManager::new(rs.client.clone())
        .await
        .map_err(|e| i18n::tf!("Redis connection failed: {e}", "Redis 连接失败: {e}"))?;
    *guard = Some(con.clone());
    Ok(RedisHandle {
        con,
        _serialize: serialize,
    })
}

/// 键空间概览:有数据的 DB 列表
pub async fn databases(backend: &mut Backend) -> Result<Vec<(u8, u64)>, String> {
    let mut con = get_con(backend).await?;
    let info: String = redis::cmd("INFO").arg("keyspace").query_async(&mut con).await.map_err(es)?;
    let mut out = Vec::new();
    for line in info.lines() {
        if let Some(rest) = line.strip_prefix("db") {
            let mut parts = rest.splitn(2, ':');
            let idx: u8 = parts.next().unwrap_or("0").parse().unwrap_or(0);
            let meta = parts.next().unwrap_or("");
            let keys = meta
                .split(',')
                .find_map(|p| p.strip_prefix("keys="))
                .and_then(|v| v.parse().ok())
                .unwrap_or(0u64);
            out.push((idx, keys));
        }
    }
    if out.is_empty() {
        out.push((0, 0));
    }
    Ok(out)
}

/// SCAN 收集 keys(每次最多 count 个,返回新游标)
pub async fn scan_keys(
    backend: &mut Backend,
    db: u8,
    pattern: &str,
    cursor: u64,
    count: usize,
) -> Result<(u64, Vec<String>), String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    let (next, keys): (u64, Vec<String>) = redis::cmd("SCAN")
        .arg(cursor)
        .arg("MATCH")
        .arg(pattern)
        .arg("COUNT")
        .arg(count)
        .query_async(&mut con)
        .await
        .map_err(es)?;
    Ok((next, keys))
}

/// key 详情(类型/TTL/长度/内容预览)
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(Clone)]
pub struct RedisDetail {
    pub key_type: String,
    pub ttl: i64,
    pub len: u64,
    /// string 内容
    pub text: Option<String>,
    /// list/set/zset/hash 的成对内容
    pub pairs: Vec<(String, String)>,
}

pub async fn key_detail(
    backend: &mut Backend,
    db: u8,
    key: &str,
) -> Result<RedisDetail, String> {
    key_detail_page(backend, db, key, 0).await
}

/// 分页详情:offset>0 时仅对 list/zset 追加后续一页(len/ttl 不重拉)
pub async fn key_detail_page(
    backend: &mut Backend,
    db: u8,
    key: &str,
    offset: usize,
) -> Result<RedisDetail, String> {
    const PAGE: isize = 200;
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    if offset > 0 {
        // 追加页:按类型续拉一段(list 按下标,zset 按排名)
        let kt: String = redis::cmd("TYPE").arg(key).query_async(&mut con).await.map_err(es)?;
        let mut d = RedisDetail { key_type: kt.clone(), ttl: -1, len: 0, text: None, pairs: vec![] };
        match kt.as_str() {
            "list" => {
                let start = offset as isize;
                let items: Vec<String> = con
                    .lrange(key, start, start + PAGE - 1)
                    .await
                    .map_err(es)?;
                d.pairs = items.into_iter().map(|v| (String::new(), v)).collect();
            }
            "zset" => {
                let start = offset as isize;
                let items: Vec<(String, f64)> = con
                    .zrange_withscores(key, start, start + PAGE - 1)
                    .await
                    .map_err(es)?;
                d.pairs = items.into_iter().map(|(m, s)| (m, format!("{s}"))).collect();
            }
            _ => return Err(i18n::t!("This type does not support paging", "该类型不支持分页").into()),
        }
        return Ok(d);
    }
    let kt: String = redis::cmd("TYPE").arg(key).query_async(&mut con).await.map_err(es)?;
    let ttl: i64 = redis::cmd("TTL").arg(key).query_async(&mut con).await.map_err(es)?;
    let mut d = RedisDetail { key_type: kt.clone(), ttl, len: 0, text: None, pairs: vec![] };
    match kt.as_str() {
        "string" => {
            let v: Option<String> = con.get(key).await.map_err(es)?;
            d.len = v.as_deref().map(|s| s.len()).unwrap_or(0) as u64;
            d.text = v.map(|s| s.chars().take(50_000).collect());
        }
        "list" => {
            let items: Vec<String> = con.lrange(key, 0, PAGE - 1).await.map_err(es)?;
            d.len = redis::cmd("LLEN").arg(key).query_async(&mut con).await.map_err(es)?;
            d.pairs = items.into_iter().map(|v| (String::new(), v)).collect();
        }
        "set" => {
            // SSCAN 首页而非 SMEMBERS 全量:set 是大 key 高发类型,百万成员全拉会打爆内存
            let (_, mut items): (u64, Vec<String>) = redis::cmd("SSCAN")
                .arg(key).arg(0).arg("COUNT").arg(PAGE)
                .query_async(&mut con).await.map_err(es)?;
            items.sort();
            d.len = redis::cmd("SCARD").arg(key).query_async(&mut con).await.map_err(es)?;
            d.pairs = items.into_iter().map(|v| (String::new(), v)).collect();
        }
        "zset" => {
            let items: Vec<(String, f64)> = con.zrange_withscores(key, 0, PAGE - 1).await.map_err(es)?;
            d.len = redis::cmd("ZCARD").arg(key).query_async(&mut con).await.map_err(es)?;
            d.pairs = items.into_iter().map(|(m, s)| (m, format!("{s}"))).collect();
        }
        "hash" => {
            // HSCAN 首页而非 HGETALL 全量(同 set)
            let (_, flat): (u64, Vec<String>) = redis::cmd("HSCAN")
                .arg(key).arg(0).arg("COUNT").arg(PAGE / 2)
                .query_async(&mut con).await.map_err(es)?;
            let mut pairs: Vec<(String, String)> = flat
                .chunks(2)
                .filter(|c| c.len() == 2)
                .map(|c| (c[0].clone(), c[1].clone()))
                .collect();
            pairs.sort();
            d.len = redis::cmd("HLEN").arg(key).query_async(&mut con).await.map_err(es)?;
            d.pairs = pairs;
        }
        "stream" => {
            let entries: Vec<(String, Vec<(String, String)>)> =
                redis::cmd("XRANGE").arg(key).arg("-").arg("+").arg("COUNT").arg(100)
                    .query_async(&mut con).await.map_err(es)?;
            d.len = redis::cmd("XLEN").arg(key).query_async(&mut con).await.map_err(es)?;
            d.pairs = entries
                .into_iter()
                .flat_map(|(id, kvs)| {
                    let joined = kvs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
                    vec![(id, joined)]
                })
                .collect();
        }
        // TYPE=none:key 不存在(已过期/他端删除)。明确报错而不是笼统"加载失败"
        "none" => return Err(i18n::tf!("key {key} does not exist or has expired", "key {key} 不存在或已过期")),
        other => {
            return Err(i18n::tf!("This display type is not supported yet: {other}", "暂不支持展示类型: {other}"));
        }
    }
    Ok(d)
}

/// INFO 解析结果:区块(名, 键值对列表)
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InfoSection {
    pub name: String,
    pub items: Vec<(String, String)>,
}

/// INFO 全量解析(# 分段,key:value 行)
pub async fn server_info(backend: &mut Backend) -> Result<Vec<InfoSection>, String> {
    let mut con = get_con(backend).await?;
    let raw: String = redis::cmd("INFO").query_async(&mut con).await.map_err(es)?;
    Ok(parse_info(&raw))
}

/// 纯函数:INFO 文本 → 区块列表(BOM/\r 容错)
pub fn parse_info(raw: &str) -> Vec<InfoSection> {
    let mut out: Vec<InfoSection> = Vec::new();
    for line in raw.lines() {
        let line = line.trim_start_matches('\u{FEFF}').trim_end_matches('\r').trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('#') {
            out.push(InfoSection {
                name: name.trim().to_string(),
                items: Vec::new(),
            });
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            if let Some(sec) = out.last_mut() {
                sec.items.push((k.to_string(), v.to_string()));
            }
        }
    }
    out
}

/// 慢日志条目
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlowEntry {
    pub id: i64,
    /// 微秒
    pub duration_us: i64,
    pub command: String,
    pub args: String,
}

/// SLOWLOG GET 最近 n 条
pub async fn slowlog(backend: &mut Backend, n: i64) -> Result<Vec<SlowEntry>, String> {
    let mut con = get_con(backend).await?;
    let raw: Vec<(i64, i64, i64, Vec<String>, String, String)> = redis::cmd("SLOWLOG")
        .arg("GET")
        .arg(n)
        .query_async(&mut con)
        .await
        .map_err(es)?;
    Ok(raw
        .into_iter()
        .map(|(id, _ts, dur, argv, _client, _name)| SlowEntry {
            id,
            duration_us: dur,
            command: argv.first().cloned().unwrap_or_default(),
            args: argv.iter().skip(1).cloned().collect::<Vec<_>>().join(" "),
        })
        .collect())
}

/// Stream 消费者组(XINFO GROUPS)
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamGroup {
    pub name: String,
    pub consumers: u64,
    pub pending: u64,
    /// 最后投递的消息 id
    pub last_delivered: String,
}

/// 向 stream 追加一条消息(fields 键值对;id 由服务端生成 *)
pub async fn stream_xadd(
    backend: &mut Backend,
    db: u8,
    key: &str,
    fields: &[(String, String)],
) -> Result<String, String> {
    if fields.is_empty() {
        return Err(i18n::t!("A message needs at least one field=value pair", "消息至少要有一对 field=value").into());
    }
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    let mut cmd = redis::cmd("XADD");
    cmd.arg(key).arg("*");
    for (f, v) in fields {
        cmd.arg(f).arg(v);
    }
    cmd.query_async(&mut con).await.map_err(es)
}

/// 消费者组列表(key 不存在或无组返回空)
pub async fn stream_groups(
    backend: &mut Backend,
    db: u8,
    key: &str,
) -> Result<Vec<StreamGroup>, String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    let raw: Vec<Vec<String>> = redis::cmd("XINFO")
        .arg("GROUPS")
        .arg(key)
        .query_async(&mut con)
        .await
        .map_err(es)?;
    // 每组是扁平 [k1,v1,k2,v2,...];XINFO 返回大写键名,统一小写后取值
    let mut out = Vec::new();
    for g in raw {
        let kv: Vec<(String, String)> = g
            .chunks(2)
            .filter(|c| c.len() == 2)
            .map(|c| (c[0].to_lowercase(), c[1].clone()))
            .collect();
        let get = |k: &str| -> String {
            kv.iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        out.push(StreamGroup {
            name: get("name"),
            consumers: get("consumers").parse().unwrap_or(0),
            pending: get("pending").parse().unwrap_or(0),
            last_delivered: get("last-delivered-id"),
        });
    }
    Ok(out)
}

/// key 统计(大 key / 热 key 分析)
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyStat {
    pub key: String,
    pub key_type: String,
    /// 字节(memory usage),-1 表示未知
    pub mem: i64,
    /// 元素数 / 字节长,,-1 表示未知
    pub len: i64,
    /// LFU 访问频率,-1 表示未知
    pub freq: i64,
}

/// 扫描分析:mode = "big"(内存+元素数)| "hot"(LFU 频率)
pub async fn analyze(
    backend: &mut Backend,
    db: u8,
    sample: usize,
    mode: &str,
) -> Result<Vec<KeyStat>, String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;

    if mode == "hot" {
        // OBJECT FREQ 依赖 LFU 策略
        let policy: Vec<String> = redis::cmd("CONFIG")
            .arg("GET")
            .arg("maxmemory-policy")
            .query_async(&mut con)
            .await
            .map_err(es)?;
        let p = policy.get(1).cloned().unwrap_or_default();
        if !p.contains("lfu") {
            return Err(i18n::tf!("The current eviction policy is {p} (not LFU); access-frequency stats are unavailable. Set maxmemory-policy=allkeys-lfu on the server first", "当前淘汰策略为 {p}(非 LFU),无法统计访问频率;可在服务端设置 maxmemory-policy=allkeys-lfu 后使用"));
        }
    }

    // SCAN 收集采样
    let mut keys: Vec<String> = Vec::new();
    let mut cursor: u64 = 0;
    'outer: loop {
        let (next, batch): (u64, Vec<String>) = redis::cmd("SCAN")
            .arg(cursor)
            .arg("COUNT")
            .arg(500)
            .query_async(&mut con)
            .await
            .map_err(es)?;
        keys.extend(batch);
        if keys.len() >= sample || next == 0 {
            break 'outer;
        }
        cursor = next;
    }
    keys.truncate(sample);
    if keys.is_empty() {
        return Ok(vec![]);
    }

    // 先过滤掉采样期间已过期的键:后续 OBJECT FREQ 对不存在键返回错误,
    // 会把整条 pipeline 结果变 Err(pipeline 错误递归整体失败)
    let mut epipe = redis::pipe();
    for k in &keys {
        epipe.cmd("EXISTS").arg(k);
    }
    let exists: Vec<Option<i64>> = epipe.query_async(&mut con).await.map_err(es)?;
    keys.retain(|_| true);
    let keys: Vec<String> = keys
        .into_iter()
        .zip(exists)
        .filter(|(_, e)| e.unwrap_or(0) == 1)
        .map(|(k, _)| k)
        .collect();
    if keys.is_empty() {
        return Ok(vec![]);
    }

    // 分批 pipeline 统计
    let mut stats: Vec<KeyStat> = Vec::new();
    const BATCH: usize = 100;
    for chunk in keys.chunks(BATCH) {
        // 类型
        let mut pipe = redis::pipe();
        for k in chunk {
            pipe.cmd("TYPE").arg(k);
        }
        let types: Vec<String> = pipe.query_async(&mut con).await.map_err(es)?;

        if mode == "hot" {
            let mut pipe = redis::pipe();
            for k in chunk {
                pipe.cmd("OBJECT").arg("FREQ").arg(k);
            }
            let freqs: Vec<Option<i64>> = pipe.query_async(&mut con).await.map_err(es)?;
            for (i, k) in chunk.iter().enumerate() {
                stats.push(KeyStat {
                    key: k.clone(),
                    key_type: types[i].clone(),
                    mem: -1,
                    len: -1,
                    freq: freqs[i].unwrap_or(-1),
                });
            }
            continue;
        }

        // big:MEMORY USAGE
        let mut pipe = redis::pipe();
        for k in chunk {
            pipe.cmd("MEMORY").arg("USAGE").arg(k);
        }
        let mems: Vec<Option<i64>> = pipe.query_async(&mut con).await.map_err(es)?;
        // 元素数(按类型)
        let mut pipe = redis::pipe();
        for (i, k) in chunk.iter().enumerate() {
            match types[i].as_str() {
                "string" => pipe.cmd("STRLEN").arg(k),
                "list" => pipe.cmd("LLEN").arg(k),
                "hash" => pipe.cmd("HLEN").arg(k),
                "set" => pipe.cmd("SCARD").arg(k),
                "zset" => pipe.cmd("ZCARD").arg(k),
                // 不支持的类型(stream 等)发恒成功的 TYPE:此前发 STRLEN 会 WRONGTYPE
                // 把整条 pipeline 结果变 Err,采样里 1 个 stream 就全盘失败
                _ => pipe.cmd("TYPE").arg(k),
            };
        }
        let lens: Vec<Option<i64>> = pipe.query_async(&mut con).await.map_err(es)?;

        for (i, k) in chunk.iter().enumerate() {
            stats.push(KeyStat {
                key: k.clone(),
                key_type: types[i].clone(),
                mem: mems[i].unwrap_or(-1),
                len: lens[i].unwrap_or(-1),
                freq: -1,
            });
        }
    }

    // 排序:big 按内存(未知按 len),hot 按频率
    if mode == "hot" {
        stats.sort_by(|a, b| b.freq.cmp(&a.freq));
    } else {
        stats.sort_by(|a, b| b.mem.cmp(&a.mem).then(b.len.cmp(&a.len)));
    }
    Ok(stats)
}

/// TTL 管理:seconds>0 EXPIRE,-1 PERSIST
pub async fn set_ttl(backend: &mut Backend, db: u8, key: &str, seconds: i64) -> Result<(), String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    // EXPIRE 0 = 立即删除 key,几乎不可能是有意的;其余负数除 -1(PERSIST)外无意义
    if seconds == 0 {
        return Err(i18n::t!("TTL cannot be 0 (EXPIRE 0 deletes the key immediately)", "TTL 不能为 0(EXPIRE 0 会立即删除 key)").into());
    }
    if seconds < -1 {
        return Err(i18n::t!("Invalid TTL seconds: only positive seconds are accepted; -1 means no expiry", "TTL 秒数无效:仅接受正秒数,-1 表示设为永久").into());
    }
    if seconds < 0 {
        redis::cmd("PERSIST").arg(key).query_async::<()>(&mut con).await.map_err(es)?;
    } else {
        redis::cmd("EXPIRE").arg(key).arg(seconds).query_async::<()>(&mut con).await.map_err(es)?;
    }
    Ok(())
}

/// 按模式批量删除:SCAN 全量游标循环 + DEL,单次上限 10000 键。
/// 只读连接在上层被 is_readonly_redis 拦截(DEL 不在白名单)。
/// 按模式 SCAN 计数(不删;上限 10 万防大 keyspace 拖死)
pub async fn scan_count(
    backend: &mut Backend,
    db: u8,
    pattern: &str,
) -> Result<u64, String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    let mut cursor: u64 = 0;
    let mut n: u64 = 0;
    loop {
        let (next, keys): (u64, Vec<String>) = redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(pattern)
            .arg("COUNT")
            .arg(500)
            .query_async(&mut con)
            .await
            .map_err(es)?;
        n += keys.len() as u64;
        cursor = next;
        if cursor == 0 || n >= 100_000 {
            break;
        }
    }
    Ok(n)
}

pub async fn delete_by_pattern(
    backend: &mut Backend,
    db: u8,
    pattern: &str,
) -> Result<u64, String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    let mut cursor: u64 = 0;
    let mut deleted: u64 = 0;
    loop {
        let (next, keys): (u64, Vec<String>) = redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(pattern)
            .arg("COUNT")
            .arg(500)
            .query_async(&mut con)
            .await
            .map_err(es)?;
        if !keys.is_empty() {
            deleted += redis::cmd("DEL")
                .arg(&keys)
                .query_async::<u64>(&mut con)
                .await
                .map_err(es)?;
        }
        cursor = next;
        if cursor == 0 || deleted >= 10000 {
            break;
        }
    }
    Ok(deleted)
}

pub async fn rename(backend: &mut Backend, db: u8, key: &str, new_key: &str) -> Result<(), String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    redis::cmd("RENAME").arg(key).arg(new_key).query_async::<()>(&mut con).await.map_err(es)
}

/// pipeline 批量 TTL
pub async fn ttl_batch(backend: &mut Backend, db: u8, keys: &[String]) -> Result<Vec<i64>, String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    let mut pipe = redis::pipe();
    for k in keys {
        pipe.cmd("TTL").arg(k);
    }
    pipe.query_async(&mut con).await.map_err(es)
}

/// 新建 key:按类型写入(string/list/set/zset/hash)
pub async fn new_key(
    backend: &mut Backend,
    db: u8,
    key: &str,
    key_type: &str,
    text: &str,
    pairs: &[(String, String)],
) -> Result<(), String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    // 新建语义:任何类型先判重(hash/list/set/zset 的追加/覆盖写不该静默落到既有 key 上)
    let exists: bool = redis::cmd("EXISTS")
        .arg(key)
        .query_async(&mut con)
        .await
        .map_err(es)?;
    if exists {
        return Err(i18n::tf!("key `{key}` already exists (creating never overwrites existing data)", "key `{key}` 已存在(新建不会覆盖既有数据)"));
    }
    match key_type {
        "string" => {
            // NX:新建语义,已存在直接报错而不是静默覆盖旧值
            let r: Option<()> = redis::cmd("SET")
                .arg(key)
                .arg(text)
                .arg("NX")
                .query_async(&mut con)
                .await
                .map_err(es)?;
            if r.is_none() {
                return Err(i18n::tf!("key `{key}` already exists (string creation never overwrites)", "key `{key}` 已存在(string 创建不会覆盖)"));
            }
        }
        "hash" => {
            if pairs.is_empty() {
                return Err(i18n::t!("A hash needs at least one field", "hash 需要至少一个字段").into());
            }
            let mut pipe = redis::pipe();
            for (f, v) in pairs {
                pipe.cmd("HSET").arg(key).arg(f).arg(v);
            }
            pipe.query_async::<()>(&mut con).await.map_err(es)?
        }
        "list" => {
            if pairs.is_empty() {
                return Err(i18n::t!("A list needs at least one element", "list 需要至少一个元素").into());
            }
            let mut pipe = redis::pipe();
            for (_, v) in pairs {
                pipe.cmd("RPUSH").arg(key).arg(v);
            }
            pipe.query_async::<()>(&mut con).await.map_err(es)?
        }
        "set" => {
            if pairs.is_empty() {
                return Err(i18n::t!("A set needs at least one member", "set 需要至少一个成员").into());
            }
            let mut pipe = redis::pipe();
            for (_, v) in pairs {
                pipe.cmd("SADD").arg(key).arg(v);
            }
            pipe.query_async::<()>(&mut con).await.map_err(es)?
        }
        "zset" => {
            if pairs.is_empty() {
                return Err(i18n::t!("A zset needs at least one member", "zset 需要至少一个成员").into());
            }
            let mut pipe = redis::pipe();
            for (m, score) in pairs {
                pipe.cmd("ZADD").arg(key).arg(score).arg(m);
            }
            pipe.query_async::<()>(&mut con).await.map_err(es)?
        }
        other => return Err(i18n::tf!("Unsupported type: {other}", "不支持的类型: {other}")),
    }
    Ok(())
}

/// hash 字段:写(编辑或新增)
pub async fn hash_set(backend: &mut Backend, db: u8, key: &str, field: &str, value: &str) -> Result<(), String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    redis::cmd("HSET").arg(key).arg(field).arg(value).query_async::<()>(&mut con).await.map_err(es)
}

/// 成员操作:删除(SREM/ZREM/LREM)/ 添加(SADD/ZADD/RPUSH)/ list 按下标改(LSET)
pub async fn member_op(
    backend: &mut Backend,
    db: u8,
    key: &str,
    key_type: &str,
    op: &str, // "del" | "add" | "lset"
    member: &str,
    extra: &str, // zset score / lset index / hash value
) -> Result<(), String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    match (key_type, op) {
        ("hash", "del") => redis::cmd("HDEL").arg(key).arg(member).query_async::<()>(&mut con).await.map_err(es)?,
        ("hash", "add") | ("hash", "set") => {
            redis::cmd("HSET").arg(key).arg(member).arg(extra).query_async::<()>(&mut con).await.map_err(es)?
        }
        ("set", "del") => redis::cmd("SREM").arg(key).arg(member).query_async::<()>(&mut con).await.map_err(es)?,
        ("set", "add") => redis::cmd("SADD").arg(key).arg(member).query_async::<()>(&mut con).await.map_err(es)?,
        ("zset", "del") => redis::cmd("ZREM").arg(key).arg(member).query_async::<()>(&mut con).await.map_err(es)?,
        ("zset", "add") => {
            let score: f64 = extra.trim().parse().map_err(|_| i18n::t!("Invalid zset score", "zset 分数无效"))?;
            redis::cmd("ZADD").arg(key).arg(score).arg(member).query_async::<()>(&mut con).await.map_err(es)?
        }
        ("list", "del") => {
            // list 成员可重复,按值 LREM 会删掉第一个匹配而非用户点的行:
            // 先把目标下标改写成唯一哨兵,再按哨兵删(extra=下标)。
            // MULTI 原子提交:此前 LSET 与 LREM 分离,断连窗口可能残留哨兵值
            let idx: i64 = extra.trim().parse().map_err(|_| i18n::t!("Invalid list index", "list 下标无效"))?;
            let sentinel = format!(
                "__shujing_del_{}__",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            );
            redis::pipe()
                .atomic()
                .cmd("LSET").arg(key).arg(idx).arg(&sentinel)
                .cmd("LREM").arg(key).arg(1).arg(&sentinel)
                .ignore()
                .query_async::<()>(&mut con)
                .await
                .map_err(es)?
        }
        ("list", "add") => redis::cmd("RPUSH").arg(key).arg(member).query_async::<()>(&mut con).await.map_err(es)?,
        ("list", "lset") => {
            let idx: i64 = extra.trim().parse().map_err(|_| i18n::t!("Invalid list index", "list 下标无效"))?;
            redis::cmd("LSET").arg(key).arg(idx).arg(member).query_async::<()>(&mut con).await.map_err(es)?
        }
        _ => return Err(i18n::tf!("Unsupported combination: {key_type}/{op}", "不支持的组合: {key_type}/{op}")),
    }
    Ok(())
}

/// pipeline 批量 TYPE
pub async fn key_types(backend: &mut Backend, db: u8, keys: &[String]) -> Result<Vec<String>, String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    let mut pipe = redis::pipe();
    for k in keys {
        pipe.cmd("TYPE").arg(k);
    }
    let types: Vec<String> = pipe.query_async(&mut con).await.map_err(es)?;
    Ok(types)
}

pub async fn del_key(backend: &mut Backend, db: u8, key: &str) -> Result<u64, String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    redis::cmd("DEL").arg(key).query_async(&mut con).await.map_err(es)
}

pub async fn set_string(
    backend: &mut Backend,
    db: u8,
    key: &str,
    value: &str,
    ttl_keep: bool,
) -> Result<(), String> {
    let mut con = get_con(backend).await?;
    redis::cmd("SELECT").arg(db).query_async::<()>(&mut con).await.map_err(es)?;
    let old_ttl: i64 = redis::cmd("TTL").arg(key).query_async(&mut con).await.map_err(es)?;
    redis::cmd("SET").arg(key).arg(value).query_async::<()>(&mut con).await.map_err(es)?;
    if ttl_keep && old_ttl > 0 {
        redis::cmd("EXPIRE").arg(key).arg(old_ttl).query_async::<()>(&mut con).await.map_err(es)?;
    }
    Ok(())
}

/// 原始命令执行(简单空格分词,支持引号),逐行返回结果
pub async fn run_command(
    backend: &mut Backend,
    info: &ConnInfo,
    cmd_text: &str,
) -> Result<Vec<String>, String> {
    if info.db_type == DbType::Redis && !info.perm().can_dml() && !crate::model::is_readonly_redis(cmd_text) {
        return Err(i18n::t!("Read-only connection: this Redis command is rejected", "只读连接:该 Redis 命令被拒绝").into());
    }
    let mut con = get_con(backend).await?;
    // 显式 SELECT 回连接串默认库:共享连接的 db 会被浏览操作改写并残留,
    // 不重置的话命令行会落在最后浏览的库上
    let db_idx: u8 = info
        .database
        .as_deref()
        .and_then(|d| d.trim().parse().ok())
        .unwrap_or(0);
    redis::cmd("SELECT")
        .arg(db_idx)
        .query_async::<()>(&mut con)
        .await
        .map_err(es)?;
    let parts = split_args(cmd_text)?;
    if parts.is_empty() {
        return Err(i18n::t!("The command is empty", "命令为空").into());
    }
    let mut cmd = redis::cmd(&parts[0]);
    for a in &parts[1..] {
        cmd.arg(a);
    }
    let val: redis::Value = cmd.query_async(&mut con).await.map_err(es)?;
    Ok(render_value(val, 0))
}

fn render_value(v: redis::Value, depth: usize) -> Vec<String> {
    match v {
        redis::Value::Nil => vec!["(nil)".into()],
        redis::Value::Int(i) => vec!["(integer) ".to_string() + &i.to_string()],
        redis::Value::BulkString(bytes) => {
            let s = String::from_utf8_lossy(&bytes);
            if depth == 0 { vec![format!("{s:?}")] } else { vec![s.to_string()] }
        }
        redis::Value::SimpleString(s) => vec![s],
        redis::Value::Okay => vec!["OK".into()],
        redis::Value::Array(items) => {
            let mut out = Vec::new();
            for (i, it) in items.iter().enumerate() {
                for line in render_value(it.clone(), depth + 1) {
                    out.push(format!("{}) {}", i + 1, line));
                }
            }
            if out.is_empty() { vec!["(empty array)".into()] } else { out }
        }
        redis::Value::Map(pairs) => pairs
            .into_iter()
            .flat_map(|(k, v)| {
                let ks = render_value(k, depth + 1).join(" ");
                let vs = render_value(v, depth + 1).join(" ");
                vec![format!("{ks} -> {vs}")]
            })
            .collect(),
        redis::Value::Set(items) => items.into_iter().flat_map(|v| render_value(v, depth + 1)).collect(),
        redis::Value::Double(d) => vec![format!("(double) {d}")],
        redis::Value::Boolean(b) => vec![format!("(bool) {b}")],
        redis::Value::Array(items) => {
            let mut out = Vec::new();
            for (i, it) in items.iter().enumerate() {
                for line in render_value(it.clone(), depth + 1) {
                    out.push(format!("{}) {}", i + 1, line));
                }
            }
            if out.is_empty() { vec!["(empty array)".into()] } else { out }
        }
        other => vec![format!("{other:?}")],
    }
}

/// 简易分词:空格分隔,支持双引号包裹(空引号产生空参数)
fn split_args(s: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has_token = false; // 当前 token 已由引号或字符开启
    let mut quote = false;
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if quote {
            // 反斜杠转义:\" 与 \\ 不再结束/误入 token
            if ch == '\\' && matches!(chars.peek(), Some('"') | Some('\\')) {
                cur.push(chars.next().unwrap());
                continue;
            }
            if ch == '"' {
                quote = false;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' {
            quote = true;
            has_token = true;
        } else if ch.is_whitespace() {
            if has_token || !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
                has_token = false;
            }
        } else {
            cur.push(ch);
            has_token = true;
        }
    }
    if has_token || !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_args_basic() {
        assert_eq!(split_args("GET key").unwrap(), vec!["GET", "key"]);
        assert_eq!(split_args("SET  k v").unwrap(), vec!["SET", "k", "v"]);
    }

    #[test]
    fn split_args_quotes() {
        assert_eq!(
            split_args("SET msg \"hello world\"").unwrap(),
            vec!["SET", "msg", "hello world"]
        );
        assert_eq!(split_args("SET k \"\"").unwrap(), vec!["SET", "k", ""]);
    }

    #[test]
    fn split_args_spaces_in_quotes() {
        assert_eq!(
            split_args("HSET h f \"a  b\"").unwrap(),
            vec!["HSET", "h", "f", "a  b"]
        );
    }

    #[test]
    fn split_args_chinese() {
        assert_eq!(split_args("SET 名字 张三").unwrap(), vec!["SET", "名字", "张三"]);
    }

    #[test]
    fn render_value_variants() {
        assert_eq!(render_value(redis::Value::Nil, 0), vec!["(nil)"]);
        assert_eq!(render_value(redis::Value::Int(42), 0), vec!["(integer) 42"]);
        assert_eq!(render_value(redis::Value::Okay, 0), vec!["OK"]);
        assert_eq!(
            render_value(redis::Value::BulkString(b"abc".to_vec()), 0),
            vec!["\"abc\""]
        );
        assert_eq!(
            render_value(
                redis::Value::Array(vec![redis::Value::Int(1), redis::Value::Int(2)]),
                0
            ),
            vec!["1) (integer) 1", "2) (integer) 2"]
        );
        assert_eq!(render_value(redis::Value::Array(vec![]), 0), vec!["(empty array)"]);
    }
}
