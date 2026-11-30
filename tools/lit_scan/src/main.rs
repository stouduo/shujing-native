//! lit_scan:把 Rust 源文件里含中文的字符串字面量列出来,再按人工审定的英文清单
//! 逐个回写成 ui_kit::t!(en, zh) / ui_kit::tf!(en, zh, args..)。
//!
//! 给界面文案的 i18n 迁移用。手写正则读不了 Rust 语法(字符串边界、转义、
//! format! 的嵌套括号都踩过),这里用 proc-macro2 的 token 流在语法层定位:
//! 每个 token 的字节区间来自 Span::byte_range(),非 proc-macro 上下文也能用
//! (需要 span-locations feature;syn 的 AST 节点在这个版本拿不到位置,所以
//! 走 TokenStream 遍历而不是 AST)。
//!
//!     lit_scan scan  <file>               列清单(JSON)
//!     lit_scan apply <file> <plan.json> [prefix]  按清单回写(宏前缀,默认 ui_kit::)
//!     lit_scan wrap  <file> [max_chars]   超长行上的 t!/tf! 参数逐行排开
//!
//! 清单每条: id / kind / mac(所在宏名) / line / text(字面量的值) / src(所在行)
//!   kind=lit   裸字面量            "中文"                → t!(en, zh)
//!   kind=fmt   format! 的格式串    format!("中文{}", x)   → tf!(en, zh, x)
//!   kind=raw   不自动回写,人工处理:raw string、其他宏的实参(assert/write 等)、
//!              属性里的字面量、位置核对不过的形态
//! 注释(含 doc 注释)不进 token 流或没有源码位置,天然不会被列出;
//! 已迁移的 t!(..) / tf!(..) 整组跳过。
//!
//! plan.json: {"en": {"<id>": "English text"}, "skip": ["<id>", ..]}
//! 清单里没出现的 id 原样保留并计数。en 只做引号/反斜杠转义;zh 直接复用
//! 源码里的字面量原文(含它自己的转义),不做二次转义。
//! 跳过与否、英文写什么,全由人逐条决定——这个工具不做任何语义判断。
//!
//! apply 会改变文件,之后的 id 全变(已迁移的被跳过、剩下的重新编号):
//! 要么一次写全清单,要么每轮重新 scan。
use proc_macro2::{Delimiter, Span, TokenStream, TokenTree};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Item {
    id: usize,
    kind: String,
    /// 所在宏名(裸字面量为空串;doc/attr 表示属性里)
    mac: String,
    /// 字面量 token 的字节区间 [start, end),含引号
    start: usize,
    end: usize,
    /// kind=fmt 时宏名 ident 的区间(apply 把它换成 ui_kit::tf)
    macro_start: usize,
    macro_end: usize,
    /// 字面量的值
    text: String,
    line: usize,
    /// 所在行源码(裁剪过的),给人看的上下文
    src: String,
}

#[derive(Deserialize, Debug, Default)]
struct Plan {
    #[serde(default)]
    en: BTreeMap<String, String>,
    #[serde(default)]
    skip: Vec<String>,
}

fn has_cjk(s: &str) -> bool {
    s.chars()
        .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c) || ('\u{3400}'..='\u{4DBF}').contains(&c))
}

fn line_of(src: &str, off: usize) -> usize {
    src[..off].matches('\n').count() + 1
}

fn line_src(src: &str, off: usize) -> String {
    let ls = src[..off].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let le = src[off..].find('\n').map(|p| off + p).unwrap_or(src.len());
    src[ls..le].trim().to_string()
}

/// span → 全文件字节区间;没有源码位置的 token(编译器生成的属性等)返回 None
fn rng(src: &str, s: Span) -> Option<(usize, usize)> {
    let r = s.byte_range();
    if r.end > r.start && r.end <= src.len() {
        Some((r.start, r.end))
    } else {
        None
    }
}

/// 字面量 token 的值(按源码原文重新解析,拿到转义后的真实值)
fn lit_value(l: &proc_macro2::Literal, src: &str) -> Option<String> {
    let (a, b) = rng(src, l.span())?;
    match syn::parse_str::<syn::Lit>(&src[a..b]).ok()? {
        syn::Lit::Str(s) => Some(s.value()),
        _ => None,
    }
}

struct Col {
    items: Vec<Item>,
    src: String,
}

impl Col {
    /// 记一条。只有"引号开头引号结尾且不跨行的普通字符串"才算可自动回写
    fn push(&mut self, kind: &str, mac: &str, l: &proc_macro2::Literal, mr: Option<(usize, usize)>) {
        let Some(text) = lit_value(l, &self.src) else { return };
        let Some((a, b)) = rng(&self.src, l.span()) else {
            self.items.push(Item {
                id: 0,
                kind: "raw".into(),
                mac: mac.into(),
                start: 0,
                end: 0,
                macro_start: 0,
                macro_end: 0,
                text,
                line: 0,
                src: "(没有源码位置)".into(),
            });
            return;
        };
        let raw = &self.src[a..b];
        let plain = raw.starts_with('"') && raw.ends_with('"') && !raw.contains('\n');
        let (ms, me) = mr.unwrap_or((0, 0));
        self.items.push(Item {
            id: 0,
            kind: if plain { kind } else { "raw" }.into(),
            mac: mac.into(),
            start: a,
            end: b,
            macro_start: ms,
            macro_end: me,
            text,
            line: line_of(&self.src, a),
            src: line_src(&self.src, a),
        });
    }
}

/// 递归遍历 token 流。mac = 当前所在的宏名(顶层为空串)
fn walk(ts: TokenStream, c: &mut Col, mac: &str) {
    let toks: Vec<TokenTree> = ts.into_iter().collect();
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            TokenTree::Literal(l) => {
                if lit_value(l, &c.src).is_some_and(|v| has_cjk(&v)) {
                    c.push(if mac.is_empty() { "lit" } else { "raw" }, mac, l, None);
                }
                i += 1;
            }
            TokenTree::Ident(id) => {
                // `ident!` 后跟 (..) 或 {..}:宏调用
                let is_call = matches!(toks.get(i + 1), Some(TokenTree::Punct(p))
                    if p.as_char() == '!' && p.spacing() == proc_macro2::Spacing::Alone);
                let Some(TokenTree::Group(g)) = toks.get(i + 2).filter(|_| is_call) else {
                    i += 1;
                    continue;
                };
                let name = id.to_string();
                match name.as_str() {
                    "format" if g.delimiter() == Delimiter::Parenthesis => {
                        // 宏体第一个 token 是字符串 = 格式串
                        if let Some(TokenTree::Literal(l)) = g.stream().into_iter().next() {
                            if lit_value(&l, &c.src).is_some_and(|v| has_cjk(&v)) {
                                c.push("fmt", "format", &l, rng(&c.src, id.span()));
                            }
                        }
                        walk(g.stream(), c, "format"); // 其余实参照常走
                    }
                    "t" | "tf" => {} // 已迁移,整组跳过
                    _ => walk(g.stream(), c, &name),
                }
                i += 3;
            }
            TokenTree::Group(g) => {
                let is_attr = i > 0
                    && matches!(&toks[i - 1], TokenTree::Punct(p) if p.as_char() == '#')
                    && g.delimiter() == Delimiter::Bracket;
                let inner_mac = if is_attr {
                    let is_doc = matches!(g.stream().into_iter().next(),
                        Some(TokenTree::Ident(d)) if d.to_string() == "doc");
                    if is_doc { "doc" } else { "attr" }
                } else {
                    mac
                };
                walk(g.stream(), c, inner_mac);
                i += 1;
            }
            TokenTree::Punct(_) => i += 1,
        }
    }
}

fn collect(file: &str) -> Col {
    let src = std::fs::read_to_string(file).expect("读文件");
    let ts: TokenStream = syn::parse_str(&src).expect("词法分析失败");
    let mut c = Col { items: Vec::new(), src };
    walk(ts, &mut c, "");
    let mut seen = std::collections::HashSet::new();
    c.items.retain(|it| seen.insert((it.start, it.end)));
    c.items.sort_by_key(|it| it.start);
    for (i, it) in c.items.iter_mut().enumerate() {
        it.id = i + 1;
    }
    c
}

fn apply(file: &str, plan_path: &str, prefix: &str) {
    let src = std::fs::read_to_string(file).expect("读文件");
    let plan: Plan =
        serde_json::from_str(&std::fs::read_to_string(plan_path).expect("读清单")).expect("清单不是合法 JSON");
    let c = collect(file);
    let mut out = src.clone();
    let (mut n_t, mut n_f, mut n_skip) = (0, 0, 0);
    let mut undecided = Vec::new();
    // 从后往前改,前面的位置不漂移
    for it in c.items.iter().rev() {
        if it.kind == "raw" {
            continue; // 只列出不回写,人工处理
        }
        let id = it.id.to_string();
        if plan.skip.contains(&id) {
            n_skip += 1;
            continue;
        }
        let Some(en) = plan.en.get(&id) else {
            undecided.push(it.id);
            continue;
        };
        let zh_lit = &src[it.start..it.end];
        let mut en_lit = String::from("\"");
        for ch in en.chars() {
            match ch {
                '"' => en_lit.push_str("\\\""),
                '\\' => en_lit.push_str("\\\\"),
                _ => en_lit.push(ch),
            }
        }
        en_lit.push('"');
        match it.kind.as_str() {
            "lit" => {
                out.replace_range(it.start..it.end, &format!("{prefix}t!({en_lit}, {zh_lit})"));
                n_t += 1;
            }
            "fmt" => {
                // 先改靠右的字面量位置,再改靠左的宏名位置,互不影响
                out.replace_range(it.start..it.end, &format!("{en_lit}, {zh_lit}"));
                out.replace_range(it.macro_start..it.macro_end, &format!("{prefix}tf"));
                n_f += 1;
            }
            _ => unreachable!(),
        }
    }
    std::fs::write(file, &out).expect("写文件");
    println!("applied: {n_t} t!, {n_f} tf!, {n_skip} skipped, {} undecided", undecided.len());
    if !undecided.is_empty() {
        println!("undecided ids: {undecided:?}");
    }
}

/// 把超过 max 字符的行上的 ui_kit::t!(..) / ui_kit::tf!(..) 宏组参数逐行排开。
/// 纯格式:参数文本按 token 区间原样切片,不重排参数内部,不碰字符串本身。
/// 中英文案并排后一行放不下时用;按字符数(不是字节数)判长度
fn wrap(file: &str, max: usize) {
    /// (宏名 ident 的起点, 宏组闭括号之后, 各参数的字节区间, 行首偏移)
    type Edit = (usize, usize, Vec<(usize, usize)>, usize);
    fn scan(ts: TokenStream, src: &str, edits: &mut Vec<Edit>, max: usize) {
        let toks: Vec<TokenTree> = ts.into_iter().collect();
        let mut i = 0;
        while i < toks.len() {
            if let TokenTree::Ident(id) = &toks[i] {
                let is_ours = matches!(id.to_string().as_str(), "t" | "tf")
                    && matches!(toks.get(i + 1), Some(TokenTree::Punct(p))
                        if p.as_char() == '!' && p.spacing() == proc_macro2::Spacing::Alone)
                    && matches!(toks.get(i.wrapping_sub(1)), Some(TokenTree::Punct(p)) if i > 0 && p.as_char() == ':');
                if is_ours {
                    if let Some(TokenTree::Group(g)) = toks.get(i + 2) {
                        if g.delimiter() == Delimiter::Parenthesis {
                            let ms = id.span().byte_range().start;
                            let line_start = src[..ms].rfind('\n').map(|p| p + 1).unwrap_or(0);
                            let line_end = src[ms..].find('\n').map(|p| ms + p).unwrap_or(src.len());
                            if src[line_start..line_end].chars().count() > max {
                                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                                if !inner.is_empty() {
                                    // 按顶层逗号切参数
                                    let mut params: Vec<(usize, usize)> = Vec::new();
                                    let mut cur: Option<(usize, usize)> = None;
                                    for t in &inner {
                                        if matches!(t, TokenTree::Punct(p) if p.as_char() == ',') {
                                            if let Some(p) = cur.take() {
                                                params.push(p);
                                            }
                                            continue;
                                        }
                                        let r = t.span().byte_range();
                                        cur = Some(match cur {
                                            Some((s, _)) => (s, r.end),
                                            None => (r.start, r.end),
                                        });
                                    }
                                    if let Some(p) = cur {
                                        params.push(p);
                                    }
                                    // 闭括号 = 最后一个 token 之后跳过空白的那个 ')'
                                    let bytes = src.as_bytes();
                                    let mut close = inner.last().unwrap().span().byte_range().end;
                                    while close < bytes.len() && (bytes[close] as char).is_whitespace() {
                                        close += 1;
                                    }
                                    if bytes.get(close) == Some(&b')') {
                                        edits.push((ms, close + 1, params, line_start));
                                    }
                                }
                            }
                        }
                    }
                    i += 3;
                    continue;
                }
            }
            if let TokenTree::Group(g) = &toks[i] {
                scan(g.stream(), src, edits, max);
            }
            i += 1;
        }
    }

    let src = std::fs::read_to_string(file).expect("读文件");
    let ts: TokenStream = syn::parse_str(&src).expect("词法分析失败");
    let mut edits: Vec<Edit> = Vec::new();
    scan(ts, &src, &mut edits, max);
    let mut out = src.clone();
    for (ms, me, params, line_start) in edits.iter().rev() {
        let indent = src[*line_start..*ms].chars().take_while(|c| *c == ' ').count();
        let name = src[*ms..*ms + 2].trim_end_matches('!').to_string();
        // 替换区间从宏名 ident 开始:前面的 `ui_kit::` 原样保留
        let mut s = format!("{name}!(\n");
        for (a, b) in params {
            s.push_str(&" ".repeat(indent + 4));
            s.push_str(src[*a..*b].trim());
            s.push_str(",\n");
        }
        s.push_str(&" ".repeat(indent));
        s.push(')');
        out.replace_range(*ms..*me, &s);
    }
    std::fs::write(file, &out).expect("写文件");
    println!("wrapped {} macro groups", edits.len());
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let file = args.get(2).expect("用法: lit_scan <scan|apply|wrap> <file> [..]");
    match args.get(1).map(|s| s.as_str()).unwrap_or("") {
        "scan" => println!("{}", serde_json::to_string_pretty(&collect(file).items).unwrap()),
        // apply <file> <plan.json> [prefix]:宏前缀默认 ui_kit::,core 文件传 i18n::
        "apply" => apply(
            file,
            args.get(3).expect("apply 需要 plan.json"),
            args.get(4).map(|s| s.as_str()).unwrap_or("ui_kit::"),
        ),
        "wrap" => wrap(file, args.get(3).and_then(|s| s.parse().ok()).unwrap_or(140)),
        other => panic!("未知命令 {other:?};用法见文件头"),
    }
}
