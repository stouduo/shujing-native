//! 时间戳工具的纯逻辑(批次133):多精度识别(秒/毫秒/微秒/纳秒)、多格式输出、
//! 命名时区换算(chrono-tz,DST 正确)、日期加减(月按日历钳到月末)、日期差、
//! 常用里程碑。无 UI;所有边界用本文件单测钉住。

use chrono::{DateTime, Duration, Local, Months, TimeZone as _, Utc};
use chrono_tz::Tz;
use i18n::{t, tf};

/// 时间戳的精度档。按数量级识别(主流工具的通用口径):
/// |v| < 1e11 → 秒,< 1e14 → 毫秒,< 1e17 → 微秒,否则纳秒
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Secs,
    Millis,
    Micros,
    Nanos,
}

impl Unit {
    pub fn zh_en(self) -> (&'static str, &'static str) {
        match self {
            Unit::Secs => ("秒", "seconds"),
            Unit::Millis => ("毫秒", "milliseconds"),
            Unit::Micros => ("微秒", "microseconds"),
            Unit::Nanos => ("纳秒", "nanoseconds"),
        }
    }

    /// 该精度的一个单位等于多少毫秒
    fn ms_scale(self) -> f64 {
        match self {
            Unit::Secs => 1_000.0,
            Unit::Millis => 1.0,
            Unit::Micros => 1e-3,
            Unit::Nanos => 1e-6,
        }
    }
}

/// 识别出的一个时刻:精度档 + 统一存成毫秒(展示精度 .3f;纳秒/微秒输入的
/// 尾数不展示,要原值复制就用输入本身)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moment {
    pub unit: Unit,
    pub ms: i64,
}

/// 识别时间戳文本 → 精度档 + 毫秒时刻(按数量级自动识别)。
/// 接受整数与带小数的秒("1796309100.512"),接受负数(1970 前)。
/// 小数按所在精度换算成毫秒并就近取整。
pub fn detect(input: &str) -> Result<Moment, String> {
    detect_in(input, None)
}

/// 解析时间戳文本。`unit` 给定精度档时按它换算(单位下拉选了"秒 / 毫秒 / …":
/// 13 位数选"秒"就是一个很远的时间,不替用户猜),None 则按数量级自动识别。
pub fn detect_in(input: &str, unit: Option<Unit>) -> Result<Moment, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err(t!("Enter a timestamp", "请输入时间戳").to_string());
    }
    let v: f64 = s
        .parse()
        .map_err(|_| t!("Cannot parse (a number is expected)", "无法解析(需为数字)").to_string())?;
    if !v.is_finite() {
        return Err(t!("Cannot parse (a number is expected)", "无法解析(需为数字)").to_string());
    }
    let a = v.abs();
    let (unit, scale) = match unit {
        Some(u) => (u, u.ms_scale()),
        None if a < 1e11 => (Unit::Secs, 1_000.0),
        None if a < 1e14 => (Unit::Millis, 1.0),
        None if a < 1e17 => (Unit::Micros, 1e-3),
        None => (Unit::Nanos, 1e-6),
    };
    let ms = (v * scale).round();
    if !ms.is_finite() || ms.abs() > 9.0e15 {
        // i64 毫秒够写 ~29 万年,这里只是把离谱的输入(如 1e30)拦成可读错误
        return Err(t!("Out of the representable range", "超出可表示范围").to_string());
    }
    Ok(Moment {
        unit,
        ms: ms as i64,
    })
}

fn local_dt(ms: i64) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(ms).single()
}

/// 本地时间 "2026-12-04 16:30:00.123"
pub fn local_string(ms: i64) -> String {
    local_dt(ms)
        .map(|d| d.format("%Y-%m-%d %H:%M:%S%.3f").to_string())
        .unwrap_or_else(|| t!("Out of range", "超出范围").to_string())
}

/// UTC 时间,同格式带 UTC 后缀
pub fn utc_string(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .map(|d| format!("{} UTC", d.format("%Y-%m-%d %H:%M:%S%.3f")))
        .unwrap_or_else(|| t!("Out of range", "超出范围").to_string())
}

/// 本机时区的 ISO 8601(带偏移),如 "2026-12-04T16:30:00.123+08:00"
pub fn iso_string(ms: i64) -> String {
    local_dt(ms)
        .map(|d| d.format("%Y-%m-%dT%H:%M:%S%.3f%:z").to_string())
        .unwrap_or_else(|| t!("Out of range", "超出范围").to_string())
}

/// 相对时间:相对 `now_ms` 的"多久之前/之后"。45 秒内算"刚刚"
pub fn relative(ms: i64, now_ms: i64) -> String {
    // saturating:UI 路径的入参有界(detect_in 钳 ±9e15),但这是 pub fn,
    // 极端入参不该溢出回绕
    let delta = now_ms.saturating_sub(ms);
    if delta.abs() < 45_000 {
        return t!("just now", "刚刚").to_string();
    }
    let span = human_span(delta.abs());
    if delta > 0 {
        tf!("{} ago", "{}前", span)
    } else {
        tf!("{} later", "{}后", span)
    }
}

/// 一段时长的可读拆解(非负):秒/天/小时/分钟或更大单位,跳过零段
pub fn human_span(ms: i64) -> String {
    let v = ms.max(0);
    let total_min = v / 60_000;
    let days = total_min / 1_440;
    let hours = (total_min % 1_440) / 60;
    let mins = total_min % 60;
    if v < 1_000 {
        return t!("under 1 second", "不足 1 秒").to_string();
    }
    // 1–59 秒档:此前直接落到分钟分支,mins=0 显示「0 分钟」
    if v < 60_000 {
        return tf!("{}s", "{} 秒", v / 1_000);
    }
    if days > 0 && days < 365 {
        return if hours > 0 {
            tf!("{days}d {hours}h", "{days} 天 {hours} 小时")
        } else {
            tf!("{days}d", "{days} 天")
        };
    }
    if days >= 365 {
        let years = days / 365;
        let rd = days % 365;
        return tf!("{years}y {rd}d", "{years} 年 {rd} 天");
    }
    if total_min >= 60 {
        return if mins > 0 {
            tf!("{hours}h {mins}m", "{hours} 小时 {mins} 分钟")
        } else {
            tf!("{hours}h", "{hours} 小时")
        };
    }
    tf!("{mins}m", "{mins} 分钟")
}

/// 时区互转的源/目标可选表:None = 本机时区(与 zones() 并排供下拉用)
pub fn zone_options() -> [(&'static str, &'static str, Option<Tz>); 7] {
    [
        ("本机", "Local", None),
        ("UTC", "UTC", Some(chrono_tz::UTC)),
        ("上海", "Shanghai", Some(chrono_tz::Asia::Shanghai)),
        ("东京", "Tokyo", Some(chrono_tz::Asia::Tokyo)),
        ("伦敦", "London", Some(chrono_tz::Europe::London)),
        ("纽约", "New York", Some(chrono_tz::America::New_York)),
        ("洛杉矶", "Los Angeles", Some(chrono_tz::America::Los_Angeles)),
    ]
}

/// 把"某时区的墙上时间"解析成时刻(时区互转的入口)。
/// 输入带时区后缀(RFC 3339 的 Z / ±hh:mm)时优先按其自身;
/// 朴素写法(2026-03-10 09:00 等)按 source 时区解释——None 即本机。
/// 恰逢夏令时回拨产生两个同读时刻时取较早者;跳变导致不存在的时刻如实报错。
pub fn parse_in_zone(s: &str, source: Option<Tz>) -> Result<Moment, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err(t!("Enter a date and time", "请输入日期时间").to_string());
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Ok(Moment {
            unit: Unit::Millis,
            ms: dt.timestamp_millis(),
        });
    }
    // RFC 2822(HTTP Date)自带偏移,与时区选择无关
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(s) {
        return Ok(Moment {
            unit: Unit::Millis,
            ms: dt.timestamp_millis(),
        });
    }
    const NAIVE: [&str; 6] = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y/%m/%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y/%m/%d %H:%M",
        "%Y-%m-%dT%H:%M:%S",
    ];
    for fmt in NAIVE {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
            return naive_ms_in_zone(&naive, source).map(|ms| Moment {
                unit: Unit::Millis,
                ms,
            });
        }
    }
    // 纯日期(无时分):NaiveDateTime 解析不了(缺时字段必返 NotEnough),按所选
    // 时区的当天 00:00 解释(parse_input 一直认得,这里别落后)
    for fmt in ["%Y-%m-%d", "%Y/%m/%d"] {
        if let Ok(d) = chrono::NaiveDate::parse_from_str(s, fmt) {
            if let Some(naive) = d.and_hms_opt(0, 0, 0) {
                return naive_ms_in_zone(&naive, source).map(|ms| Moment {
                    unit: Unit::Millis,
                    ms,
                });
            }
        }
    }
    Err(tf!(
        "Cannot parse. Supported: {}",
        "无法解析。支持:{} 等",
        "2026-03-10 09:00 / 2026-03-10T09:00:00Z"
    ))
}

/// 朴素墙上时间按所选时区折成毫秒。Some(时区)/本机同一套契约:回拨重影取较早的
/// 一个,跳变不存在的时刻如实报错(此前本机分支静默退回按 UTC 解释,差好几个小时)
fn naive_ms_in_zone(naive: &chrono::NaiveDateTime, source: Option<Tz>) -> Result<i64, String> {
    // 两个分支返回的 DateTime 类型不同,先各自折成毫秒再统一处理重影/跳变
    let resolved = match source {
        Some(tz) => tz.from_local_datetime(naive).map(|d| d.timestamp_millis()),
        None => Local.from_local_datetime(naive).map(|d| d.timestamp_millis()),
    };
    match resolved {
        chrono::LocalResult::Single(ms) => Ok(ms),
        chrono::LocalResult::Ambiguous(a, _) => Ok(a),
        chrono::LocalResult::None => Err(t!(
            "That wall-clock time does not exist in this zone (DST gap)",
            "该墙上时刻在此时区不存在(夏令时跳变)"
        )
        .to_string()),
    }
}

/// 常用时区(chrono-tz,含 DST):展示顺序 = 本机之外最常用的几个
pub fn zones() -> [(&'static str, &'static str, Tz); 6] {
    [
        ("UTC", "UTC", chrono_tz::UTC),
        ("上海", "Shanghai", chrono_tz::Asia::Shanghai),
        ("东京", "Tokyo", chrono_tz::Asia::Tokyo),
        ("伦敦", "London", chrono_tz::Europe::London),
        ("纽约", "New York", chrono_tz::America::New_York),
        ("洛杉矶", "Los Angeles", chrono_tz::America::Los_Angeles),
    ]
}

/// 某时刻在某时区的本地时间("2026-12-04 03:30:00.123")
pub fn zone_string(ms: i64, tz: Tz) -> String {
    let utc = Utc.timestamp_millis_opt(ms).single();
    match utc {
        Some(d) => d.with_timezone(&tz).format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        None => t!("Out of range", "超出范围").to_string(),
    }
}

/// 某时刻在某时区的墙上时间;None = 本机时区
pub fn zone_string_opt(ms: i64, tz: Option<Tz>) -> String {
    match tz {
        Some(tz) => zone_string(ms, tz),
        None => local_string(ms),
    }
}

/// 全部 IANA 时区(chrono-tz 收录的规范名,按字母序):给可搜索的时区选择器用。
/// "本机"档由调用方另加——本机时区没有可移植的 IANA 名
pub fn all_zones() -> &'static [Tz] {
    &chrono_tz::TZ_VARIANTS
}

/// IANA 时区名(选择器的显示与搜索用)
pub fn zone_name(tz: Tz) -> &'static str {
    tz.name()
}

/// 时区选择器的档位 → 时区:0 = 本机(None),其余 = `all_zones()` 的下标 + 1;
/// 越界的档位按本机
pub fn zone_pick(index: usize) -> Option<Tz> {
    index.checked_sub(1).and_then(|i| all_zones().get(i).copied())
}

/// 宽松解析日期文本 → 毫秒时刻。支持:
/// ISO 8601(带 Z / ±偏移)、RFC 2822(HTTP Date)、常见 "2026-11-28 10:30:00"
/// 及斜杠/缺秒/纯日期等写法。无时区的按本机时区。
pub fn parse_input(s: &str) -> Result<i64, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err(t!("Enter a date", "请输入日期").to_string());
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(dt.timestamp_millis());
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(s) {
        return Ok(dt.timestamp_millis());
    }
    const NAIVE: [&str; 8] = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y/%m/%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y/%m/%d %H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d",
        "%Y/%m/%d",
    ];
    for fmt in NAIVE {
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
            return Ok(local_or_utc(&dt));
        }
    }
    for fmt in ["%Y-%m-%d", "%Y/%m/%d"] {
        if let Ok(d) = chrono::NaiveDate::parse_from_str(s, fmt) {
            if let Some(t) = d.and_hms_opt(0, 0, 0) {
                return Ok(local_or_utc(&t));
            }
        }
    }
    Err(tf!(
        "Cannot parse. Supported: {}",
        "无法解析。支持:{} 等",
        "2026-11-28 10:30:00 / 2026-11-28T10:30:00Z / 2026/11/28"
    ))
}

/// 无时区的朴素时间按本机时区;恰逢跳时(少见)则退回按 UTC
fn local_or_utc(dt: &chrono::NaiveDateTime) -> i64 {
    dt.and_local_timezone(Local)
        .single()
        .map(|d| d.timestamp_millis())
        .unwrap_or_else(|| dt.and_utc().timestamp_millis())
}

/// 日期加减:年月按日历(月溢出钳到月末),天/时分秒按固定时长。
/// 各分量可负。返回结果毫秒。
pub fn add(
    base_ms: i64,
    years: i64,
    months: i64,
    days: i64,
    hours: i64,
    mins: i64,
    secs: i64,
) -> Result<i64, String> {
    let base = local_dt(base_ms).ok_or_else(|| t!("Invalid base date", "基准日期无效").to_string())?;
    // 分量是用户任意输入的 i64,一切运算都要 checked:此前 years*12 溢出、
    // Duration::days(...)(expect)与 NaiveDateTime + TimeDelta(expect)在
    // release 里都会直接 panic(时刻加减里输个 1e13 就崩整个 App)
    let oor = || t!("Out of the representable range", "超出可表示范围").to_string();
    let total_months = years
        .checked_mul(12)
        .and_then(|m| m.checked_add(months))
        .ok_or_else(oor)?;
    let dt = if total_months >= 0 {
        base.checked_add_months(Months::new(
            u32::try_from(total_months).map_err(|_| oor())?,
        ))
    } else {
        // -(i64::MIN) 溢出,借道 i128
        base.checked_sub_months(Months::new(
            u32::try_from(-(total_months as i128)).map_err(|_| oor())?,
        ))
    }
    .ok_or_else(oor)?;
    let delta = Duration::try_days(days).ok_or_else(oor)?;
    let delta = delta
        .checked_add(&Duration::try_hours(hours).ok_or_else(oor)?)
        .ok_or_else(oor)?;
    let delta = delta
        .checked_add(&Duration::try_minutes(mins).ok_or_else(oor)?)
        .ok_or_else(oor)?;
    let delta = delta
        .checked_add(&Duration::try_seconds(secs).ok_or_else(oor)?)
        .ok_or_else(oor)?;
    let dt = dt.checked_add_signed(delta).ok_or_else(oor)?;
    Ok(dt.timestamp_millis())
}

/// 常用里程碑(秒):(zh, en, 说明用时刻)。展示时换算成本地日期
pub fn milestones() -> [(&'static str, &'static str, i64); 4] {
    [
        ("Unix 纪元", "Unix epoch", 0),
        ("32 位上限(2038 问题)", "32-bit limit (Y2038)", 2_147_483_647),
        ("2100-01-01", "2100-01-01", 4_102_444_800),
        ("9999-12-31 23:59:59", "9999-12-31 23:59:59", 253_402_300_799),
    ]
}

// ---------------------------------------------------------------- 单测

#[cfg(test)]
mod tz_tests {
    use super::*;
    use chrono::Timelike as _;

    #[test]
    fn parse_in_zone_interprets_wall_clock() {
        let ny = zone_options()[5].2.unwrap();
        // 纽约的 09:00 冬令时(UTC-5)= UTC 14:00
        let m = parse_in_zone("2026-01-15 09:00", Some(ny)).unwrap();
        let utc = Utc.timestamp_millis_opt(m.ms).single().unwrap();
        assert_eq!(utc.hour(), 14);
        // 同一墙上时间在夏令时(UTC-4)= UTC 13:00
        let m = parse_in_zone("2026-07-15 09:00", Some(ny)).unwrap();
        let utc = Utc.timestamp_millis_opt(m.ms).single().unwrap();
        assert_eq!(utc.hour(), 13);
        // 带时区后缀的输入优先按其自身,不受源时区影响
        let m = parse_in_zone("2026-01-15T09:00:00Z", Some(ny)).unwrap();
        let utc = Utc.timestamp_millis_opt(m.ms).single().unwrap();
        assert_eq!(utc.hour(), 9);
        // 本机(None)与 parse_input 的朴素路径一致
        let a = parse_in_zone("2026-01-15 09:00", None).unwrap();
        let b = parse_input("2026-01-15 09:00").unwrap();
        assert_eq!(a.ms, b);
        // 空与垃圾输入
        assert!(parse_in_zone("", Some(ny)).is_err());
        assert!(parse_in_zone("garbage", Some(ny)).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Datelike as _, Timelike as _};

    #[test]
    fn detect_units_by_magnitude() {
        let cases = [
            ("1796309100", Unit::Secs),
            ("99999999999", Unit::Secs),      // 1e11-1 仍是秒
            ("1796309100000", Unit::Millis),
            ("100000000000000", Unit::Micros), // 1e14 边界归微秒
            ("1796309100000000", Unit::Micros),
            ("1796309100000000000", Unit::Nanos),
            ("-870", Unit::Secs), // 1970 前的负数
        ];
        for (input, unit) in cases {
            let m = detect(input).unwrap_or_else(|e| panic!("{input}: {e}"));
            assert_eq!(m.unit, unit, "{input}");
        }
        // 同一时刻的秒/毫秒写法收敛到同一毫秒值
        assert_eq!(detect("1796309100").unwrap().ms, detect("1796309100000").unwrap().ms);
        // 浮点秒:小数进毫秒(就近取整)
        let m = detect("1796309100.512").unwrap();
        assert_eq!(m.ms, 1_796_309_100_512);
        // 垃圾输入如实报错
        assert!(detect("").is_err());
        assert!(detect("abc").is_err());
        assert!(detect("1e30").is_err());
    }

    #[test]
    fn parse_flexible_formats() {
        // ISO 8601 带 Z:与本地时区无关,毫秒值唯一
        let ms_utc = parse_input("2026-11-28T10:30:00Z").unwrap();
        let want = Utc
            .with_ymd_and_hms(2026, 11, 28, 10, 30, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        assert_eq!(ms_utc, want);
        // 带正偏移的 ISO
        let ms_off = parse_input("2026-11-28T18:30:00+08:00").unwrap();
        assert_eq!(ms_off, want);
        // 无时区的写法按本机时区:与 RFC3339 写法应给同一时刻
        let ms_naive = parse_input("2026-11-28 10:30:00").unwrap();
        let offset_min = (ms_utc - ms_naive) / 60_000;
        let local_off = Local
            .with_ymd_and_hms(2026, 1, 15, 12, 0, 0)
            .single()
            .unwrap()
            .offset()
            .local_minus_utc()
            / 60;
        assert_eq!(offset_min, local_off as i64);
        // 斜杠、缺秒、纯日期都收
        assert!(parse_input("2026/11/28 10:30:00").is_ok());
        assert!(parse_input("2026/11/28 10:30").is_ok());
        assert!(parse_input("2026-11-28").is_ok());
        // RFC 2822(HTTP Date)
        assert!(parse_input("Sat, 28 Nov 2026 10:30:00 +0000").is_ok());
        assert!(parse_input("garbage").is_err());
        assert!(parse_input("").is_err());
    }

    #[test]
    fn add_clamps_month_end_and_supports_negative() {
        // 2026-01-31 12:00 本地 + 1 个月 → 2 月末钳到 28 日
        let base = {
            let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 31)
                .unwrap()
                .and_hms_opt(12, 0, 0)
                .unwrap();
            local_or_utc(&t)
        };
        let r = add(base, 0, 1, 0, 0, 0, 0).unwrap();
        let d = local_dt(r).unwrap();
        assert_eq!((d.year(), d.month(), d.day()), (2026, 2, 28));
        // 负数:同一天 -1 个月 → 上一年 12 月 31 日
        let r = add(base, 0, -1, 0, 0, 0, 0).unwrap();
        let d = local_dt(r).unwrap();
        assert_eq!((d.year(), d.month(), d.day()), (2025, 12, 31));
        // 年+月合并;天/时按固定时长
        // 年+月合并(2026-01-31 +13 个月钳到 2027-02-28),再 +1 天落到 3 月 1 日
        let r = add(base, 1, 1, 1, 1, 0, 0).unwrap();
        let d = local_dt(r).unwrap();
        assert_eq!((d.year(), d.month(), d.day()), (2027, 3, 1));
    }

    #[test]
    fn human_span_and_relative() {
        let _zh = i18n::english_scope(false); // 文案断言在中文语境下做
        assert_eq!(human_span(999), t!("under 1 second", "不足 1 秒"));
        // 1–59 秒档:此前落进分钟分支显示「0 分钟」
        assert_eq!(human_span(1_000), t!("1s", "1 秒"));
        assert_eq!(human_span(30_000), t!("30s", "30 秒"));
        assert!(human_span(61_000).contains("分钟"));
        assert!(human_span(3_600_000).contains("小时"));
        assert!(human_span(2 * 86_400_000 + 3_600_000).contains("天"));
        assert!(human_span(400 * 86_400_000).contains("年"));
        // 相对:未来/过去方向
        let now = 1_796_309_100_000;
        assert!(relative(now - 90_000, now).contains("前") || relative(now - 90_000, now).contains("ago"));
        assert!(relative(now + 90_000, now).contains("后") || relative(now + 90_000, now).contains("later"));
        assert!(relative(now - 1_000, now).contains("刚") || relative(now - 1_000, now).contains("just"));
    }

    #[test]
    fn zones_handle_dst() {
        // 纽约:冬 -5,夏 -4(DST 生效)
        let winter = Utc.with_ymd_and_hms(2026, 1, 15, 12, 0, 0).single().unwrap();
        let summer = Utc.with_ymd_and_hms(2026, 7, 15, 12, 0, 0).single().unwrap();
        let ny = zones()[4].2;
        let w = winter.with_timezone(&ny);
        let s = summer.with_timezone(&ny);
        assert_eq!(w.hour(), 7);
        assert_eq!(s.hour(), 8);
        // 上海恒 +8
        let sh = zones()[1].2;
        assert_eq!(winter.with_timezone(&sh).hour(), 20);
    }

    #[test]
    fn milestones_are_sane() {
        for (_zh, _en, secs) in milestones() {
            let d = Utc.timestamp_opt(secs, 0).single().expect("里程碑应在合法范围");
            assert!(d.year() >= 1970);
        }
        // 2038 问题的那个时刻
        let d = Utc.timestamp_opt(2_147_483_647, 0).single().unwrap();
        assert_eq!((d.year(), d.month(), d.day()), (2038, 1, 19));
    }

    #[test]
    fn detect_in_honors_explicit_unit() {
        // 13 位数:自动识别是毫秒;指定"秒"就按秒算(很远的时间),不替用户猜
        let auto = detect_in("1700000000000", None).unwrap();
        assert_eq!(auto.unit, Unit::Millis);
        assert_eq!(auto.ms, 1_700_000_000_000);
        let forced = detect_in("1700000000000", Some(Unit::Secs)).unwrap();
        assert_eq!(forced.unit, Unit::Secs);
        assert_eq!(forced.ms, 1_700_000_000_000_000);
        // 10 位数指定"毫秒":1970-01-20,而不是 2023 年
        let m = detect_in("1700000000", Some(Unit::Millis)).unwrap();
        let d = Utc.timestamp_millis_opt(m.ms).single().unwrap();
        assert_eq!((d.year(), d.month(), d.day()), (1970, 1, 20));
        assert_eq!(detect_in("1700000000000000", Some(Unit::Micros)).unwrap().ms, 1_700_000_000_000);
        assert_eq!(detect_in("1700000000000000000", Some(Unit::Nanos)).unwrap().ms, 1_700_000_000_000);
        // 指定精度不放宽合法性;旧入口 = 自动识别
        assert!(detect_in("abc", Some(Unit::Secs)).is_err());
        assert_eq!(detect("1796309100").unwrap(), detect_in("1796309100", None).unwrap());
    }

    #[test]
    fn zone_picker_tables_are_consistent() {
        let all = all_zones();
        assert!(all.len() > 400, "IANA 时区表应有数百个,实际 {}", all.len());
        // 按字母序(选择器的搜索与"常用置顶"去重都依赖它有序)
        for pair in all.windows(2) {
            assert!(
                zone_name(pair[0]) < zone_name(pair[1]),
                "{} !< {}",
                zone_name(pair[0]),
                zone_name(pair[1])
            );
        }
        // 档位映射:0=本机,1 起是时区表
        assert!(zone_pick(0).is_none());
        for (i, tz) in all.iter().enumerate() {
            assert_eq!(zone_pick(i + 1), Some(*tz));
        }
        assert!(zone_pick(all.len() + 1).is_none());
        let ms = 1_796_309_100_000;
        assert_eq!(zone_string_opt(ms, None), local_string(ms));
        assert_eq!(zone_string_opt(ms, Some(chrono_tz::UTC)), zone_string(ms, chrono_tz::UTC));
    }

    #[test]
    fn parse_in_zone_accepts_pure_dates() {
        // 纯日期(无时分)按所选时区的当天 00:00 解释——此前只有 parse_input 认得,
        // 换到 parse_in_zone 的「日期时间转时间戳」里输入 2026-01-15 直接报错(批次回归)
        let ny = zone_options()[5].2.unwrap();
        let m = parse_in_zone("2026-01-15", Some(ny)).unwrap();
        let utc = Utc.timestamp_millis_opt(m.ms).single().unwrap();
        assert_eq!((utc.hour(), utc.minute()), (5, 0), "纽约冬令时 00:00 = UTC 05:00");
        let m = parse_in_zone("2026/01/15", Some(chrono_tz::Asia::Shanghai)).unwrap();
        assert_eq!(Utc.timestamp_millis_opt(m.ms).single().unwrap().hour(), 16, "上海 00:00 = UTC 前一日 16:00");
        // 本机档与 parse_input 的纯日期口径一致(两者都按本机 00:00;CI=UTC、本机=+08 都成立)
        assert_eq!(parse_in_zone("2026-01-15", None).unwrap().ms, parse_input("2026-01-15").unwrap());
    }

    #[test]
    fn parse_in_zone_handles_dst_edges() {
        // 契约(tz_tests 同款断言锁住 Some 分支;None 分支走同一套 helper):
        // 回拨重影取较早,跳变不存在的时刻报错
        let ny = chrono_tz::America::New_York;
        let m = parse_in_zone("2026-11-01 01:30", Some(ny)).unwrap();
        let utc = Utc.timestamp_millis_opt(m.ms).single().unwrap();
        assert_eq!((utc.hour(), utc.minute()), (5, 30), "回拨重影应取较早的 EDT");
        assert!(parse_in_zone("2026-03-08 02:30", Some(ny)).is_err(), "跳变时刻应报错");
    }

    #[test]
    fn add_rejects_out_of_range_components_instead_of_panicking() {
        // 时刻加减的各分量是用户任意输入的 i64:此前 years*12 溢出、
        // Duration::days/hours(...)(expect)与 NaiveDateTime+TimeDelta(expect)
        // 都会在 release 里直接 panic(输个 1e13 就崩整个 App)。应一律报错
        let base = parse_input("2026-01-31 12:00:00").unwrap();
        let err = || t!("Out of the representable range", "超出可表示范围");
        // TimeDelta 构造就越界
        assert_eq!(add(base, 0, 0, 9_000_000_000_000, 0, 0, 0).unwrap_err(), err());
        assert_eq!(add(base, 0, 0, 0, 900_000_000_000_000, 0, 0).unwrap_err(), err());
        assert_eq!(add(base, 0, 0, 0, 0, 900_000_000_000_000, 0).unwrap_err(), err());
        assert_eq!(add(base, 0, 0, 0, 0, 0, 900_000_000_000_000).unwrap_err(), err());
        // years*12 / -total_months 的 i64 溢出
        assert_eq!(add(base, 800_000_000_000_000_000, 0, 0, 0, 0, 0).unwrap_err(), err());
        assert_eq!(add(base, i64::MIN / 12, 0, 0, 0, 0, 0).unwrap_err(), err());
        // TimeDelta 合法但相加后超出 chrono 日期范围(NaiveDateTime+TimeDelta expect 过)
        assert_eq!(add(base, 0, 0, 1_000_000_000, 0, 0, 0).unwrap_err(), err());
        assert_eq!(add(base, 0, 0, -1_000_000_000, 0, 0, 0).unwrap_err(), err());
        // 各分量都巨大但彼此抵消?不——先在 TimeDelta 加法里就爆,仍应报错
        assert_eq!(add(base, 0, 0, 900_000_000_000, 0, 0, 0).unwrap_err(), err());
        // 合理输入不受影响:月钳月末仍在
        assert_eq!(
            add(base, 0, 1, 0, 0, 0, 0).unwrap(),
            parse_input("2026-02-28 12:00:00").unwrap()
        );
        assert_eq!(add(base, -1, 0, 0, 0, 0, 0).unwrap(), parse_input("2025-01-31 12:00:00").unwrap());
    }
}
