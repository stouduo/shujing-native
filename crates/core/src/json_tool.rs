//! JSON 工具的纯逻辑(批次134):字符串字面量转义/去转义、带行列定位的校验。
//! 格式化/压缩页面里已有(serde_json 直调);这里收拢可复用与可测的部分。

use i18n::tf;
use serde_json::Value;

/// 把任意文本转成 JSON 字符串字面量(含首尾引号):"a\nb" → "\"a\\nb\""
pub fn escape(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// 把 JSON 字符串字面量(含引号)还原成原文;不是合法字面量时如实报错
pub fn unescape(s: &str) -> Result<String, String> {
    serde_json::from_str::<String>(s)
        .map_err(|e| tf!("Not a JSON string literal: {e}", "不是合法的 JSON 字符串字面量:{e}"))
}

/// 校验结果:错误消息(不含行列)+ 行列(serde_json 从 1 起计)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonErr {
    pub msg: String,
    pub line: usize,
    pub column: usize,
}

impl JsonErr {
    /// 展示文案(中文语境给出行列的中文说法)
    pub fn display(&self) -> String {
        format!(
            "{}({})",
            self.msg,
            tf!(
                "near line {line}, column {col}",
                "第 {line} 行第 {col} 列附近",
                line = self.line,
                col = self.column
            )
        )
    }
}

/// 校验 JSON 文本:合法返回值;非法返回"消息 + 行列"。
/// serde_json 的 Display 自带 "at line X column Y",这里拆出来单独给,
/// 方便 UI 在输入框旁给出定位提示。
pub fn validate(s: &str) -> Result<Value, JsonErr> {
    serde_json::from_str::<Value>(s).map_err(|e| {
        let full = e.to_string();
        // Display 形如 "...: line 3 column 5";拆掉尾巴留给行列字段
        let msg = match full.rfind(" at line ") {
            Some(i) => full[..i].trim_end().to_string(),
            None => full,
        };
        JsonErr {
            msg,
            line: e.line(),
            column: e.column(),
        }
    })
}

// ---------------------------------------------------------------- 单测

#[cfg(test)]
mod tests {
    /// arbitrary_precision 下 JSON→YAML:数字必须还是数字。此前 serde_json::Number
    /// 直接交给 serde_yaml_ng,每个数字都变成 `$serde_json::private::Number: '128'`
    /// 这种畸形映射(往返测试测不出来:读回来时 serde_json 又把它认成数字)
    #[test]
    fn json_to_yaml_keeps_numbers_as_numbers() {
        let y = json_to_yaml(r#"{"price":128,"f":1.5,"s":"128","one":1.0,"neg":-3}"#).unwrap();
        assert!(y.contains("price: 128"), "整数应原样输出: {y}");
        assert!(y.contains("f: 1.5"), "小数应原样输出: {y}");
        assert!(y.contains("one: 1.0"), "1.0 仍是数值形态: {y}");
        assert!(y.contains("neg: -3"), "负数: {y}");
        assert!(y.contains("s: '128'"), "字符串仍是字符串: {y}");
        assert!(!y.contains("$serde_json::private"), "不得泄露内部 token: {y}");
    }

    /// 放不进 u64/i64/f64 的数字保留原始数字,不丢精度——输出成无引号的标准标量
    /// (不带引号才被 YAML 解析器认成数字;带 !!int 标签的引号串各解析器行为不一)
    #[test]
    fn json_to_yaml_keeps_big_numbers_exact() {
        let src = r#"{"id":123456789012345678901234,"pi":3.141592653589793238,"u":18446744073709551615,"neg":-9223372036854775809,"big":1e400}"#;
        let y = json_to_yaml(src).unwrap();
        assert!(y.contains("id: 123456789012345678901234"), "大整数: {y}");
        assert!(y.contains("pi: 3.141592653589793238"), "高精度小数: {y}");
        assert!(y.contains("u: 18446744073709551615"), "u64 上限放得下: {y}");
        assert!(y.contains("neg: -9223372036854775809"), "i64 下限以下: {y}");
        // 指数形态补成 YAML 1.1 认的浮点(必须有小数点、指数带符号),否则是字符串
        assert!(y.contains("big: 1.0e+400"), "溢出 f64 的指数形态: {y}");
        assert!(!y.contains("__shujing_number_"), "不得残留占位符: {y}");
        // 读回来还是数字(经 serde_json::Value,与 yaml_to_json 同一条路;整数全保真)
        let back: serde_json::Value = serde_yaml_ng::from_str(&y).unwrap();
        for k in ["id", "u", "neg", "pi"] {
            assert!(back[k].is_number(), "{k} 读回来应是数字: {back:?}");
        }
    }

    /// 输入里的字符串恰好撞上占位符:占位符换序号重来,用户的字符串原样保留
    #[test]
    fn json_to_yaml_survives_placeholder_collision() {
        let src = r#"{"id":123456789012345678901234,"s":"__shujing_number_0__0__"}"#;
        let y = json_to_yaml(src).unwrap();
        assert!(y.contains("id: 123456789012345678901234"), "大整数: {y}");
        assert!(y.contains("s: __shujing_number_0__0__"), "撞名的字符串原样: {y}");
        let back: serde_json::Value = serde_yaml_ng::from_str(&y).unwrap();
        assert!(back["id"].is_number() && back["s"].is_string());
    }

    /// 十进制规范形:写法不同但数值相同的数字算「精确」
    #[test]
    fn canon_decimal_equates_notations() {
        let c = |s: &str| canon_decimal(s).unwrap();
        assert_eq!(c("1.0"), c("1"));
        assert_eq!(c("1e2"), c("100.000"));
        assert_eq!(c("01.000"), c("1"));
        assert_eq!(c("-0.5"), c("-5e-1"));
        assert_ne!(c("123456789012345678901234"), c("123456789012345680000000"));
        assert_ne!(c("3.141592653589793238"), c("3.141592653589793"));
        assert_eq!(c("-0"), c("0"), "负零等于零");
        assert!(canon_decimal("abc").is_none());
    }

    /// arbitrary_precision:超过 u64 的整数不能丢精度(此前 f64 化,
    /// 20 位数字被舍入成科学计数法)
    #[test]
    fn format_keeps_big_integers() {
        let v = crate::json_tool::validate(r#"{"id": 123456789012345678901234}"#).unwrap();
        let out = serde_json::to_string_pretty(&v).unwrap();
        assert!(
            out.contains("123456789012345678901234"),
            "大整数应原样保留: {out}"
        );
    }


    use super::*;

    #[test]
    fn escape_roundtrip() {
        let raw = "a\"b\\c\n中文\t";
        let lit = escape(raw);
        assert_eq!(lit, r##""a\"b\\c\n中文\t""##);
        assert_eq!(unescape(&lit).unwrap(), raw);
        // 非字面量如实报错
        assert!(unescape("abc").is_err());
        assert!(unescape("\"unterminated").is_err());
        // 空串
        assert_eq!(escape(""), "\"\"");
        assert_eq!(unescape("\"\"").unwrap(), "");
    }

    #[test]
    fn validate_reports_line_and_column() {
        // 第 3 行的坏逗号
        let bad = "{\n  \"a\": 1,\n  \"b\":,\n}";
        let err = validate(bad).unwrap_err();
        assert_eq!(err.line, 3);
        assert!(err.column >= 7, "应定位到值缺失处: {}", err.column);
        assert!(!err.msg.contains(" at line "), "消息里不应再带行列尾巴: {err:?}");
        assert!(err.display().contains("行") || err.display().contains("line"));
        // 合法输入
        assert!(validate("{\"a\":1}").is_ok());
    }
}

// ---------------------------------------------------------------- JSON↔YAML

/// JSON 文本 → YAML(先校验)。不能把 serde_json::Value 直接交给 serde_yaml_ng:
/// serde_json 开了 arbitrary_precision 后,Number 的序列化走一个内部令牌
/// (`$serde_json::private::Number`),只有 serde_json 自己的序列化器认得——别的
/// 序列化器会把每个数字输出成一层畸形映射。这里手工转成 YAML 自己的 Value:
/// 能被 u64/i64/f64 精确表示的数字按数值输出(与从前一致),放不下的大整数/
/// 高精度小数原样输出成无引号的标量(不丢精度)
pub fn json_to_yaml(s: &str) -> Result<String, String> {
    let v = validate(s).map_err(|e| e.display())?;
    // 原样输出靠占位符:serde_yaml_ng 没有「原样输出这个标量」的通道(长得像数字的
    // 字符串一律加引号),所以树里先放占位符、输出后再换回数字文本。占位符可能撞上
    // 输入里的同名字符串(输出里就不止一处),撞上了换个序号重来
    for attempt in 0..8 {
        let mut exact = ExactNumbers { attempt, texts: Vec::new() };
        let y = json_to_yaml_value(&v, &mut exact);
        let text = serde_yaml_ng::to_string(&y)
            .map_err(|e| tf!("Cannot serialize as YAML: {e}", "无法序列化成 YAML:{e}"))?;
        if let Some(out) = exact.put_back(text) {
            return Ok(out);
        }
    }
    Err(tf!(
        "Cannot write these numbers losslessly",
        "这些数字无法无损转换"
    ))
}

/// 放不进 YAML 数值类型的数字:树里先放占位符,输出后换回原始数字
struct ExactNumbers {
    attempt: u32,
    texts: Vec<String>,
}

impl ExactNumbers {
    fn placeholder(&mut self, text: String) -> String {
        self.texts.push(text);
        format!("__shujing_number_{}__{}__", self.attempt, self.texts.len() - 1)
    }

    /// 每个占位符恰好出现一次才替换;撞上输入里的字符串就不止一处,返回 None
    fn put_back(&self, mut text: String) -> Option<String> {
        for (i, t) in self.texts.iter().enumerate() {
            let marker = format!("__shujing_number_{}__{i}__", self.attempt);
            if text.matches(&marker).count() != 1 {
                return None;
            }
            text = text.replace(&marker, t);
        }
        Some(text)
    }
}

fn json_to_yaml_value(v: &Value, exact: &mut ExactNumbers) -> serde_yaml_ng::Value {
    use serde_yaml_ng::Value as Y;
    match v {
        Value::Null => Y::Null,
        Value::Bool(b) => Y::Bool(*b),
        Value::Number(n) => json_number_to_yaml(n, exact),
        Value::String(s) => Y::String(s.clone()),
        Value::Array(a) => Y::Sequence(a.iter().map(|v| json_to_yaml_value(v, exact)).collect()),
        Value::Object(o) => Y::Mapping(
            o.iter()
                .map(|(k, v)| (Y::String(k.clone()), json_to_yaml_value(v, exact)))
                .collect(),
        ),
    }
}

/// 数字 → YAML 数值。f64 能原样表示才走 f64(1.0/0.1/1e2 这类),否则说明
/// 精度放不下(20 位以上的整数、17 位以上有效数字的小数),保留原始数字
fn json_number_to_yaml(n: &serde_json::Number, exact: &mut ExactNumbers) -> serde_yaml_ng::Value {
    use serde_yaml_ng::Value as Y;
    if let Some(u) = n.as_u64() {
        return Y::Number(u.into());
    }
    if let Some(i) = n.as_i64() {
        return Y::Number(i.into());
    }
    let round_trips = n
        .as_f64()
        .filter(|f| f.is_finite())
        .map(|f| canon_decimal(&n.to_string()) == canon_decimal(&f.to_string()))
        .unwrap_or(false);
    if round_trips {
        return Y::Number(n.as_f64().unwrap().into());
    }
    Y::String(exact.placeholder(plain_number(&n.to_string())))
}

/// 原样输出的数字文本:整数照抄;带指数的补成 YAML 1.1 认的浮点形态
/// (必须有小数点、指数必须带符号——`1e400` 会被当成字符串)
fn plain_number(text: &str) -> String {
    match text.split_once(['e', 'E']) {
        Some((mantissa, exp)) => {
            let mantissa = if mantissa.contains('.') {
                mantissa.to_string()
            } else {
                format!("{mantissa}.0")
            };
            match exp.strip_prefix('-') {
                Some(digits) => format!("{mantissa}e-{digits}"),
                None => format!("{mantissa}e+{}", exp.strip_prefix('+').unwrap_or(exp)),
            }
        }
        None => text.to_string(),
    }
}

/// 十进制数字符串的规范形:(是否负数, 去掉首尾零的有效数字, 小数点位置)。
/// "1.0"/"1"/"1e0"/"01.000" 规范成同一个值;不是纯十进制数字返回 None
fn canon_decimal(s: &str) -> Option<(bool, Vec<u8>, i32)> {
    let (neg, body) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (mantissa, exp) = match body.find(['e', 'E']) {
        Some(i) => (&body[..i], body[i + 1..].parse::<i32>().ok()?),
        None => (body, 0),
    };
    let (int_part, frac_part) = match mantissa.find('.') {
        Some(i) => (&mantissa[..i], &mantissa[i + 1..]),
        None => (mantissa, ""),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return None;
    }
    let mut digits: Vec<u8> = int_part.bytes().chain(frac_part.bytes()).collect();
    if !digits.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut point = int_part.len() as i32 + exp;
    let lead = digits.iter().take_while(|b| **b == b'0').count();
    digits.drain(..lead);
    point -= lead as i32;
    let trail = digits.iter().rev().take_while(|b| **b == b'0').count();
    digits.truncate(digits.len() - trail);
    Some((neg && !digits.is_empty(), digits, point))
}

/// YAML 文本 → 美化 JSON(YAML 的隐式类型按 YAML 规则解析;JSON ⊂ YAML,
/// 所以纯 JSON 输入也会原样美化)
pub fn yaml_to_json(s: &str) -> Result<String, String> {
    let v: Value = serde_yaml_ng::from_str(s)
        .map_err(|e| tf!("Cannot parse YAML: {e}", "无法解析 YAML:{e}"))?;
    serde_json::to_string_pretty(&v).map_err(|e| {
        tf!("Cannot serialize as JSON: {e}", "无法序列化成 JSON:{e}")
    })
}

// ---------------------------------------------------------------- JSONPath 子集

/// JSONPath 的常用子集(批次135):`$` 根、`.key` / `['key']` 取成员、
/// `[n]` / `[n,m]` 数组下标(支持负数 = 从尾数)、`[*]` / `.*` 全部元素、
/// `..key` 递归下降。过滤表达式([?(@.x>1)])不在支持范围,报错说明。
/// 返回全部命中(保持文档顺序)
pub fn jsonpath(value: &Value, path: &str) -> Result<Vec<Value>, String> {
    let segments = parse_path(path)?;
    let mut nodes = vec![value.clone()];
    for seg in segments {
        let mut next = Vec::new();
        for node in &nodes {
            match &seg {
                Seg::Key(k) => match node {
                    Value::Object(map) => {
                        if let Some(v) = map.get(k) {
                            next.push(v.clone());
                        }
                    }
                    _ => {}
                },
                Seg::Wildcard => match node {
                    Value::Object(map) => next.extend(map.values().cloned()),
                    Value::Array(arr) => next.extend(arr.iter().cloned()),
                    _ => {}
                },
                Seg::Index(i) => {
                    if let Value::Array(arr) = node {
                        let idx = if *i < 0 { arr.len() as i64 + *i } else { *i };
                        if idx >= 0 && (idx as usize) < arr.len() {
                            next.push(arr[idx as usize].clone());
                        }
                    }
                }
                Seg::Multi(idxs) => {
                    if let Value::Array(arr) = node {
                        for i in idxs {
                            let idx = if *i < 0 { arr.len() as i64 + *i } else { *i };
                            if idx >= 0 && (idx as usize) < arr.len() {
                                next.push(arr[idx as usize].clone());
                            }
                        }
                    }
                }
                Seg::Recursive(k) => collect_recursive(node, k, &mut next),
            }
        }
        nodes = next;
    }
    Ok(nodes)
}

#[derive(Debug, Clone, PartialEq)]
enum Seg {
    Key(String),
    Wildcard,
    Index(i64),
    Multi(Vec<i64>),
    Recursive(String),
}

fn parse_path(path: &str) -> Result<Vec<Seg>, String> {
    let p = path.trim();
    if p.is_empty() {
        return Err(i18n::t!("Enter a path", "请输入路径").to_string());
    }
    if !p.starts_with('$') {
        return Err(i18n::t!("The path must start with $", "路径必须以 $ 开头").to_string());
    }
    let chars: Vec<char> = p.chars().collect();
    let mut i = 1usize;
    let mut segs = Vec::new();
    while i < chars.len() {
        match chars[i] {
            '.' if i + 1 < chars.len() && chars[i + 1] == '.' => {
                // 递归下降 ..key(也可能是 ..[...] → 不支持,报错)
                i += 2;
                let start = i;
                while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                    i += 1;
                }
                let k: String = chars[start..i].iter().collect();
                if k.is_empty() || k == "*" {
                    return Err(i18n::t!("Recursive descent needs a key, e.g. ..name", "递归下降需要键名,如 ..name").to_string());
                }
                segs.push(Seg::Recursive(k));
            }
            '.' => {
                i += 1;
                if i < chars.len() && chars[i] == '*' {
                    segs.push(Seg::Wildcard);
                    i += 1;
                } else {
                    let start = i;
                    while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                        i += 1;
                    }
                    let k: String = chars[start..i].iter().collect();
                    if k.is_empty() {
                        return Err(i18n::t!("Empty member name in the path", "路径里有空的成员名").to_string());
                    }
                    segs.push(Seg::Key(k));
                }
            }
            '[' => {
                i += 1;
                if i < chars.len() && chars[i] == '\'' {
                    // ['key']
                    i += 1;
                    let start = i;
                    while i < chars.len() && chars[i] != '\'' {
                        i += 1;
                    }
                    if i >= chars.len() {
                        return Err(i18n::t!("Unclosed ['key']", "['key'] 没有闭合").to_string());
                    }
                    let k: String = chars[start..i].iter().collect();
                    segs.push(Seg::Key(k));
                    i += 1; // 引号
                    if i < chars.len() && chars[i] == ']' {
                        i += 1;
                    }
                } else if i < chars.len() && chars[i] == '*' {
                    segs.push(Seg::Wildcard);
                    i += 1;
                    if i < chars.len() && chars[i] == ']' {
                        i += 1;
                    }
                } else {
                    // 数字与逗号
                    let start = i;
                    while i < chars.len() && chars[i] != ']' {
                        i += 1;
                    }
                    if i >= chars.len() {
                        return Err(i18n::t!("Unclosed [index]", "[下标] 没有闭合").to_string());
                    }
                    let body: String = chars[start..i].iter().collect();
                    i += 1;
                    if body.contains('?') || body.contains('(') || body.contains('@') {
                        return Err(i18n::t!(
                            "Filter expressions [?(...)] are not supported; use index/wildcard paths",
                            "暂不支持过滤表达式 [?(…)],请用下标或通配写法"
                        ).to_string());
                    }
                    let idxs: Result<Vec<i64>, _> =
                        body.split(',').map(|x| x.trim().parse::<i64>()).collect();
                    let idxs = idxs.map_err(|_| {
                        i18n::t!("Index must be an integer", "下标必须是整数").to_string()
                    })?;
                    if idxs.is_empty() {
                        return Err(i18n::t!("Empty index", "下标为空").to_string());
                    }
                    if idxs.len() == 1 {
                        segs.push(Seg::Index(idxs[0]));
                    } else {
                        segs.push(Seg::Multi(idxs));
                    }
                }
            }
            c => {
                // 裸键名($store 之类不标准写法)按成员处理,容错
                let start = i;
                let mut j = i;
                while j < chars.len() && chars[j] != '.' && chars[j] != '[' {
                    j += 1;
                }
                i = j;
                let k: String = chars[start..i].iter().collect();
                if k.is_empty() {
                    return Err(i18n::tf!("Unexpected character: {c}", "无法识别的字符:{c}"));
                }
                segs.push(Seg::Key(k));
            }
        }
    }
    Ok(segs)
}

fn collect_recursive(node: &Value, key: &str, out: &mut Vec<Value>) {
    if let Value::Object(map) = node {
        if let Some(v) = map.get(key) {
            out.push(v.clone());
        }
        for v in map.values() {
            collect_recursive(v, key, out);
        }
    } else if let Value::Array(arr) = node {
        for v in arr {
            collect_recursive(v, key, out);
        }
    }
}

#[cfg(test)]
mod yaml_tests {
    use super::*;

    #[test]
    fn json_yaml_roundtrip() {
        let json = r#"{"name":"数镜","price":128,"tags":["数据库","客户端"],"nested":{"ok":true,"pi":3.14,"empty":null}}"#;
        let yaml = json_to_yaml(json).unwrap();
        assert!(yaml.contains("name: 数镜"), "键值对应出现 YAML 形式:\n{yaml}");
        assert!(yaml.contains("tags:"), "数组应出现 YAML 形式:\n{yaml}");
        // 回来:结构一致
        let back = yaml_to_json(&yaml).unwrap();
        let a = validate(json).unwrap();
        let b = validate(&back).unwrap();
        assert_eq!(a, b);
        // 需要引号的字符串(缩进/特殊符号)不丢内容
        let tricky = r#"{"s":"line1\nline2  indent: yes"}"#;
        let y = json_to_yaml(tricky).unwrap();
        assert_eq!(validate(&yaml_to_json(&y).unwrap()).unwrap(), validate(tricky).unwrap());
    }

    #[test]
    fn yaml_errors_are_bilingual() {
        // 顶层缩进错误
        assert!(yaml_to_json("a: [unclosed").is_err());
        // JSON 输入非法时 json_to_yaml 先报校验错误
        let err = json_to_yaml("{bad").unwrap_err();
        assert!(!err.is_empty());
    }
}

#[cfg(test)]
mod jsonpath_tests {
    use super::*;
    use serde_json::json;

    fn store() -> Value {
        json!({
            "store": {
                "book": [
                    {"title": "A", "price": 10, "author": "alice"},
                    {"title": "B", "price": 20, "author": "bob"}
                ],
                "location": "1F"
            },
            "author": "root"
        })
    }

    #[test]
    fn jsonpath_covers_common_syntax() {
        let v = store();
        // 取成员与数组下标
        assert_eq!(
            jsonpath(&v, "$.store.book[0].title").unwrap(),
            vec![json!("A")]
        );
        // 负下标
        assert_eq!(jsonpath(&v, "$.store.book[-1].title").unwrap(), vec![json!("B")]);
        // 多下标
        assert_eq!(
            jsonpath(&v, "$.store.book[0,1].title").unwrap(),
            vec![json!("A"), json!("B")]
        );
        // 通配
        assert_eq!(jsonpath(&v, "$.store.book[*].price").unwrap(), vec![json!(10), json!(20)]);
        // 递归下降(文档顺序,先命中外层)
        let got = jsonpath(&v, "$..author").unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], json!("root"));
        assert_eq!(got[1], json!("alice"));
        assert_eq!(got[2], json!("bob"));
        // ['key'] 写法与对象通配
        assert_eq!(jsonpath(&v, "$['store']['location']").unwrap(), vec![json!("1F")]);
        assert_eq!(jsonpath(&v, "$.store.*").unwrap().len(), 2); // book 数组 + location
        // 错误:不以 $ 开头、空路径、过滤表达式不支持
        assert!(jsonpath(&v, "store.book").is_err());
        assert!(jsonpath(&v, "").is_err());
        let err = jsonpath(&v, "$..book[?(@.price>10)]").unwrap_err();
        assert!(err.contains("过滤表达式") || err.contains("Filter"), "{err}");
    }
}

