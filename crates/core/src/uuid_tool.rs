//! UUID 工具的纯逻辑(批次134):v4/v7 批量生成、显示格式、解析(版本/变体/
//! v1/v7 内嵌时间)。无 UI,边界用单测钉住。

use chrono::{Local, TimeZone as _};
use i18n::{t, tf};
use uuid::Uuid;

/// 显示格式
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// 小写连字符(默认)
    Lower,
    /// 大写连字符
    Upper,
    /// 32 位十六进制,无连字符
    Compact,
}

impl Format {
    pub fn zh_en(self) -> (&'static str, &'static str) {
        match self {
            Format::Lower => ("小写", "lowercase"),
            Format::Upper => ("大写", "uppercase"),
            Format::Compact => ("无连字符", "no hyphens"),
        }
    }

    pub fn render(self, u: &Uuid) -> String {
        match self {
            Format::Lower => u.to_string(),
            Format::Upper => u.to_string().to_uppercase(),
            Format::Compact => u.simple().to_string(),
        }
    }
}

/// 批量生成 v4(随机)
pub fn generate_v4(count: usize) -> Vec<Uuid> {
    (0..count).map(|_| Uuid::new_v4()).collect()
}

/// 批量生成 v7(时间有序,毫秒精度;同毫秒内随机段保证唯一)
pub fn generate_v7(count: usize) -> Vec<Uuid> {
    (0..count).map(|_| Uuid::now_v7()).collect()
}

/// 解析结果:版本与变体,以及 v1/v7 能读出的内嵌时间(UTC 毫秒)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UuidInfo {
    pub version: Option<u8>,
    pub variant: &'static str,
    pub embedded_ms_utc: Option<i64>,
}

pub fn parse(s: &str) -> Result<UuidInfo, String> {
    let u = Uuid::parse_str(s.trim())
        .map_err(|e| tf!("Cannot parse UUID: {e}", "无法解析 UUID:{e}"))?;
    let version = u.get_version_num() as u8;
    let variant = match u.get_variant() {
        uuid::Variant::NCS => "NCS",
        uuid::Variant::RFC4122 => "RFC 4122",
        uuid::Variant::Microsoft => "Microsoft",
        other => "Other",
    };
    
    let embedded_ms_utc = match version {
        // v1:60 位 Gregorian 时间戳(1582-10-15 起,100ns 刻度)
        1 => u.get_timestamp().map(|ts| {
            let (seconds, nanos) = ts.to_unix();
            seconds as i64 * 1000 + nanos as i64 / 1_000_000
        }),
        // v7:高 48 位就是 Unix 毫秒
        7 => {
            let b = u.as_bytes();
            Some(i64::from_be_bytes([0, 0, b[0], b[1], b[2], b[3], b[4], b[5]]))
        }
        _ => None,
    };
    Ok(UuidInfo {
        version: Some(version),
        variant,
        embedded_ms_utc,
    })
}

/// v1/v7 内嵌时间的展示(本地时区);其余版本不展示
pub fn embedded_time_string(ms_utc: i64) -> String {
    match Local.timestamp_millis_opt(ms_utc).single() {
        Some(d) => d.format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        None => t!("Out of range", "超出范围").to_string(),
    }
}

// ---------------------------------------------------------------- 单测

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_render() {
        let u = Uuid::parse_str("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
        assert_eq!(Format::Lower.render(&u), "67e55044-10b1-426f-9247-bb680e5fe0c8");
        assert_eq!(Format::Upper.render(&u), "67E55044-10B1-426F-9247-BB680E5FE0C8");
        assert_eq!(Format::Compact.render(&u), "67e5504410b1426f9247bb680e5fe0c8");
    }

    #[test]
    fn generate_counts_and_versions() {
        for (gen, want_ver) in [
            (generate_v4 as fn(usize) -> Vec<Uuid>, 4u8),
            (generate_v7 as fn(usize) -> Vec<Uuid>, 7u8),
        ] {
            let list = gen(5);
            assert_eq!(list.len(), 5);
            for u in &list {
                assert_eq!(u.get_version_num(), want_ver as usize);
            }
        }
        // v7 有序:顺序生成的字典序不降(同毫秒内随机段也可能相等,用 >=)
        let v7 = generate_v7(50);
        for w in v7.windows(2) {
            assert!(w[0].as_bytes() <= w[1].as_bytes(), "v7 应按时间有序");
        }
    }

    #[test]
    fn parse_reads_version_and_embedded_time() {
        // v7:高 48 位毫秒。手工构造一个已知时刻
        let ms = 1_796_309_100_000i64;
        let mut b = [0u8; 16];
        b[..6].copy_from_slice(&ms.to_be_bytes()[2..]);
        b[6] = 0x70 | (b[6] & 0x0f);
        b[8] = 0x80 | (b[8] & 0x3f);
        let u = Uuid::from_bytes(b);
        let info = parse(&u.to_string()).unwrap();
        assert_eq!(info.version, Some(7));
        assert_eq!(info.variant, "RFC 4122");
        assert_eq!(info.embedded_ms_utc, Some(ms));
        // v1:roundtrip —— 生成不了(uuid crate 不做 v1),用已知样例
        // (python uuid.uuid1() 的固定样本,时间字段是 2024-05-06 07:08:09.123 UTC 附近)
        let v1 = "2a1c9a9a-0bde-11ef-b2c7-325096b39f47";
        let info = parse(v1).unwrap();
        assert_eq!(info.version, Some(1));
        assert!(info.embedded_ms_utc.is_some(), "v1 应能读出内嵌时间");
        // 非 v1/v7:内嵌时间为 None
        let v4 = generate_v4(1).remove(0);
        let info = parse(&v4.to_string()).unwrap();
        assert_eq!(info.version, Some(4));
        assert_eq!(info.embedded_ms_utc, None);
        // 垃圾输入
        assert!(parse("not-a-uuid").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn embedded_time_string_formats() {
        // 与 ts_tool 同口径:毫秒 → 本地字符串
        let s = embedded_time_string(0);
        assert!(s.starts_with("1970-01-01"), "{s}");
        assert!(embedded_time_string(i64::MIN).contains("超出") || embedded_time_string(i64::MIN).contains("range"));
    }
}
