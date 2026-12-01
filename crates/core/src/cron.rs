//! cron 表达式解析与下次触发计算(标准 5 段 crontab + @宏 + 6/7 段 Quartz)。
//!
//! 时间在 naive 域计算(不做时区/DST 处理):调用方传本地 naive 时间,
//! 拿回本地 naive 时间——纯函数零时区依赖,DST 缝隙的一分钟误差对
//! "看接下来几次什么时候跑"的场景无关紧要。
//! dom 与 dow 都受限时的 OR 语义与 vixie cron 一致;Quartz 的日/周字段
//! 用 ? 表示无约束(等价 *),两种风格都落进同一套匹配。
//!
//! Quartz 差异:6 段 = 秒 分 时 日 月 周,7 段再加年(1970-2099);周字段
//! 1=SUN..7=SAT(标准 cron 0=7=周日);日/周支持 L(末天/末个周X)、L-n、
//! nW(最近工作日)、LW、n#m(第 m 个周X)。宽松处理:表达式没写的
//! 约束按 * 走,Quartz 规范禁止的"日/周都受限"按 vixie 的 OR 走。

use chrono::{Datelike, Duration, NaiveDateTime, Timelike};

/// 日/周字段的特殊规则(Quartz L/W/#);Set 走集合,Any 表示无约束
#[derive(Debug, Clone, PartialEq, Eq)]
enum DayRule {
    Any,
    Set,
    /// L:月最后一天
    LastDom,
    /// L-n:月末倒数第 n+1 天
    LastDomMinus(u32),
    /// nW:n 号最近的同月工作日;0 = LW(最后工作日)
    NearWeekday(u32),
    LastDow(u32),
    NthDow(u32, u32),
}

/// 字段展开后的集合(dom/dow 另记是否覆盖全范围——OR 语义要用)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    pub raw: String,
    /// Quartz 风格(6/7 段):秒字段参与匹配,next 精确到秒;5 段恒 0 秒
    pub quartz: bool,
    second: [bool; 60],
    minute: [bool; 60],
    hour: [bool; 24],
    dom: [bool; 32],
    month: [bool; 13],
    dow: [bool; 8],
    /// 7 段的年字段:下标 = 年 - 1970
    year: Option<Vec<bool>>,
    dom_all: bool,
    dow_all: bool,
    dom_rule: DayRule,
    dow_rule: DayRule,
}

impl Default for Cron {
    fn default() -> Self {
        Cron {
            raw: String::new(),
            quartz: false,
            second: [false; 60],
            minute: [false; 60],
            hour: [false; 24],
            dom: [false; 32],
            month: [false; 13],
            dow: [false; 8],
            year: None,
            dom_all: false,
            dow_all: false,
            dom_rule: DayRule::Any,
            dow_rule: DayRule::Any,
        }
    }
}

const MONTH_NAMES: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
const DOW_NAMES: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

const MACROS: [(&str, &str); 7] = [
    ("@hourly", "0 * * * *"),
    ("@daily", "0 0 * * *"),
    ("@midnight", "0 0 * * *"),
    ("@weekly", "0 0 * * 0"),
    ("@monthly", "0 0 1 * *"),
    ("@yearly", "0 0 1 1 *"),
    ("@annually", "0 0 1 1 *"),
];

/// 解析。错误消息带字段名,界内越界/非法词都指到具体字段
pub fn parse(expr: &str) -> Result<Cron, String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err(i18n::t!("Expression is empty", "表达式为空").into());
    }
    let expanded = MACROS
        .iter()
        .find(|(m, _)| *m == trimmed)
        .map(|(_, e)| e.to_string())
        .unwrap_or_else(|| trimmed.to_string());
    let parts: Vec<String> = expanded.split_whitespace().map(str::to_string).collect();
    match parts.len() {
        5 => parse_standard(&parts),
        n @ 6..=7 => parse_quartz(&parts, n == 7),
        n => Err(i18n::tf!(
            "Expected 5 fields (min hour dom month dow), or 6/7 fields of Quartz (sec min hour dom month dow [year]), got {}",
            "应为 5 段(分 时 日 月 周),或 Quartz 6/7 段(秒 分 时 日 月 周 [年]),实际 {} 段",
            n
        )),
    }
}

/// 标准 5 段(分 时 日 月 周;秒恒 0)
fn parse_standard(parts: &[String]) -> Result<Cron, String> {
    let mut c = Cron {
        raw: parts.join(" "),
        ..Default::default()
    };
    c.dom_rule = DayRule::Set;
    c.dow_rule = DayRule::Set;
    parse_field(&parts[2], 1, 31, None, 0, &mut c.dom[1..])
        .map(|all| c.dom_all = all)
        .map_err(|e| i18n::tf!("dom (field 3): {e}", "日(第 3 段): {e}"))?;
    parse_field(&parts[4], 0, 7, Some(&DOW_NAMES), 0, &mut c.dow)
        .map(|all| c.dow_all = all)
        .map_err(|e| i18n::tf!("dow (field 5): {e}", "周(第 5 段): {e}"))?;
    parse_field(&parts[0], 0, 59, None, 0, &mut c.minute)
        .map_err(|e| i18n::tf!("min (field 1): {e}", "分(第 1 段): {e}"))?;
    parse_field(&parts[1], 0, 23, None, 0, &mut c.hour)
        .map_err(|e| i18n::tf!("hour (field 2): {e}", "时(第 2 段): {e}"))?;
    parse_field(&parts[3], 1, 12, Some(&MONTH_NAMES), 1, &mut c.month[1..])
        .map_err(|e| i18n::tf!("month (field 4): {e}", "月(第 4 段): {e}"))?;
    c.second[0] = true;
    Ok(c)
}

/// Quartz 6 段(秒 分 时 日 月 周)或 7 段(+年)。
/// ? 与 * 等价(无约束);周字段 1=SUN..7=SAT,内部归一到 0=SUN;L/W/# 解析成规则
fn parse_quartz(parts: &[String], with_year: bool) -> Result<Cron, String> {
    let mut c = Cron {
        raw: parts.join(" "),
        quartz: true,
        ..Default::default()
    };
    let dom_spec = parts[3].trim().to_ascii_uppercase();
    let dow_spec = parts[5].trim().to_ascii_uppercase();
    if dom_spec.is_empty() || dow_spec.is_empty() {
        return Err(i18n::t!("Field is empty", "字段为空").into());
    }
    // 日/周字段:先解析 L/W/# 特殊规则,普通集合照走 ? → *
    c.dom_rule = dom_rule_of(&dom_spec)
        .map_err(|e| i18n::tf!("dom (field 4): {e}", "日(第 4 段): {e}"))?;
    if c.dom_rule == DayRule::Set {
        c.dom_all = parse_field(&parts[3], 1, 31, None, 0, &mut c.dom[1..])
            .map_err(|e| i18n::tf!("dom (field 4): {e}", "日(第 4 段): {e}"))?;
    }
    c.dow_rule = dow_rule_of(&dow_spec)
        .map_err(|e| i18n::tf!("dow (field 6): {e}", "周(第 6 段): {e}"))?;
    if c.dow_rule == DayRule::Set {
        // Quartz 1=SUN..7=SAT,lo=1 → 值 v 落在下标 v-1,恰好等于内部 0=SUN..6=SAT
        parse_field(&parts[5], 1, 7, Some(&QUARTZ_DOW_NAMES), 1, &mut c.dow[..7])
            .map_err(|e| i18n::tf!("dow (field 6): {e}", "周(第 6 段): {e}"))?;
    }
    parse_field(&parts[0], 0, 59, None, 0, &mut c.second)
        .map_err(|e| i18n::tf!("sec (field 1): {e}", "秒(第 1 段): {e}"))?;
    parse_field(&parts[1], 0, 59, None, 0, &mut c.minute)
        .map_err(|e| i18n::tf!("min (field 2): {e}", "分(第 2 段): {e}"))?;
    parse_field(&parts[2], 0, 23, None, 0, &mut c.hour)
        .map_err(|e| i18n::tf!("hour (field 3): {e}", "时(第 3 段): {e}"))?;
    parse_field(&parts[4], 1, 12, Some(&MONTH_NAMES), 1, &mut c.month[1..])
        .map_err(|e| i18n::tf!("month (field 5): {e}", "月(第 5 段): {e}"))?;
    if with_year {
        let mut years = vec![false; 130]; // 1970..=2099
        let all = parse_field(&parts[6], 1970, 2099, None, 0, &mut years)
            .map_err(|e| i18n::tf!("year (field 7): {e}", "年(第 7 段): {e}"))?;
        let _ = all;
        c.year = Some(years);
    }
    Ok(c)
}

/// Quartz 周名(1=SUN..7=SAT;与标准 cron 的 0=SUN 表不同)
const QUARTZ_DOW_NAMES: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

/// 日字段的 L / L-n / nW / LW(Quartz);其余(含 ? 与 *)按普通集合走
fn dom_rule_of(spec: &str) -> Result<DayRule, String> {
    if spec == "*" || spec == "?" {
        return Ok(DayRule::Any);
    }
    if spec == "L" {
        return Ok(DayRule::LastDom);
    }
    if let Some(n) = spec.strip_prefix("L-") {
        let n: u32 = n
            .parse()
            .map_err(|_| i18n::tf!("L-{n}: offset must be a number", "L-{n}: 偏移必须是数字"))?;
        return Ok(DayRule::LastDomMinus(n));
    }
    if spec == "LW" {
        return Ok(DayRule::NearWeekday(0));
    }
    if let Some(n) = spec.strip_suffix('W') {
        let n: u32 = n
            .parse()
            .map_err(|_| i18n::tf!("{spec}: W needs a day-of-month number", "{spec}: W 前必须是日号"))?;
        return Ok(DayRule::NearWeekday(n));
    }
    if spec.contains('L') || spec.contains('W') || spec.contains('#') {
        return Err(i18n::tf!(
            "{spec}: L/W are day-of-month rules and cannot be used here",
            "{spec}: L/W 是日字段规则,不能这样用"
        ));
    }
    Ok(DayRule::Set)
}

/// 周字段的 nL / n#m(Quartz);其余(含 ? 与 *)按普通集合走
fn dow_rule_of(spec: &str) -> Result<DayRule, String> {
    if spec == "*" || spec == "?" {
        return Ok(DayRule::Any);
    }
    if let Some(base) = spec.strip_suffix('L') {
        let n = parse_quartz_dow(base)?;
        return Ok(DayRule::LastDow(n));
    }
    if let Some((a, b)) = spec.split_once('#') {
        let n = parse_quartz_dow(a)?;
        let m: u32 = b
            .parse()
            .map_err(|_| i18n::tf!("{spec}: #{b} must be 1-5", "{spec}: #{b} 必须是 1-5"))?;
        if !(1..=5).contains(&m) {
            return Err(i18n::tf!("{spec}: #{b} must be 1-5", "{spec}: #{b} 必须是 1-5"));
        }
        return Ok(DayRule::NthDow(n, m));
    }
    if spec.contains('L') || spec.contains('W') || spec.contains('#') {
        return Err(i18n::tf!(
            "{spec}: this L/W form is not a weekday rule (weekday supports nL / n#m)",
            "{spec}: 不是周字段的 L/W 用法(周字段支持 nL / n#m)"
        ));
    }
    Ok(DayRule::Set)
}

/// Quartz 周值 1=SUN..7=SAT(SUN/MON/… 英文名同映射)
fn parse_quartz_dow(tok: &str) -> Result<u32, String> {
    let up = tok.trim().to_ascii_uppercase();
    let v = if let Some(i) = QUARTZ_DOW_NAMES.iter().position(|n| *n == up) {
        (i + 1) as u32
    } else {
        up.parse()
            .map_err(|_| i18n::tf!("{tok:?} is not a weekday (1=SUN..7=SAT)", "{tok:?} 不是合法的周值(1=SUN..7=SAT)"))?
    };
    if !(1..=7).contains(&v) {
        return Err(i18n::tf!("{v} out of range 1-7", "{v} 超出范围 1-7"));
    }
    Ok(v)
}

/// 解析一个字段,写进 `out`(下标从 0 起,调用方已对齐偏移)。
/// 返回该字段是否覆盖全部合法值(= 等价于 *)
fn parse_field(
    spec: &str,
    lo: u32,
    hi: u32,
    names: Option<&[&str]>,
    name_base: u32,
    out: &mut [bool],
) -> Result<bool, String> {
    if spec.is_empty() {
        return Err(i18n::t!("Field is empty", "字段为空").into());
    }
    let mut hit = 0u32;
    for part in spec.split(',') {
        if part.is_empty() {
            return Err(i18n::t!("Consecutive commas", "出现连续逗号").into());
        }
        let (range_part, step) = match part.split_once('/') {
            Some((r, s)) => {
                let n: u32 = s
                    .parse()
                    .map_err(|_| i18n::tf!("Step {s:?} is not a positive integer", "步进 {s:?} 不是正整数"))?;
                if n == 0 {
                    return Err(i18n::t!("Step cannot be 0", "步进不能为 0").into());
                }
                (r, n)
            }
            None => (part, 1),
        };
        // 单值带步进 = 该值起到上限(vixie cron 语义)
        let (from, to) = if range_part == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let a = word_or_num(a, names, name_base, lo, hi)?;
            let b = word_or_num(b, names, name_base, lo, hi)?;
            if a > b {
                return Err(i18n::tf!(
                    "Range {a}-{b}: start exceeds end (wrap-around not supported)",
                    "区间 {a}-{b} 起点大于终点(不支持回绕)"
                ));
            }
            (a, b)
        } else {
            let v = word_or_num(range_part, names, name_base, lo, hi)?;
            (v, if step == 1 { v } else { hi })
        };
        let mut v = from;
        while v <= to {
            let idx = (v - lo) as usize;
            if !out[idx] {
                out[idx] = true;
                hit += 1;
            }
            v += step;
        }
    }
    Ok(hit == hi - lo + 1)
}

/// 词或数字:月/周名(JAN/SUN 等,大小写不敏感)或界内数字
fn word_or_num(
    w: &str,
    names: Option<&[&str]>,
    name_base: u32,
    lo: u32,
    hi: u32,
) -> Result<u32, String> {
    let up = w.to_ascii_uppercase();
    if let Some(names) = names {
        if let Some(i) = names.iter().position(|n| *n == up) {
            let v = name_base + i as u32;
            if (lo..=hi).contains(&v) {
                return Ok(v);
            }
        }
    }
    let v: u32 = w
        .parse()
        .map_err(|_| i18n::tf!("{w:?} is not a valid number or name", "{w:?} 不是合法的数字或名称"))?;
    if !(lo..=hi).contains(&v) {
        return Err(i18n::tf!("{v} out of range {lo}-{hi}", "{v} 超出范围 {lo}-{hi}"));
    }
    Ok(v)
}

impl Cron {
    /// 从 `after` 之后的第 `n` 次触发,最多往后找 5 年。
    /// 标准模式忽略 `after` 的秒并从下一分钟起;Quartz 模式秒参与(从 after 精确起)。
    /// 窗口内一次都不触发(如 2 月 30 日)返回不足 n 个
    pub fn next_n(&self, after: NaiveDateTime, n: usize) -> Vec<NaiveDateTime> {
        let mut out = Vec::with_capacity(n);
        let mut t = if self.quartz {
            after
        } else {
            after - Duration::seconds(after.second() as i64) + Duration::minutes(1)
        };
        let deadline = after + Duration::days(366 * 5);
        while out.len() < n && t <= deadline {
            match self.next_after_from(t) {
                Some(x) => {
                    out.push(x);
                    t = if self.quartz {
                        x + Duration::seconds(1)
                    } else {
                        x + Duration::minutes(1)
                    };
                }
                None => break,
            }
        }
        out
    }

    /// 单次前进:逐字段跳跃(年 → 月 → 日 → 时 → 分 → 秒),5 年内找不到返回 None
    fn next_after_from(&self, mut t: NaiveDateTime) -> Option<NaiveDateTime> {
        // 预算:分钟粒度 5 年 ~260 万步;秒粒度每分钟最多多 60 步跳秒,取 4 倍兜底
        for _ in 0..(366 * 5 * 24 * 60 * 4) {
            // 年(Quartz 7 段):不在集合里 → 跳到下一个匹配年的 1 月 1 日
            if let Some(years) = &self.year {
                let y = t.year();
                let idx = (y - 1970) as usize;
                if idx >= years.len() || !years[idx] {
                    let mut ny = y + 1;
                    while ny <= 2099 && !years[(ny - 1970) as usize] {
                        ny += 1;
                    }
                    if ny > 2099 {
                        return None;
                    }
                    t = chrono::NaiveDate::from_ymd_opt(ny, 1, 1)?.and_hms_opt(0, 0, 0)?;
                    continue;
                }
            }
            if !self.month[t.month() as usize] {
                t = self.next_month_start(t)?;
                continue;
            }
            if !self.day_matches(t) {
                t = (t + Duration::days(1)).date().and_hms_opt(0, 0, 0)?;
                continue;
            }
            if !self.hour[t.hour() as usize] {
                let next_hour = t + Duration::hours(1);
                t = next_hour.date().and_hms_opt(next_hour.hour(), 0, 0)?;
                continue;
            }
            if !self.minute[t.minute() as usize] {
                // 跳到下一分钟整(带着秒跳会漏掉该分钟内更早的匹配秒)
                t += Duration::minutes(1);
                t -= Duration::seconds(t.second() as i64);
                continue;
            }
            if !self.second[t.second() as usize] {
                // 跳到下一个匹配秒;本分钟没有 → 下一分钟整
                match ((t.second() + 1)..60).find(|&s| self.second[s as usize]) {
                    Some(s) => t = t.with_second(s)?,
                    None => {
                        t += Duration::minutes(1);
                        t -= Duration::seconds(t.second() as i64);
                    }
                }
                continue;
            }
            return Some(t);
        }
        None
    }

    /// 跳到下一个匹配月份的 1 日 00:00(最多扫 12 个月)
    fn next_month_start(&self, t: NaiveDateTime) -> Option<NaiveDateTime> {
        let mut m = t.month();
        let mut y = t.year();
        for _ in 0..12 {
            m += 1;
            if m > 12 {
                m = 1;
                y += 1;
            }
            if self.month[m as usize] {
                return chrono::NaiveDate::from_ymd_opt(y, m, 1)
                    .and_then(|d| d.and_hms_opt(0, 0, 0));
            }
        }
        None
    }

    /// 日匹配。两种风格的"无约束"语义不同,分开处理:
    /// - vixie(5 段):都全域 → true;一边全域 → 用另一边;都受限 → OR
    /// - Quartz(6/7 段):? = 此字段不约束,用另一个;两个都 ? → true;
    ///   规范禁止双受限,宽松走 OR
    fn day_matches(&self, t: NaiveDateTime) -> bool {
        let dom_ok = self.dom_side(t);
        let dow_ok = self.dow_side(t);
        if !self.quartz {
            if self.dom_all && self.dow_all {
                true
            } else if self.dom_all {
                dow_ok
            } else if self.dow_all {
                dom_ok
            } else {
                dom_ok || dow_ok
            }
        } else {
            match (&self.dom_rule, &self.dow_rule) {
                (DayRule::Any, DayRule::Any) => true,
                (DayRule::Any, _) => dow_ok,
                (_, DayRule::Any) => dom_ok,
                (_, _) => dom_ok || dow_ok,
            }
        }
    }

    /// 日字段的求值(规则优先;Set 用集合)
    fn dom_side(&self, t: NaiveDateTime) -> bool {
        let last = last_day_of(t.year(), t.month());
        match &self.dom_rule {
            DayRule::Any => true,
            DayRule::Set => self.dom[t.day() as usize],
            DayRule::LastDom => t.day() == last,
            DayRule::LastDomMinus(n) => t.day() + n == last,
            DayRule::NearWeekday(0) => {
                // LW:最后一个工作日(月末是周末则前移)
                let wd = chrono::NaiveDate::from_ymd_opt(t.year(), t.month(), last)
                    .unwrap()
                    .weekday();
                let day = match wd {
                    chrono::Weekday::Sat => last - 1,
                    chrono::Weekday::Sun => last - 2,
                    _ => last,
                };
                t.day() == day
            }
            DayRule::NearWeekday(n) => {
                // nW:n 号最近的同月工作日;周末向月内另一侧移动(不跨月)
                let target = (*n).min(last);
                let d = chrono::NaiveDate::from_ymd_opt(t.year(), t.month(), target).unwrap();
                let mut day = target;
                match d.weekday() {
                    chrono::Weekday::Sat => {
                        if day == 1 {
                            day += 2
                        } else {
                            day -= 1
                        }
                    }
                    chrono::Weekday::Sun => {
                        if day == last {
                            day -= 2
                        } else {
                            day += 1
                        }
                    }
                    _ => {}
                }
                t.day() == day
            }
            DayRule::LastDow(_) | DayRule::NthDow(..) => unreachable!("dow rule on dom field"),
        }
    }

    /// 周字段的求值
    fn dow_side(&self, t: NaiveDateTime) -> bool {
        let wd = t.weekday().num_days_from_sunday() as u32; // 0=SUN..6=SAT
        let last = last_day_of(t.year(), t.month());
        match &self.dow_rule {
            DayRule::Any => true,
            DayRule::Set => self.dow[wd as usize] || (wd == 0 && self.dow[7]),
            DayRule::LastDow(n) => {
                // nL:本月最后一个周 n(Quartz 1=SUN..7=SAT → 内部 n-1)
                let target = n - 1; // Quartz 1=SUN..7=SAT → 内部 0=SUN
                wd == target && (t.day() as u32 + 7) > last
            }
            DayRule::NthDow(n, m) => {
                let target = n - 1; // Quartz 1=SUN..7=SAT → 内部 0=SUN
                // 第 m 个周X:当月第 m 个该周几(day 从 1 起,过 m-1 周)
                wd == target && ((t.day() as u32 - 1) / 7) + 1 == *m
            }
            _ => unreachable!("dom rule on dow field"),
        }
    }

    /// 人话描述:"{日期} {时间}",如"每天 02:30"、"每 5 分钟"。
    /// 英文的频率型描述统一以 "every " 开头,供下面判断日期前缀是否冗余
    pub fn describe(&self) -> String {
        let time = self.describe_time();
        let date = if self.quartz {
            self.describe_date_quartz()
        } else {
            self.describe_date()
        };
        // "每天" + 频率型描述("每 N 分钟"/"每小时")时,日期前缀是冗余
        let mut out = if date.is_empty()
            || (date == i18n::t!("every day", "每天") && time.starts_with(i18n::t!("every ", "每")))
        {
            time
        } else {
            format!("{date} {time}")
        };
        if self.quartz {
            let secs = self.describe_secs();
            if !secs.is_empty() {
                // 秒步进 + "每分钟"(分时全域)时,频率已被秒描述覆盖,
                // "每分钟" 是冗余;其余把秒描述缀在时间后面
                out = if secs.starts_with(i18n::t!("every ", "每"))
                    && out == i18n::t!("every minute", "每分钟")
                {
                    secs
                } else {
                    format!("{out} {secs}")
                };
            }
        }
        out
    }

    /// Quartz 秒字段的描述(单值 0 不提;步进/列表/单值各有人话)
    fn describe_secs(&self) -> String {
        let secs = on(&self.second, 0);
        if secs.len() == 1 && secs[0] == 0 {
            return String::new();
        }
        if let Some(d) = step_of(&secs, 60) {
            return i18n::tf!("every {d} s", "每 {d} 秒");
        }
        i18n::tf!("at second {}", "第 {} 秒", values_text(&secs, None))
    }

    /// Quartz 日/周字段的人话:受限侧给文字,? 侧不提
    fn describe_date_quartz(&self) -> String {
        let dow_range_text = |dows: &[u32]| -> String {
            ranges_of(dows)
                .iter()
                .map(|(a, b)| {
                    if a == b {
                        i18n::tf!("every {}", "每周{}", dow_name(*a))
                    } else {
                        i18n::tf!("every {}-{}", "每周{}-周{}", dow_name(*a), dow_name(*b))
                    }
                })
                .collect::<Vec<_>>()
                .join(i18n::t!(", ", "、"))
        };
        // 月份受限时"每月X日"简化成"X日"(在"1月"上下文里再说"每月"是冗余)
        let in_month = on(&self.month, 0).len() != 12;
        let dom_text = match &self.dom_rule {
            DayRule::Any => i18n::t!("every day", "每天").to_string(),
            DayRule::Set => {
                let doms = on(&self.dom, 0);
                if doms.len() == 31 {
                    i18n::t!("every day", "每天").to_string()
                } else if in_month {
                    i18n::tf!("day {}", "{}日", values_text(&doms, None))
                } else {
                    i18n::tf!("on day {}", "每月{}日", values_text(&doms, None))
                }
            }
            DayRule::LastDom => i18n::t!("last day of month", "每月最后一天").into(),
            DayRule::LastDomMinus(n) => {
                i18n::tf!("day {} to last of month", "每月倒数第 {} 天", n + 1)
            }
            DayRule::NearWeekday(0) => {
                i18n::t!("last weekday of month", "每月最后一个工作日").into()
            }
            DayRule::NearWeekday(n) => {
                i18n::tf!("weekday nearest day {}", "每月{}日最近工作日", n)
            }
            DayRule::LastDow(q) => {
                i18n::tf!("last {} of month", "每月最后一个周{}", dow_name(q - 1))
            }
            DayRule::NthDow(q, m) => {
                i18n::tf!("{}th {} of month", "每月第{}个周{}", m, dow_name(q - 1))
            }
        };
        let dow_text = match &self.dow_rule {
            DayRule::Any => i18n::t!("every day", "每天").to_string(),
            DayRule::Set => {
                let dows = on(&self.dow, 0);
                if dows.len() == 7 {
                    i18n::t!("every day", "每天").to_string()
                } else {
                    dow_range_text(&dows)
                }
            }
            DayRule::LastDow(q) => {
                i18n::tf!("last {} of month", "每月最后一个周{}", dow_name(q - 1))
            }
            DayRule::NthDow(q, m) => {
                i18n::tf!("{}th {} of month", "每月第{}个周{}", m, dow_name(q - 1))
            }
            _ => i18n::t!("every day", "每天").to_string(),
        };
        // dom 与 dow 一侧是 '?'(Any)时另一侧就是约束;双受限(规范禁止,宽松收)
        // 用 " 或 ";双 ? 即每天
        let day = match (&self.dom_rule, &self.dow_rule) {
            (DayRule::Any, DayRule::Any) => i18n::t!("every day", "每天").to_string(),
            (DayRule::Any, _) => dow_text,
            (_, DayRule::Any) => dom_text,
            (_, _) => {
                i18n::tf!("{} or {}", "{} 或 {}", dom_text, dow_text)
            }
        };
        // 月份受限时拼月份(复用标准路径的月份文本格式)
        let months = on(&self.month, 0);
        if months.len() == 12 {
            day
        } else {
            i18n::tf!("in month(s) {}: {}", "{}月{}", values_text(&months, None), day)
        }
    }

    fn describe_time(&self) -> String {
        let mins = on(&self.minute, 0);
        let hours = on(&self.hour, 0);
        let hour_step = step_of(&hours, 24);
        let min_step = step_of(&mins, 60);
        if mins.len() == 60 && hours.len() == 24 {
            return i18n::t!("every minute", "每分钟").into();
        }
        let hour_text = if hours.len() == 24 {
            String::new()
        } else if let Some(d) = hour_step {
            i18n::tf!("every {d} h", "每 {d} 小时")
        } else {
            i18n::tf!("hours {}", "{} 点", values_text(&hours, None))
        };
        if mins.len() == 60 {
            if hour_text.is_empty() {
                i18n::t!("every hour", "每小时").into()
            } else {
                i18n::tf!("every hour of {hour_text}", "{hour_text}的每小时")
            }
        } else if hour_text.is_empty() && mins.len() == 1 && mins[0] == 0 {
            // "0 * * * *":整点触发,习惯就叫每小时
            i18n::t!("every hour", "每小时").into()
        } else if hour_text.is_empty() && min_step.is_none() {
            i18n::tf!("every hour at minute {}", "每小时第 {} 分", values_text(&mins, None))
        } else if let Some(d) = min_step {
            if hour_text.is_empty() {
                i18n::tf!("every {d} min", "每 {d} 分钟")
            } else {
                i18n::tf!("every {d} min of {hour_text}", "{hour_text}的每 {d} 分钟")
            }
        } else {
            // 时:分 点列(同一小时内的多个分合并为 hh:mm1、mm2)
            let mut parts = Vec::new();
            for h in &hours {
                let h = *h as usize;
                let ms: Vec<String> = (0..60)
                    .filter(|m| self.minute[*m as usize] && self.hour[h])
                    .map(|m| format!("{m:02}"))
                    .collect();
                if ms.is_empty() {
                    continue;
                }
                parts.push(format!("{h:02}:{}", compress_text(&ms)));
            }
            if parts.len() == 1 {
                parts.remove(0)
            } else {
                parts.join(i18n::t!(", ", "、"))
            }
        }
    }

    fn describe_date(&self) -> String {
        let months = on(&self.month, 0);
        let doms = on(&self.dom, 0);
        let dows = on(&self.dow, 0);
        let dow_all = self.dow_all;
        let dom_all = self.dom_all;
        let mon_all = months.len() == 12;
        let dow_text = || -> String {
            ranges_of(&dows)
                .iter()
                .map(|(a, b)| {
                    if a == b {
                        i18n::tf!("every {}", "每周{}", dow_name(*a))
                    } else {
                        i18n::tf!("every {}-{}", "每周{}-周{}", dow_name(*a), dow_name(*b))
                    }
                })
                .collect::<Vec<_>>()
                .join(i18n::t!(", ", "、"))
        };
        let dom_text = || -> String {
            i18n::tf!("on day {}", "每月{}日", values_text(&doms, None))
        };
        let mon_text = |s: &str| -> String {
            i18n::tf!("in month(s) {}: {}", "{}月{}", values_text(&months, None), s)
        };
        if mon_all && dom_all && dow_all {
            return i18n::t!("every day", "每天").into();
        }
        if mon_all {
            if dom_all && dow_all {
                i18n::t!("every day", "每天").into()
            } else if dom_all {
                dow_text()
            } else if dow_all {
                dom_text()
            } else {
                i18n::tf!("{} or {}", "{} 或 {}", dom_text(), dow_text())
            }
        } else if dom_all && dow_all {
            mon_text(&i18n::t!("every day", "每天").to_string())
        } else if dom_all {
            // 月份受限+dow:逐月逐周太啰嗦,取首个;完整集合由 next 列表兜底
            mon_text(&i18n::tf!("every {}", "每周{}", dow_name(dows[0])))
        } else if dow_all {
            mon_text(&i18n::tf!("on day {}", "{}日", values_text(&doms, None)))
        } else {
            mon_text(&i18n::tf!(
                "on day {} or every {}",
                "{}日 或 每周{}",
                values_text(&doms, None),
                dow_name(dows[0])
            ))
        }
    }
}

/// 某年月的天数
fn last_day_of(y: i32, m: u32) -> u32 {
    chrono::NaiveDate::from_ymd_opt(y, m, 1)
        .and_then(|d| d.checked_add_months(chrono::Months::new(1)))
        .map(|next| (next - chrono::Duration::days(1)).day())
        .unwrap_or(31)
}

/// 周几的名字(0=周日;描述文本用,随界面语言)
fn dow_name(v: u32) -> &'static str {
    match v {
        0 => i18n::t!("Sun", "日"),
        1 => i18n::t!("Mon", "一"),
        2 => i18n::t!("Tue", "二"),
        3 => i18n::t!("Wed", "三"),
        4 => i18n::t!("Thu", "四"),
        5 => i18n::t!("Fri", "五"),
        _ => i18n::t!("Sat", "六"),
    }
}

/// 排序值压成连续区间段 [(a,b)]
fn ranges_of(v: &[u32]) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for &x in v {
        match out.last_mut() {
            Some(r) if r.1 + 1 == x => r.1 = x,
            _ => out.push((x, x)),
        }
    }
    out
}

/// 集合里为 true 的下标(按字段基址偏移)
fn on(field: &[bool], base: usize) -> Vec<u32> {
    field
        .iter()
        .enumerate()
        .filter(|(_, v)| **v)
        .map(|(i, _)| (i + base) as u32)
        .collect()
}

/// 集合是等差步进(≥3 个元素、公差 > 1)时返回公差
fn step_of(v: &[u32], max_n: usize) -> Option<u32> {
    if v.len() < 3 || v.len() >= max_n {
        return None;
    }
    let d = v[1] - v[0];
    if d <= 1 {
        return None;
    }
    v.windows(2).all(|w| w[1] - w[0] == d).then_some(d)
}

/// 排序后的值压成 "1-5、15" 形式
fn values_text(v: &[u32], names: Option<&[&str]>) -> String {
    let txt = compress_text(&v.iter().map(|x| x.to_string()).collect::<Vec<_>>());
    let sep = i18n::t!(", ", "、");
    match names {
        Some(names) => txt
            .split(sep)
            .map(|seg| {
                seg.split('-')
                    .map(|x| match x.parse::<usize>() {
                        Ok(i) if i < names.len() => names[i].to_string(),
                        _ => x.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("-")
            })
            .collect::<Vec<_>>()
            .join(i18n::t!(", ", "、")),
        None => txt,
    }
}

/// 已格式化的字符串列表压成 "a-b、c":相邻数字合并为区间,
/// 合并的两端与单项都用原文(保留 "00" 这类前导零)
fn compress_text(items: &[String]) -> String {
    let nums: Vec<Option<u32>> = items.iter().map(|s| s.parse::<u32>().ok()).collect();
    let mut out = String::new();
    let mut i = 0;
    while i < nums.len() {
        if let Some(start) = nums[i] {
            let mut j = i;
            while j + 1 < nums.len() && nums[j + 1] == Some(nums[j].unwrap() + 1) {
                j += 1;
            }
            if j > i && nums[j].unwrap() - start > 1 {
                out.push_str(&format!("{}-{}", items[i], items[j]));
            } else {
                out.push_str(&items[i]);
            }
            i = j + 1;
        } else {
            out.push_str(&items[i]);
            i += 1;
        }
        if i < nums.len() {
            out.push_str(i18n::t!(", ", "、"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v() -> serde_json::Value {
        serde_json::from_str(include_str!("../tests/data/cron_vectors.json")).unwrap()
    }

    fn parse_dt(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").unwrap()
    }

    /// python 暴力逐分钟匹配生成的基准(与本实现无共同代码)
    #[test]
    fn next_n_matches_bruteforce_reference() {
        let v = v();
        let start = parse_dt(v["start"].as_str().unwrap());
        for (expr, want) in v["vectors"].as_object().unwrap() {
            let c = parse(expr).unwrap_or_else(|e| panic!("{expr}: {e}"));
            let got: Vec<String> = c
                .next_n(start, 5)
                .iter()
                .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
                .collect();
            let want: Vec<String> = want.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
            assert_eq!(got, want, "{expr}");
        }
    }

    /// Quartz 6/7 段向量:python 暴力匹配(独立实现,秒粒度)签出的触发序列。
    /// 周映射(1=SUN)、L/W/# 的语义只有真服务器和独立实现能钉住
    #[test]
    fn quartz_next_n_matches_bruteforce_reference() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../tests/data/cron_quartz_vectors.json")).unwrap();
        for item in v.as_array().unwrap() {
            let expr = item["expr"].as_str().unwrap();
            let start = NaiveDateTime::parse_from_str(item["after"].as_str().unwrap(), "%Y-%m-%d %H:%M:%S").unwrap();
            let want: Vec<String> = item["next"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_string())
                .collect();
            let c = parse(expr).unwrap_or_else(|e| panic!("{expr}: {e}"));
            let got: Vec<String> = c
                .next_n(start, want.len().max(1))
                .iter()
                .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
                .collect();
            assert_eq!(got, want, "{expr}");
        }
    }

    /// Quartz describe 双语:秒描述 + L/W/# 人话
    #[test]
    fn quartz_describe_bilingual() {
        let cases = [
            ("0/15 * * * * ?", "每 15 秒", "every 15 s"),
            ("0 30 9 ? * MON-FRI", "每周一-周五 09:30", "every Mon-Fri 09:30"),
            ("0 0 0 * * ?", "每天 00:00", "every day 00:00"),
            ("0 59 23 L * ?", "每月最后一天 23:59", "last day of month 23:59"),
            ("0 0 10 L-2 * ?", "每月倒数第 3 天 10:00", "day 3 to last of month 10:00"),
            ("0 0 12 15W * ?", "每月15日最近工作日 12:00", "weekday nearest day 15 12:00"),
            ("0 0 10 LW * ?", "每月最后一个工作日 10:00", "last weekday of month 10:00"),
            ("0 0 17 ? * 6L", "每月最后一个周五 17:00", "last Fri of month 17:00"),
            ("0 0 8 ? * 6#3", "每月第3个周五 08:00", "3th Fri of month 08:00"),
            ("0 0 0 1 1 ? 2027", "1月1日 00:00", "in month(s) 1: day 1 00:00"),
            ("5 30 9 * * ?", "每天 09:30 第 5 秒", "every day 09:30 at second 5"),
        ];
        for (expr, zh, en) in cases {
            let c = parse(expr).unwrap_or_else(|e| panic!("{expr}: {e}"));
            assert_eq!(c.describe(), zh, "{expr} 中文");
            let _s = i18n::english_scope(true);
            assert_eq!(c.describe(), en, "{expr} 英文");
            drop(_s);
        }
    }

    /// 6/7 段全部星号 = 每秒触发,是合法 Quartz(批次122 起支持)
    #[test]
    fn quartz_all_stars_are_valid() {
        let c = parse("* * * * * *").unwrap();
        assert!(c.quartz);
        assert!(c.second.iter().all(|v| *v));
        let c = parse("* * * * * * *").unwrap();
        assert!(c.quartz && c.year.is_some());
        let c = parse("0 30 9 ? * MON-FRI").unwrap();
        assert!(c.quartz);
    }

    /// 5 段行为不变:秒恒 0、next 仍是分钟粒度(现有向量同样过)
    #[test]
    fn standard_fields_stay_minute_grained() {
        let c = parse("*/5 * * * *").unwrap();
        assert!(!c.quartz);
        assert_eq!(c.second[..].iter().filter(|v| **v).count(), 1);
        let c = parse("0 30 9 ? * MON-FRI").unwrap();
        assert!(c.quartz);
    }

    /// describe 随界面语言:英文的频率型描述统一以 "every " 开头(与
    /// describe() 的日期前缀冗余判断耦合,这里锁住形态)
    #[test]
    fn describe_bilingual() {
        let cases = [
            ("0 9 * * 1-5", "每周一-周五 09:00", "every Mon-Fri 09:00"),
            ("*/5 * * * *", "每 5 分钟", "every 5 min"),
            ("0 * * * *", "每小时", "every hour"),
            ("10-40/10 8-18/3 * * *", "每 3 小时的每 10 分钟", "every 10 min of every 3 h"),
            (
                "0 */3 * * *",
                "每天 00:00、03:00、06:00、09:00、12:00、15:00、18:00、21:00",
                "every day 00:00, 03:00, 06:00, 09:00, 12:00, 15:00, 18:00, 21:00",
            ),
            ("* * * * *", "每分钟", "every minute"),
            ("30 2 * * *", "每天 02:30", "every day 02:30"),
            ("0 9 * * 1-5", "每周一-周五 09:00", "every Mon-Fri 09:00"),
            ("0 0 1 * *", "每月1日 00:00", "on day 1 00:00"),
        ];
        for (expr, zh, en) in cases {
            let c = parse(expr).unwrap();
            assert_eq!(c.describe(), zh, "{expr} 中文");
            let _s = i18n::english_scope(true);
            assert_eq!(c.describe(), en, "{expr} 英文");
            drop(_s);
        }
    }

    /// 非法表达式(与 python 参考口径一致)必须报错,且消息带字段名。
    /// 6 星不再是错误(批次122 起 6/7 段 = Quartz),只保留"段数不对"的 4 星
    #[test]
    fn rejects_malformed() {
        let bad = [
            ("* * * *", "段"),
            ("* * * * * * * *", "段"),
            ("60 * * * *", "分"),
            ("* 24 * * *", "时"),
            ("* * 0 * *", "日"),
            ("* * 32 * *", "日"),
            ("* * * 13 *", "月"),
            ("* * * * 8", "周"),
            ("a * * * *", "分"),
            ("*/0 * * * *", "步进"),
            ("1-5-10 * * * *", "分"),
            ("1/5/9 * * * *", "分"),
            ("", "空"),
            ("@never", "段"),
            ("1,,2 * * * *", "逗号"),
            ("* * 5-2 * *", "起点"),
        ];
        for (expr, needle) in bad {
            let err = parse(expr).unwrap_err();
            assert!(err.contains(needle), "{expr:?}: {err}");
        }
    }

    #[test]
    fn dow_seven_is_sunday_and_macros_expand() {
        // 0 与 7 都是周日;宏展开为等价表达式
        // 7 存进集合(原始值),匹配时归一为周日
        let c = parse("0 0 * * 7").unwrap();
        assert!(c.dow[7]);
        assert_eq!(parse("@daily").unwrap().raw, "0 0 * * *");
        let c = parse("@yearly").unwrap();
        assert!(c.month[1] && c.dom[1]);
        // 宏是字面匹配:大小写变体不是宏,按普通表达式解析会失败
        assert!(parse("@YEARLY").is_err());
    }

    #[test]
    fn describe_covers_common_shapes() {
        assert_eq!(parse("* * * * *").unwrap().describe(), "每分钟");
        assert_eq!(parse("*/5 * * * *").unwrap().describe(), "每 5 分钟");
        assert_eq!(parse("0 * * * *").unwrap().describe(), "每小时");
        assert_eq!(parse("30 2 * * *").unwrap().describe(), "每天 02:30");
        assert_eq!(parse("0 9 * * 1-5").unwrap().describe(), "每周一-周五 09:00");
        assert_eq!(parse("0 0 1 * *").unwrap().describe(), "每月1日 00:00");
        assert_eq!(parse("0 0 1 1 *").unwrap().describe(), "1月1日 00:00");
        // dom 与 dow 都受限:OR 语义要体现在描述里
        let d = parse("10 8 1,15 * 1").unwrap().describe();
        assert!(d.contains("每月1、15日") && d.contains("每周一") && d.contains(" 或 "), "{d}");
        // 月份受限
        assert_eq!(parse("0 0 1 1 *").unwrap().describe(), "1月1日 00:00");
        let d = parse("0 12 * JAN-MAR *").unwrap().describe();
        assert!(d.contains("1-3月") && d.contains("12:00"), "{d}");
    }

    /// 无一年内触发的表达式:next_n 返回空而不是死循环
    /// 单值带步进 = 该值起到字段上限(vixie cron 语义):"5/15" → 5,20,35,50
    #[test]
    fn single_value_step_expands_to_max() {
        let c = parse("5/15 * * * *").unwrap();
        let on: Vec<u32> = c
            .minute
            .iter()
            .enumerate()
            .filter(|(_, v)| **v)
            .map(|(i, _)| i as u32)
            .collect();
        assert_eq!(on, [5, 20, 35, 50], "{:?}", on);
    }

    #[test]
    fn impossible_field_terminates() {
        // 2 月 30 日不存在
        let c = parse("0 0 30 2 *").unwrap();
        let start = NaiveDateTime::parse_from_str("2026-06-15T10:30:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        assert!(c.next_n(start, 3).is_empty());
    }
}

/// Quartz 语义变异(批次122):周映射 / L / W / # / 年过滤的错法必须被向量测试钉住
#[cfg(test)]
mod quartz_mutation_checks {
    use super::*;

    #[test]
    fn quartz_semantics_are_locked() {
        // Quartz 1=SUN..7=SAT:数字 2 是周一,不是周二(标准 cron 2=TUE)
        let c = parse("0 0 12 ? * 2").unwrap();
        let start = NaiveDateTime::parse_from_str("2026-01-05T10:20:03", "%Y-%m-%dT%H:%M:%S").unwrap();
        let hit = c.next_n(start, 1);
        assert_eq!(hit[0].format("%Y-%m-%d %H:%M:%S").to_string(), "2026-01-05 12:00:00", "Quartz 2=周一(当天 12 点还没过)");

        // 6L = 最后一个周五,不是"周五的最后一天"也不是周六
        let c = parse("0 0 17 ? * 6L").unwrap();
        let hit = c.next_n(start, 1)[0];
        assert_eq!(hit.format("%Y-%m-%d %H:%M:%S").to_string(), "2026-01-30 17:00:00");

        // 15W:2026-01-15 是周四 → 15 号本身;2026-02-15 是周日 → 16 号(周一)
        let c = parse("0 0 12 15W * ?").unwrap();
        let hits = c.next_n(start, 2);
        assert_eq!(hits[0].format("%Y-%m-%d").to_string(), "2026-01-15");
        assert_eq!(hits[1].format("%Y-%m-%d").to_string(), "2026-02-16");

        // 年字段过滤:2027 只在 2027 触发,2026 全年空;
        // 年列表 2027,2029 必须跳过 2028(不过滤的话第二个触发是 2028-01-01)
        let c = parse("0 0 0 1 1 ? 2027").unwrap();
        let start26 = NaiveDateTime::parse_from_str("2026-06-01T00:00:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        let hit = c.next_n(start26, 1);
        assert_eq!(hit[0].format("%Y-%m-%d %H:%M:%S").to_string(), "2027-01-01 00:00:00");
        let c = parse("0 0 0 1 1 ? 2027,2029").unwrap();
        let hits = c.next_n(start26, 2);
        assert_eq!(hits[0].format("%Y-%m-%d").to_string(), "2027-01-01");
        assert_eq!(hits[1].format("%Y-%m-%d").to_string(), "2029-01-01");

        // ? 与 * 的 OR 差异:dom=? dow=MON(只看周);dom=1 dow=?(只看日)
        let c = parse("0 0 12 1 * ?").unwrap();
        let hit = c.next_n(start, 1)[0];
        assert_eq!(hit.format("%Y-%m-%d").to_string(), "2026-02-01", "dom=1 dow=? → 每月 1 日(下一个是 2 月 1 日)");
    }
}
