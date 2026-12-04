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
