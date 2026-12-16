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

/// JSON 文本 → YAML(先校验,再交给 serde_yaml_ng)
pub fn json_to_yaml(s: &str) -> Result<String, String> {
    let v = validate(s).map_err(|e| e.display())?;
    serde_yaml_ng::to_string(&v).map_err(|e| {
        tf!("Cannot serialize as YAML: {e}", "无法序列化成 YAML:{e}")
    })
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

