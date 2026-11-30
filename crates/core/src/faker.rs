//! 测试数据造假器:12 种字段类型、种子可复现、唯一约束、JSON/CSV/SQL 三种输出。
//!
//! 这里的"正确"是约束而非某个标准答案:身份证校验码符合 GB 11643-1999
//! (ISO 7064 MOD 11-2,基准向量含国标附录示例);CSV 按 RFC 4180(含逗号/
//! 引号/换行才加引号、引号双写、行尾 \r\n);SQL 用 MySQL 风格反引号加单引号
//! 翻倍。行政区划代码取长期稳定的常见市辖区代码做示例值,只求格式逼真,
//! 不做真实区划校验;手机号前缀取三大运营商在用的号段。

use chrono::NaiveDate;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use std::collections::HashSet;

/// 字段类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Name,
    Mobile,
    IdCard,
    Email,
    Uuid,
    Int,
    Decimal,
    Date,
    Timestamp,
    Enum,
    Ipv4,
    Fixed,
}

/// (类型, 显示名, 是否带参数)——UI 下拉用;带参数的还有独立的参数输入框。
/// 显示名随界面语言,所以是函数不是 const
pub fn all_kinds() -> [(Kind, &'static str); 12] {
    all_kinds_inner()
}

#[allow(non_snake_case)]
fn all_kinds_inner() -> [(Kind, &'static str); 12] {
    [
        (Kind::Name, i18n::t!("Chinese name", "中文姓名")),
        (Kind::Mobile, i18n::t!("CN mobile", "手机号")),
        (Kind::IdCard, i18n::t!("ID number", "身份证号")),
        (Kind::Email, i18n::t!("Email", "邮箱")),
        (Kind::Uuid, "UUID"),
        (Kind::Int, i18n::t!("Integer", "整数")),
        (Kind::Decimal, i18n::t!("Decimal", "小数")),
        (Kind::Date, i18n::t!("Date", "日期")),
        (Kind::Timestamp, i18n::t!("Timestamp", "时间戳")),
        (Kind::Enum, i18n::t!("Enum", "枚举")),
        (Kind::Ipv4, "IPv4"),
        (Kind::Fixed, i18n::t!("Fixed text", "固定文本")),
    ]
}

/// 一个输出字段:列名 + 类型 + 各类型参数 + 唯一开关
#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub kind: Kind,
    pub unique: bool,
    /// Int 的取值范围(含两端)
    pub int_range: (i64, i64),
    /// Decimal 的取值范围(含两端)
    pub dec_range: (f64, f64),
    /// Decimal 的小数位数
    pub decimals: u8,
    /// Date/Timestamp 的起止日期(YYYY-MM-DD,含两端)
    pub date_from: String,
    pub date_to: String,
    /// Enum 的选项
    pub choices: Vec<String>,
    /// Fixed 的常量值
    pub fixed: String,
}

impl Default for Field {
    fn default() -> Self {
        Self {
            name: String::new(),
            kind: Kind::Name,
            unique: false,
            int_range: (0, 100),
            dec_range: (0.0, 100.0),
            decimals: 2,
            date_from: "2020-01-01".into(),
            date_to: "2026-12-31".into(),
            choices: vec!["选项一".into(), "选项二".into(), "选项三".into()],
            fixed: String::new(),
        }
    }
}

/// 一个格子的值:Text 原样出(字符串/CSV 文本/SQL 带引号);Num 按数字出
/// (JSON 数值/SQL 不带引号)——手机号、身份证、时间戳这类"数字样文本"也是 Text
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Text(String),
    Num(String),
}

impl Cell {
    pub fn text(&self) -> &str {
        match self {
            Cell::Text(s) | Cell::Num(s) => s,
        }
    }
}

/// 生成结果:表头 + 数据行
#[derive(Debug, Clone)]
pub struct Table {
    pub header: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

/// GB 11643-1999(ISO 7064 MOD 11-2):身份证前 17 位算第 18 位校验码。
/// 逐字符迭代,不按字节切片(用户输入可能是任意文本,切片对多字节是 panic 源)
pub fn id_check_digit(body17: &str) -> Result<char, String> {
    if body17.chars().count() != 17 {
        return Err(i18n::t!("The first 17 characters of an ID number must be digits", "身份证前 17 位应为 17 个数字").into());
    }
    const W: [u32; 17] = [7, 9, 10, 5, 8, 4, 2, 1, 6, 3, 7, 9, 10, 5, 8, 4, 2];
    let mut s = 0u32;
    for (i, ch) in body17.chars().enumerate() {
        let d = ch
            .to_digit(10)
            .ok_or_else(|| i18n::tf!("Character at position {} is not a digit: {ch}", "第 {} 位不是数字: {ch}", i + 1))?;
        s += d * W[i];
    }
    const TAIL: &[u8; 11] = b"10X98765432";
    Ok(TAIL[(s % 11) as usize] as char)
}

/// 参数整体校验:在生成前一次报完,不等到某一行才炸
fn validate(fields: &[Field]) -> Result<(), String> {
    if fields.is_empty() {
        return Err(i18n::t!("At least one field is required", "至少要有一个字段").into());
    }
    let mut seen = HashSet::new();
    for f in fields {
        if f.name.trim().is_empty() {
            return Err(i18n::t!("There are unnamed fields", "存在未命名的字段").into());
        }
        if !seen.insert(&f.name) {
            return Err(i18n::tf!("Duplicate field name: {}", "字段名重复: {}", f.name));
        }
        match f.kind {
            Kind::Int if f.int_range.0 > f.int_range.1 => {
                return Err(i18n::tf!("Field \"{}\": integer range start exceeds end", "字段「{}」整数范围起大于止", f.name))
            }
            Kind::Decimal if f.dec_range.0 > f.dec_range.1 => {
                return Err(i18n::tf!("Field \"{}\": decimal range start exceeds end", "字段「{}」小数范围起大于止", f.name))
            }
            Kind::Date | Kind::Timestamp => {
                let (a, b) = (parse_date(&f.date_from), parse_date(&f.date_to));
                match (a, b) {
                    (Some(a), Some(b)) if a > b => {
                        return Err(i18n::tf!("Field \"{}\": date range start exceeds end", "字段「{}」日期起大于止", f.name))
                    }
                    _ => {}
                }
            }
            Kind::Enum if f.choices.is_empty() => {
                return Err(i18n::tf!("Field \"{}\": enum has no choices", "字段「{}」枚举选项为空", f.name))
            }
            _ => {}
        }
    }
    Ok(())
}

fn parse_date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()
}

/// 生成 rows 行数据。种子固定 ⇒ 输出逐字节可复现(StdRng::seed_from_u64)
pub fn generate(fields: &[Field], rows: usize, seed: u64) -> Result<Table, String> {
    validate(fields)?;
    let mut rng = StdRng::seed_from_u64(seed);
    // 唯一去重按字段跨行维护(不是行内),键 = 输出文本
    let mut seen: Vec<HashSet<String>> = fields.iter().map(|_| HashSet::new()).collect();
    let mut table = Table {
        header: fields.iter().map(|f| f.name.clone()).collect(),
        rows: Vec::with_capacity(rows),
    };
    for _ in 0..rows {
        let mut row = Vec::with_capacity(fields.len());
        for (ci, f) in fields.iter().enumerate() {
            let mut tries = 0u32;
            let cell = loop {
                let c = gen_cell(&mut rng, f)?;
                if !f.unique || seen[ci].insert(c.text().to_string()) {
                    break c;
                }
                // 唯一值有限(比如两选项的枚举要 100 行唯一)时如实报错,不死循环
                tries += 1;
                if tries > 1000 {
                    return Err(i18n::tf!("Field \"{}\": cannot generate enough unique values", "字段「{}」生成不出足够的唯一值", f.name));
                }
            };
            row.push(cell);
        }
        table.rows.push(row);
    }
    Ok(table)
}

fn gen_cell(rng: &mut StdRng, f: &Field) -> Result<Cell, String> {
    Ok(match f.kind {
        Kind::Name => Cell::Text(gen_name(rng)),
        Kind::Mobile => Cell::Text(gen_mobile(rng)),
        Kind::IdCard => Cell::Text(gen_id(rng)),
        Kind::Email => Cell::Text(gen_email(rng)),
        Kind::Uuid => Cell::Text(uuid::Uuid::new_v4().to_string()),
        Kind::Int => Cell::Num(rng.gen_range(f.int_range.0..=f.int_range.1).to_string()),
        Kind::Decimal => {
            let v = rng.gen_range(f.dec_range.0..=f.dec_range.1);
            Cell::Num(format!("{:.*}", f.decimals as usize, v))
        }
        Kind::Date => {
            let (a, b) = date_range(f)?;
            Cell::Text(gen_date(rng, a, b).format("%Y-%m-%d").to_string())
        }
        Kind::Timestamp => {
            // 起止日整天:from 的 00:00 到 to 的 23:59:59,输出 unix 秒
            // (naive 按 UTC 计秒,无时区依赖;num_days_from_ce 基准是公元 1 年,不是 unix 纪元)
            let (a, b) = date_range(f)?;
            let s = a.and_hms_opt(0, 0, 0).expect("00:00 必合法").and_utc().timestamp();
            let e = b.and_hms_opt(23, 59, 59).expect("23:59:59 必合法").and_utc().timestamp();
            Cell::Num(rng.gen_range(s..=e).to_string())
        }
        Kind::Enum => {
            let i = rng.gen_range(0..f.choices.len());
            Cell::Text(f.choices[i].clone())
        }
        Kind::Ipv4 => Cell::Text(gen_ipv4(rng)),
        Kind::Fixed => Cell::Text(f.fixed.clone()),
    })
}

/// 起止日期间(含两端)随机一天
fn gen_date(rng: &mut StdRng, from: NaiveDate, to: NaiveDate) -> NaiveDate {
    let span = (to - from).num_days();
    from + chrono::Duration::days(rng.gen_range(0..=span))
}

fn date_range(f: &Field) -> Result<(NaiveDate, NaiveDate), String> {
    let a = parse_date(&f.date_from).ok_or_else(|| i18n::tf!("Field \"{}\": invalid start date", "字段「{}」起始日期无效", f.name))?;
    let b = parse_date(&f.date_to).ok_or_else(|| i18n::tf!("Field \"{}\": invalid end date", "字段「{}」结束日期无效", f.name))?;
    Ok((a, b))
}

const SURNAMES: &str = "王李张刘陈杨黄赵吴周徐孙马朱胡郭何林罗高郑梁谢宋唐许韩冯邓曹彭曾肖田董潘袁蔡蒋余杜叶程苏魏吕丁任沈姚卢姜崔钟谭陆汪范金石廖贾韦夏傅方邹熊白孟秦邱侯江尹薛闫段雷龙黎史陶贺毛郝顾龚邵万钱严覃武戴莫孔向汤";
const GIVEN: &str = "伟芳娜秀敏静丽强磊军洋勇艳杰娟涛明超霞平刚桂华建军文轩宇欣怡浩然博雅琪晨曦悦辰昊雨桐嘉怡子涵思远梦琪天佑志远若溪静怡俊驰雨泽烨磊晟睿文昊修杰黎昕远航旭尧鸿涛伟祺荣轩越彬风华靖琪明杰鹏飞炎彬鹤轩君昊歆艺晨曦明轩展鹏";
const MOBILE_PREFIX: &[&str] = &[
    "130", "131", "132", "133", "134", "135", "136", "137", "138", "139", "145", "147", "150",
    "151", "152", "153", "155", "156", "157", "158", "159", "166", "167", "170", "171", "172",
    "173", "175", "176", "177", "178", "180", "181", "182", "183", "184", "185", "186", "187",
    "188", "189", "191", "198", "199",
];
/// 长期稳定的常见市辖区行政区划代码(示例值,不做真实区划校验)
const AREA_CODES: &[&str] = &[
    "110105", "110108", "110114", "120101", "310101", "310104", "310115", "320102", "330102",
    "330106", "340104", "350102", "370102", "410102", "420102", "420111", "430102", "440103",
    "440106", "440304", "440305", "500103", "510104", "610103",
];
const EMAIL_DOMAINS: &[&str] = &["example.com", "example.org", "test.dev", "demo.io"];

fn gen_name(rng: &mut StdRng) -> String {
    let surname = pick_char(rng, SURNAMES);
    // 70% 双字名
    let n = if rng.gen_bool(0.7) { 2 } else { 1 };
    let mut name = String::new();
    name.push(surname);
    for _ in 0..n {
        name.push(pick_char(rng, GIVEN));
    }
    name
}

fn pick_char(rng: &mut StdRng, pool: &str) -> char {
    let chars: Vec<char> = pool.chars().collect();
    chars[rng.gen_range(0..chars.len())]
}

fn gen_mobile(rng: &mut StdRng) -> String {
    let prefix = MOBILE_PREFIX[rng.gen_range(0..MOBILE_PREFIX.len())];
    let suffix: u32 = rng.gen_range(0..100_000_000);
    format!("{prefix}{suffix:08}")
}

fn gen_id(rng: &mut StdRng) -> String {
    let area = AREA_CODES[rng.gen_range(0..AREA_CODES.len())];
    let year = rng.gen_range(1950..=2009);
    let month = rng.gen_range(1..=12);
    let day = rng.gen_range(1..=days_in_month(year, month));
    let seq: u32 = rng.gen_range(1..1000);
    let body = format!("{area}{year:04}{month:02}{day:02}{seq:03}");
    let check = id_check_digit(&body).expect("17 位数字体必出校验码");
    format!("{body}{check}")
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        // 闰年:四年一闰,百年不闰,四百年再闰
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        _ => unreachable!("月份只会是 1..=12"),
    }
}

fn gen_email(rng: &mut StdRng) -> String {
    let local: String = (0..rng.gen_range(5..=8)).map(|_| pick_char(rng, "abcdefghijkmnpqrstvwxyz")).collect();
    let digits: u32 = rng.gen_range(0..1000);
    let domain = EMAIL_DOMAINS[rng.gen_range(0..EMAIL_DOMAINS.len())];
    format!("{local}{digits}@{domain}")
}

fn gen_ipv4(rng: &mut StdRng) -> String {
    // 首段取 1..=223 并跳过常见保留段(10/127/172/192),样式公网地址
    let a = loop {
        let a = rng.gen_range(1..=223);
        if !matches!(a, 10 | 127 | 172 | 192) {
            break a;
        }
    };
    format!("{a}.{}.{}.{}", rng.gen_range(0..=255), rng.gen_range(0..=255), rng.gen_range(0..=255))
}

/// RFC 4180:含逗号/引号/换行才加引号,引号双写,行尾 \r\n(与 python csv
/// QUOTE_MINIMAL + lineterminator="\r\n" 一致,已被基准向量锁住)
pub fn table_to_csv(t: &Table) -> String {
    fn push_escaped(out: &mut String, s: &str) {
        if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
            out.push('"');
            out.push_str(&s.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(s);
        }
    }
    let mut out = String::new();
    for (i, h) in t.header.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_escaped(&mut out, h);
    }
    out.push_str("\r\n");
    for row in &t.rows {
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            push_escaped(&mut out, cell.text());
        }
        out.push_str("\r\n");
    }
    out
}

/// MySQL 风格:表名/列名反引号;Text 单引号翻倍;Num 直接落;行间 ",\n",整句以 ; 收尾
pub fn table_to_sql(t: &Table, table_name: &str) -> String {
    let cols = t
        .header
        .iter()
        .map(|h| format!("`{h}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let rows = t
        .rows
        .iter()
        .map(|r| {
            let vals = r
                .iter()
                .map(|c| match c {
                    Cell::Text(s) => format!("'{}'", s.replace('\'', "''")),
                    Cell::Num(s) => s.clone(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("({vals})")
        })
        .collect::<Vec<_>>()
        .join(",\n");
    format!("INSERT INTO `{table_name}` ({cols}) VALUES\n{rows};")
}

/// 数组套对象;Num 出 JSON 数值(解析失败兜底为字符串)
pub fn table_to_json(t: &Table) -> String {
    use serde_json::Value;
    let arr: Vec<Value> = t
        .rows
        .iter()
        .map(|r| {
            let mut obj = serde_json::Map::new();
            for (h, c) in t.header.iter().zip(r) {
                let v = match c {
                    Cell::Text(s) => Value::String(s.clone()),
                    Cell::Num(s) => serde_json::from_str::<Value>(s)
                        .ok()
                        .filter(|v: &Value| v.is_number())
                        .unwrap_or_else(|| Value::String(s.clone())),
                };
                obj.insert(h.clone(), v);
            }
            Value::Object(obj)
        })
        .collect();
    serde_json::to_string_pretty(&Value::Array(arr)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn v() -> Value {
        serde_json::from_str(include_str!("../tests/data/faker_vectors.json")).unwrap()
    }

    /// GB 11643-1999 校验码:python 独立实现 83 条(含全 0/全 9/国标附录示例)
    #[test]
    fn id_check_reference() {
        for case in v()["id_check"].as_array().unwrap() {
            let body = case["body17"].as_str().unwrap();
            let want = case["check"].as_str().unwrap().chars().next().unwrap();
            assert_eq!(id_check_digit(body).unwrap(), want, "{body}");
        }
    }

    /// 非数字/长度不对:报错而不是 panic 或给出错误值
    #[test]
    fn id_check_rejects_bad_input() {
        assert!(id_check_digit("1101051949123100").is_err(), "16 位应报错");
        assert!(id_check_digit("中文中文中文中文中文中文中").is_err(), "非数字应报错");
    }

    /// RFC 4180 转义:python csv QUOTE_MINIMAL 写出的期望文本逐字节对拍
    #[test]
    fn csv_reference() {
        let c = &v()["csv"];
        let header: Vec<String> = c["header"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        let rows: Vec<Vec<Cell>> = c["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                r.as_array()
                    .unwrap()
                    .iter()
                    .map(|x| Cell::Text(x.as_str().unwrap().to_string()))
                    .collect()
            })
            .collect();
        let t = Table { header, rows };
        assert_eq!(table_to_csv(&t), c["csv"].as_str().unwrap());
    }

    /// SQL 转义与拼装:向量 rows 是已渲染的字面量,还原成 Cell 后逐格对拍 + 整句对拍
    #[test]
    fn sql_reference() {
        let s = &v()["sql"];
        let header: Vec<String> = s["header"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        let rows: Vec<Vec<Cell>> = s["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                r.as_array()
                    .unwrap()
                    .iter()
                    .map(|x| {
                        let lit = x.as_str().unwrap();
                        if lit.starts_with('\'') && lit.ends_with('\'') && lit.len() >= 2 {
                            Cell::Text(lit[1..lit.len() - 1].replace("''", "'"))
                        } else {
                            Cell::Num(lit.to_string())
                        }
                    })
                    .collect()
            })
            .collect();
        let t = Table { header: header.clone(), rows: rows.clone() };
        // 逐格:Text 的渲染 == 向量字面量
        for (r, wr) in t.rows.iter().zip(s["rows"].as_array().unwrap()) {
            for (c, wc) in r.iter().zip(wr.as_array().unwrap()) {
                let rendered = match c {
                    Cell::Text(v) => format!("'{}'", v.replace('\'', "''")),
                    Cell::Num(v) => v.clone(),
                };
                assert_eq!(rendered, wc.as_str().unwrap(), "格子渲染不一致");
            }
        }
        assert_eq!(table_to_sql(&t, s["table"].as_str().unwrap()), s["sql"].as_str().unwrap());
    }

    /// 种子可复现:同种子逐字节相同,不同种子必然不同
    #[test]
    fn seed_reproducible() {
        let fs = default_fields();
        let a = generate(&fs, 20, 42).unwrap();
        let b = generate(&fs, 20, 42).unwrap();
        assert_eq!(a.rows.len(), 20);
        for (ra, rb) in a.rows.iter().zip(&b.rows) {
            for (ca, cb) in ra.iter().zip(rb) {
                assert_eq!(ca, cb, "同种子应逐格相同");
            }
        }
        let c = generate(&fs, 20, 43).unwrap();
        let mut differs = 0;
        for (ra, rc) in a.rows.iter().zip(&c.rows) {
            if ra.iter().zip(rc).any(|(x, y)| x != y) {
                differs += 1;
            }
        }
        assert!(differs > 0, "不同种子应产生不同数据");
    }

    fn default_fields() -> Vec<Field> {
        vec![
            Field { name: "姓名".into(), kind: Kind::Name, ..Default::default() },
            Field { name: "手机号".into(), kind: Kind::Mobile, ..Default::default() },
            Field { name: "身份证".into(), kind: Kind::IdCard, ..Default::default() },
            Field { name: "邮箱".into(), kind: Kind::Email, ..Default::default() },
            Field { name: "数量".into(), kind: Kind::Int, ..Default::default() },
        ]
    }

    /// 唯一约束:500 行整数全不重;选项不够时如实报错并点名字段,不卡死
    #[test]
    fn unique_enforced() {
        let mut f = Field { name: "编号".into(), kind: Kind::Int, ..Default::default() };
        f.int_range = (0, 1_000_000);
        f.unique = true;
        let t = generate(&[f], 500, 7).unwrap();
        let vals: HashSet<&str> = t.rows.iter().map(|r| r[0].text()).collect();
        assert_eq!(vals.len(), 500, "唯一字段不应重复");

        let f2 = Field {
            name: "性别".into(),
            kind: Kind::Enum,
            choices: vec!["男".into(), "女".into()],
            unique: true,
            ..Default::default()
        };
        let err = generate(&[f2], 50, 7).unwrap_err();
        assert!(err.contains("性别"), "报错应点名字段: {err}");
    }

    /// 生成的身份证:18 位、前 17 位数字、校验码可复算、区划在池内、生日段是合法日期
    #[test]
    fn generated_id_format() {
        let f = Field { name: "身份证".into(), kind: Kind::IdCard, ..Default::default() };
        let t = generate(&[f], 200, 9).unwrap();
        for r in &t.rows {
            let id = r[0].text();
            assert_eq!(id.chars().count(), 18, "{id}");
            let (body, check): (String, char) = {
                let mut it = id.chars();
                let body: String = it.by_ref().take(17).collect();
                (body, it.next().unwrap())
            };
            assert!(body.chars().all(|c| c.is_ascii_digit()), "{id}");
            assert_eq!(id_check_digit(&body).unwrap(), check, "{id} 校验码不对");
            assert!(AREA_CODES.contains(&&body[..6]), "{id} 区划不在池内");
            let y: i32 = body[6..10].parse().unwrap();
            let m: u32 = body[10..12].parse().unwrap();
            let d: u32 = body[12..14].parse().unwrap();
            assert!(NaiveDate::from_ymd_opt(y, m, d).is_some(), "{id} 生日无效");
        }
    }

    /// 手机号/邮箱格式:前缀在池内、11 位;邮箱本地部分纯 ASCII 且域名在池内
    #[test]
    fn contact_formats() {
        let f1 = Field { name: "手机号".into(), kind: Kind::Mobile, ..Default::default() };
        let f2 = Field { name: "邮箱".into(), kind: Kind::Email, ..Default::default() };
        let t = generate(&[f1, f2], 200, 11).unwrap();
        for r in &t.rows {
            let m = r[0].text();
            assert_eq!(m.chars().count(), 11, "{m}");
            assert!(MOBILE_PREFIX.contains(&&m[..3]), "{m} 前缀不在池内");
            let e = r[1].text();
            let (local, domain) = e.split_once('@').unwrap_or_else(|| panic!("{e} 无 @"));
            assert!(!local.is_empty() && local.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()), "{e}");
            assert!(EMAIL_DOMAINS.contains(&domain), "{e} 域名不在池内");
        }
    }

    /// JSON 输出:Num 出数值,Text 出字符串,且能被解析回
    #[test]
    fn json_output() {
        let fs = vec![
            Field { name: "数量".into(), kind: Kind::Int, ..Default::default() },
            Field { name: "姓名".into(), kind: Kind::Name, ..Default::default() },
        ];
        let t = generate(&fs, 5, 3).unwrap();
        let parsed: Value = serde_json::from_str(&table_to_json(&t)).unwrap();
        let arr = parsed.as_array().unwrap();
        assert_eq!(arr.len(), 5);
        for row in arr {
            assert!(row["数量"].is_number(), "{}", row["数量"]);
            assert!(row["姓名"].is_string(), "{}", row["姓名"]);
        }
    }

    /// 日期/时间戳:值都落在起止区间内(含两端日);范围起大于止要报错
    #[test]
    fn date_and_timestamp_range() {
        let fd = Field {
            name: "日期".into(),
            kind: Kind::Date,
            date_from: "2024-03-05".into(),
            date_to: "2024-03-09".into(),
            ..Default::default()
        };
        let ft = Field {
            name: "时间戳".into(),
            kind: Kind::Timestamp,
            date_from: "2024-01-01".into(),
            date_to: "2024-01-02".into(),
            ..Default::default()
        };
        let t = generate(&[fd, ft], 200, 5).unwrap();
        for r in &t.rows {
            let d = parse_date(r[0].text()).unwrap();
            assert!(d >= parse_date("2024-03-05").unwrap() && d <= parse_date("2024-03-09").unwrap());
            let ts: i64 = r[1].text().parse().unwrap();
            // 2024-01-01 00:00:00 UTC = 1704067200;01-02 23:59:59 UTC = 1704239999
            assert!((1704067200..=1704239999).contains(&ts), "{}", ts);
        }
        let bad = Field {
            name: "日期".into(),
            kind: Kind::Date,
            date_from: "2024-03-09".into(),
            date_to: "2024-03-05".into(),
            ..Default::default()
        };
        let err = generate(&[bad], 1, 1).unwrap_err();
        assert!(err.contains("起大于止"), "{err}");
    }

    /// 参数校验前置:空字段表/空列名/重名列/空枚举都在生成前报错
    #[test]
    fn validation_is_upfront() {
        assert!(generate(&[], 1, 1).is_err());
        let anon = Field { name: String::new(), kind: Kind::Name, ..Default::default() };
        assert!(generate(&[anon], 1, 1).unwrap_err().contains("未命名"));
        let dup = || Field { name: "a".into(), kind: Kind::Name, ..Default::default() };
        assert!(generate(&[dup(), dup()], 1, 1).unwrap_err().contains("重复"));
        let no_choice = Field { name: "e".into(), kind: Kind::Enum, choices: vec![], ..Default::default() };
        assert!(generate(&[no_choice], 1, 1).unwrap_err().contains("枚举选项为空"));
        // 零行也校验参数
        let bad_int = Field { name: "n".into(), kind: Kind::Int, int_range: (9, 1), ..Default::default() };
        assert!(generate(&[bad_int], 0, 1).unwrap_err().contains("起大于止"));
    }
}
