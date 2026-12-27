//! SQL 轻量语法高亮:TextEdit layouter + 简单 tokenizer(关键字/字符串/数字/注释)。

use crate::theme;
use egui::text::LayoutJob;
use std::sync::Arc;

// 按 ASCII 顺序排列，用二分匹配短标识符，不为每个词创建大写字符串。
const KEYWORDS: &[&str] = &[
    "ADD",
    "ALL",
    "ALTER",
    "AND",
    "AS",
    "ASC",
    "AUTO_INCREMENT",
    "AVG",
    "BETWEEN",
    "BY",
    "CASE",
    "COUNT",
    "CREATE",
    "CROSS",
    "DATABASES",
    "DEFAULT",
    "DELETE",
    "DESC",
    "DESCRIBE",
    "DISTINCT",
    "DROP",
    "ELSE",
    "END",
    "EXISTS",
    "EXPLAIN",
    "FOREIGN",
    "FROM",
    "GROUP",
    "HAVING",
    "IF",
    "IN",
    "INDEX",
    "INNER",
    "INSERT",
    "INTO",
    "IS",
    "JOIN",
    "KEY",
    "LEFT",
    "LIKE",
    "LIMIT",
    "MAX",
    "MIN",
    "NOT",
    "NULL",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OUTER",
    "PRIMARY",
    "REFERENCES",
    "REPLACE",
    "RIGHT",
    "SELECT",
    "SET",
    "SHOW",
    "SUM",
    "TABLE",
    "TABLES",
    "THEN",
    "TRUNCATE",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USING",
    "VALUES",
    "VIEW",
    "WHEN",
    "WHERE",
    "WITH",
];

/// 只复用当前窗口连续可见的排版。egui 在帧末淘汰本帧未发布的旧项。
/// 换屏、字体图集重建、主题或宽度变化时，旧字形坐标和颜色不能再用。
pub fn highlight_cached(ctx: &egui::Context, sql: &str, wrap_width: f32) -> Arc<egui::Galley> {
    type Layouts = egui::cache::FramePublisher<egui::Id, Arc<egui::Galley>>;
    let atlas = ctx.fonts(|fonts| fonts.texture_atlas());
    let key = egui::Id::new((
        sql,
        wrap_width.to_bits(),
        ctx.pixels_per_point().to_bits(),
        Arc::as_ptr(&atlas),
        theme::preset_idx(),
        theme::accent_idx(),
        theme::density_idx(),
    ));
    let cached = ctx.memory_mut(|m| m.caches.cache::<Layouts>().get(&key).cloned());
    let galley = cached.filter(|g| g.job.text == sql).unwrap_or_else(|| {
        let mut job = highlight(sql);
        job.wrap.max_width = wrap_width;
        ctx.fonts(|fonts| fonts.layout_job(job))
    });
    ctx.memory_mut(|m| m.caches.cache::<Layouts>().set(key, galley.clone()));
    galley
}

/// 只复制一次文本。空白沿用上一段的颜色，合并相邻同色区间。
pub fn highlight(sql: &str) -> LayoutJob {
    let mut job = LayoutJob {
        text: sql.to_owned(),
        ..Default::default()
    };
    let font = theme::mono(14.0);
    let colors = theme::c();
    let mut rest = sql;
    while !rest.is_empty() {
        let (token, next) = next_token(rest);
        let end = sql.len() - next.len();
        let color = if token.len() <= 8
            && next.starts_with('(')
            && ["COUNT", "SUM", "AVG", "MIN", "MAX", "ROUND", "COALESCE"]
                .iter()
                .any(|name| token.eq_ignore_ascii_case(name))
        {
            if theme::is_dark() {
                egui::Color32::from_rgb(215, 169, 248)
            } else {
                egui::Color32::from_rgb(134, 82, 191)
            }
        } else {
            token_color(token, &colors)
        };
        if let Some(last) = job.sections.last_mut() {
            if token.as_bytes()[0].is_ascii_whitespace() || last.format.color == color {
                last.byte_range.end = end;
                rest = next;
                continue;
            }
        }
        job.sections.push(egui::text::LayoutSection {
            leading_space: 0.0,
            byte_range: sql.len() - rest.len()..end,
            format: egui::TextFormat {
                line_height: Some(theme::fs_px(23.)),
                ..egui::TextFormat::simple(font.clone(), color)
            },
        });
        rest = next;
    }
    job
}

fn next_token(s: &str) -> (&str, &str) {
    let bytes = s.as_bytes();
    // 行注释
    if s.starts_with("--") {
        let end = s.find('\n').unwrap_or(s.len());
        return s.split_at(end);
    }
    // 块注释
    if s.starts_with("/*") {
        let end = s.find("*/").map(|i| i + 2).unwrap_or(s.len());
        return s.split_at(end);
    }
    // 字符串字面量
    if bytes[0] == b'\'' {
        let mut i = 1;
        while i < s.len() {
            if bytes[i] == b'\\' {
                i += 2; // 转义
                continue;
            }
            if bytes[i] == b'\'' {
                return s.split_at((i + 1).min(s.len()));
            }
            i += 1;
        }
        return s.split_at(s.len());
    }
    // 标识符/数字/其他:读到下一个分隔符
    let is_word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    if is_word(bytes[0]) {
        let mut i = 1;
        while i < bytes.len() && is_word(bytes[i]) {
            i += 1;
        }
        return s.split_at(i);
    }
    // 空白/符号:单个消费(空白成组保持换行缩进)
    if bytes[0].is_ascii_whitespace() {
        let mut i = 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        return s.split_at(i);
    }
    s.split_at(1)
}

fn token_color(tok: &str, p: &theme::Palette) -> egui::Color32 {
    let first = tok.as_bytes()[0];
    if tok.starts_with("--") || tok.starts_with("/*") {
        p.sql_comment
    } else if first == b'\'' {
        p.sql_string
    } else if first.is_ascii_digit() {
        p.sql_number
    } else if first.is_ascii_alphabetic() && tok.len() <= 16 {
        let mut buf = [0u8; 16];
        let upper = &mut buf[..tok.len()];
        upper.copy_from_slice(tok.as_bytes());
        upper.make_ascii_uppercase();
        if KEYWORDS
            .binary_search_by(|word| word.as_bytes().cmp(upper))
            .is_ok()
        {
            p.sql_keyword
        } else {
            p.text2
        }
    } else {
        p.text2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer_covers_all_cases() {
        let sql = "SELECT `name` FROM t -- note\nWHERE id = 'a\\'b' AND n > 12 /* block */";
        let mut rest = sql;
        let mut consumed = String::new();
        let mut guard = 0;
        while !rest.is_empty() && guard < 10_000 {
            let (tok, next) = next_token(rest);
            if tok.is_empty() {
                panic!("zero-length token at {rest:?}");
            }
            consumed.push_str(tok);
            rest = next;
            guard += 1;
        }
        assert_eq!(consumed, sql);
    }

    #[test]
    fn string_literal_with_escape() {
        let (tok, rest) = next_token("'a\\'b' OR 1");
        assert_eq!(tok, "'a\\'b'");
        assert_eq!(rest, " OR 1");
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn layout_follows_context_visibility_and_width() {
        let _guard = crate::render_test::RENDER_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let a = egui::Context::default();
        let b = egui::Context::default();
        let sql = "SELECT id FROM tasks WHERE id > 0";
        let render = |ctx: &egui::Context, width| {
            let mut last = None;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                last = Some(highlight_cached(ctx, sql, width))
            });
            last.unwrap()
        };
        let first = render(&a, 400.0);
        assert!(Arc::ptr_eq(&first, &render(&a, 400.0)));
        assert!(!Arc::ptr_eq(&first, &render(&b, 400.0)));
        assert!(!Arc::ptr_eq(&first, &render(&a, 60.0)));
        let old = Arc::downgrade(&first);
        drop(first);
        for _ in 0..3 {
            let _ = a.run(egui::RawInput::default(), |_| {});
        }
        assert!(old.upgrade().is_none());
    }

    #[test]
    fn sections_cover_utf8_and_keywords() {
        let _guard = crate::render_test::RENDER_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert!(KEYWORDS.windows(2).all(|pair| pair[0] < pair[1]));
        for word in KEYWORDS {
            assert!(word.len() <= 16);
            assert_eq!(
                token_color(&word.to_ascii_lowercase(), &theme::c()),
                theme::c().sql_keyword
            );
        }
        let sql = "sElEcT 用户, '中文' FROM 订单 /* 备注 */\nWHERE n = 2;";
        let job = highlight(sql);
        assert_eq!(job.text, sql);
        let mut at = 0;
        for section in job.sections {
            assert_eq!(at, section.byte_range.start);
            at = section.byte_range.end;
            assert!(sql.is_char_boundary(at));
        }
        assert_eq!(at, sql.len());
    }
}
