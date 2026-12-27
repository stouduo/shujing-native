//! SQL 编辑器补全。仅在编辑器聚焦时接管按键，表列名按需加载。

use crate::app::QueryTab;
use crate::table_view::TabAction;
use crate::{icons, theme};
use egui::{Color32, RichText, Sense};

const SQL_KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "GROUP BY",
    "ORDER BY",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "INSERT INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE FROM",
    "CREATE TABLE",
    "ALTER TABLE",
    "DROP TABLE",
    "JOIN",
    "LEFT JOIN",
    "RIGHT JOIN",
    "INNER JOIN",
    "ON",
    "AS",
    "AND",
    "OR",
    "NOT",
    "NULL",
    "IS NULL",
    "IS NOT NULL",
    "IN",
    "LIKE",
    "BETWEEN",
    "EXISTS",
    "DISTINCT",
    "UNION ALL",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "COUNT(*)",
    "SUM(",
    "AVG(",
    "MIN(",
    "MAX(",
    "PRIMARY KEY",
    "FOREIGN KEY",
    "REFERENCES",
    "DEFAULT",
    "AUTO_INCREMENT",
    "EXPLAIN",
    "SHOW TABLES",
    "SHOW DATABASES",
    "DESCRIBE",
    "WITH",
];

/// 从光标向前扫标识符词(字母数字_$ 与点,支持 表. / 库.表. 链)
#[cfg(test)]
fn current_word(chars: &[char], cursor: usize) -> (String, usize) {
    let cursor = cursor.min(chars.len());
    let mut start = cursor;
    while start > 0 {
        let c = chars[start - 1];
        if c.is_alphanumeric() || c == '_' || c == '$' || c == '.' {
            start -= 1;
        } else {
            break;
        }
    }
    (chars[start..cursor].iter().collect(), start)
}

/// 光标处的词与词起点(char 下标)。不把整篇 SQL collect 成 Vec<char>(万行长 SQL
/// 每帧 KB 级分配):定位光标的字节偏移仍要从头线性数一遍,但不分配、词本身只往回
/// 扫到词首。词字符集与 current_word 一致
fn current_word_at(sql: &str, cursor: usize) -> (String, usize) {
    let cursor_b = sql
        .char_indices()
        .nth(cursor)
        .map(|(b, _)| b)
        .unwrap_or(sql.len());
    let mut start_b = cursor_b;
    while start_b > 0 {
        let c = sql[..start_b].chars().next_back().unwrap();
        if c.is_alphanumeric() || c == '_' || c == '$' || c == '.' {
            start_b -= c.len_utf8();
        } else {
            break;
        }
    }
    (
        sql[start_b..cursor_b].to_string(),
        sql[..start_b].chars().count(),
    )
}

/// 大小写无关的前缀匹配,零分配(needle 须已小写;此前每个候选每帧
/// to_lowercase 一次,表名多时全是白扔的分配)
fn starts_with_ci(haystack: &str, needle_lower: &str) -> bool {
    let mut it = haystack.chars().flat_map(char::to_lowercase);
    for nc in needle_lower.chars() {
        match it.next() {
            Some(hc) if hc == nc => {}
            _ => return false,
        }
    }
    true
}

/// 词内有点时只补最后一段，数据库前缀不参与表名比较。
fn column_table(word: &str) -> Option<&str> {
    let (prefix, _) = word.rsplit_once('.')?;
    let table = prefix.rsplit('.').next()?.trim();
    (!table.is_empty()).then_some(table)
}

/// 表名来自索引的连续区间。即使全部命中也只为关键字或列名创建一个小列表。
#[derive(Default)]
struct Candidates<'a> {
    all: &'a [shujing_core::TableMeta],
    hits: &'a [usize],
    other: Vec<(&'a str, &'static str)>,
}

impl<'a> Candidates<'a> {
    fn len(&self) -> usize {
        self.hits.len() + self.other.len()
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn item(&self, index: usize) -> (&'a str, &'static str) {
        match self.hits.get(index) {
            Some(&i) => (self.all[i].name.as_str(), "表"),
            None => self.other[index - self.hits.len()],
        }
    }
}

fn build_candidates<'a>(
    word: &str,
    forced: bool,
    tables: Option<&'a crate::app::DbObjects>,
    columns: Option<&'a [String]>,
) -> Candidates<'a> {
    let mut out = Candidates::default();
    if let Some((_, typed)) = word.rsplit_once('.') {
        let prefix = typed.to_lowercase();
        out.other = columns
            .unwrap_or_default()
            .iter()
            .filter(|c| starts_with_ci(c, &prefix))
            .map(|c| (c.as_str(), "列"))
            .collect();
        return out;
    }
    if !forced && word.chars().nth(1).is_none() {
        return out;
    }
    let prefix = word.to_lowercase();
    if let Some(db) = tables {
        out.all = db.all();
        out.hits = db.prefix(&prefix);
    }
    for &k in SQL_KEYWORDS {
        if starts_with_ci(k, &prefix)
            && !tables.is_some_and(|db| db.contains_name(&k.to_ascii_lowercase()))
        {
            out.other.push((k, "关键字"));
        }
    }
    out
}

/// 插入起点:词内含点时只替换最后一个点之后的部分("users.id"→只换 "id" 段)
fn insert_start(word: &str, word_start: usize) -> usize {
    word.rfind('.')
        .map(|d| word_start + word[..d].chars().count() + 1)
        .unwrap_or(word_start)
}

/// 插入候选:按 char 下标替换 [word_start..cursor]
fn ac_insert(
    ctx: &egui::Context,
    te_id: egui::Id,
    q: &mut QueryTab,
    word_start: usize,
    cursor: usize,
    repl: &str,
) {
    let byte_at = |index| {
        q.sql
            .char_indices()
            .nth(index)
            .map_or(q.sql.len(), |(i, _)| i)
    };
    q.sql
        .replace_range(byte_at(word_start)..byte_at(cursor), repl);
    let new_pos = word_start + repl.chars().count();
    if let Some(mut st) = egui::TextEdit::load_state(ctx, te_id) {
        st.cursor
            .set_char_range(Some(egui::text_selection::CCursorRange::one(
                egui::text::CCursor::new(new_pos),
            )));
        egui::TextEdit::store_state(ctx, te_id, st);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_autocomplete(
    ui: &mut egui::Ui,
    editor: &egui::text_edit::TextEditOutput,
    tab_id: &str,
    q: &mut QueryTab,
    ac_tables: Option<&crate::app::DbObjects>,
    ac_columns: &std::collections::HashMap<crate::app::ColumnKey, Vec<String>>,
    ac_db: Option<&str>,
    ac_key: Option<egui::Key>,
    actions: &mut Vec<TabAction>,
) {
    let p = theme::c();
    let te_resp = &editor.response;
    let te_id = te_resp.id;
    let ctrl_space = ac_key == Some(egui::Key::Space);
    let dismissed = te_id.with("completion-dismissed");
    if te_resp.changed() || ctrl_space {
        ui.data_mut(|d| d.remove::<bool>(dismissed));
    }
    if ac_key == Some(egui::Key::Escape) || (ctrl_space && q.ac.as_ref().is_some_and(|a| a.forced))
    {
        q.ac = None;
        ui.data_mut(|d| d.insert_temp(dismissed, true));
        return;
    }
    if q.ac.is_none()
        && (!te_resp.has_focus() || ui.data(|d| d.get_temp::<bool>(dismissed).is_some()))
    {
        return;
    }
    let cursor = editor
        .state
        .cursor
        .char_range()
        .map(|r| r.primary.index)
        .unwrap_or(0);
    let (word, word_start) = current_word_at(&q.sql, cursor);
    let forced = ctrl_space || q.ac.as_ref().is_some_and(|a| a.forced);
    let columns = column_table(&word).and_then(|table| {
        if q.conn_id.is_empty() {
            return None;
        }
        let key = crate::app::ColumnKey {
            conn_id: q.conn_id.clone(),
            database: ac_db.map(str::to_owned),
            table: table.to_owned(),
        };
        let cols = ac_columns.get(&key);
        // 只由输入或手动补全触发。失败事件清除占位后，重绘不能触发无限重试。
        if cols.is_none() && (te_resp.changed() || ctrl_space) {
            actions.push(TabAction::AcLoadColumns { key });
        }
        cols.map(Vec::as_slice)
    });
    let rows = build_candidates(&word, forced, ac_tables, columns);
    if rows.is_empty() {
        q.ac = None;
        return;
    }
    let previous =
        q.ac.as_ref()
            .filter(|a| a.word == word && a.selected < rows.len());
    let reset = previous.is_none();
    let mut selected = previous.map_or(0, |a| a.selected);
    match ac_key {
        Some(egui::Key::ArrowDown) => selected = (selected + 1) % rows.len(),
        Some(egui::Key::ArrowUp) => selected = selected.checked_sub(1).unwrap_or(rows.len() - 1),
        Some(egui::Key::Enter | egui::Key::Tab) => {
            ac_insert(
                ui.ctx(),
                te_id,
                q,
                insert_start(&word, word_start),
                cursor,
                rows.item(selected).0,
            );
            q.ac = None;
            ui.data_mut(|d| d.insert_temp(dismissed, true));
            return;
        }
        _ => {}
    }
    q.ac = Some(crate::app::AcState {
        word: word.clone(),
        selected,
        forced,
    });

    // egui 在构帧前处理焦点导航。弹层打开时下帧的 Esc 应先关闭弹层，保留编辑焦点。
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(
            te_id,
            egui::EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            },
        )
    });
    let anchor = editor
        .cursor_range
        .as_ref()
        .map(|range| {
            editor.galley.pos_from_cursor(&range.primary).left_bottom()
                + editor.galley_pos.to_vec2()
        })
        .unwrap_or(te_resp.rect.left_bottom());
    let pos = anchor + egui::vec2(0.0, 4.0);
    let mut insert_idx: Option<usize> = None;
    let popup = egui::Area::new(egui::Id::new(("ac-popup", tab_id)))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(p.elevated)
                .stroke(egui::Stroke::new(1.0, p.border))
                .corner_radius(egui::CornerRadius::same(theme::radius_card() as u8))
                .inner_margin(egui::Margin::same(6))
                .shadow(egui::Shadow {
                    offset: [0, 6],
                    blur: 18,
                    spread: 0,
                    color: egui::Color32::from_black_alpha(80),
                })
                .show(ui, |ui| {
                    ui.set_min_width(230.0);
                    ui.set_max_width(330.0);
                    const ROW: f32 = 24.0;
                    const HEIGHT: f32 = 232.0;
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let mut scroll = egui::ScrollArea::vertical()
                        .max_height(HEIGHT)
                        .auto_shrink([false, true])
                        .id_salt("ac-list");
                    // 键盘选中项可能在虚拟视口外，先定位再绘制。鼠标自由滚动不被拉回。
                    if reset || ac_key.is_some() {
                        let id = ui.make_persistent_id(egui::Id::new("ac-list"));
                        let old = egui::scroll_area::State::load(ui.ctx(), id).unwrap_or_default();
                        let y = selected as f32 * (ROW + ui.spacing().item_spacing.y);
                        scroll = scroll.vertical_scroll_offset(
                            old.offset.y.clamp((y + ROW - HEIGHT).max(0.0), y),
                        );
                    }
                    scroll.show_rows(ui, ROW, rows.len(), |ui, range| {
                        for ci in range {
                            let (label, kind) = rows.item(ci);
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), ROW),
                                Sense::click(),
                            );
                            resp.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label)
                            });
                            if ci == selected {
                                ui.painter().rect_filled(
                                    rect,
                                    egui::CornerRadius::same(5),
                                    p.active_row,
                                );
                            } else if resp.hovered() {
                                ui.painter().rect_filled(
                                    rect,
                                    egui::CornerRadius::same(5),
                                    p.row_hover,
                                );
                            }
                            let color = if kind == "表" {
                                p.accent
                            } else if kind == "列" {
                                p.green
                            } else {
                                p.text2
                            };
                            let g = icons::text_galley(
                                ui.painter(),
                                label,
                                theme::mono(12.0),
                                Color32::PLACEHOLDER,
                                rect.width()
                                    - if ui_kit::i18n::is_english() {
                                        72.0
                                    } else {
                                        52.0
                                    },
                            );
                            ui.painter().galley(
                                egui::pos2(rect.left() + 10.0, rect.center().y - g.size().y / 2.0),
                                g,
                                color,
                            );
                            // 右缘类别(kind 同时是内部比较标记,保持中文;仅渲染时按语言转换)
                            let kind_label = match kind {
                                "表" => ui_kit::t!("table", "表"),
                                "列" => ui_kit::t!("column", "列"),
                                "关键字" => ui_kit::t!("keyword", "关键字"),
                                _ => kind,
                            };
                            ui.painter().text(
                                egui::pos2(rect.right() - 10.0, rect.center().y),
                                egui::Align2::RIGHT_CENTER,
                                kind_label,
                                egui::FontId::proportional(theme::fs_px(10.0)),
                                p.muted,
                            );
                            if resp.clicked() {
                                insert_idx = Some(ci);
                            }
                        }
                    });
                    ui.label(
                        RichText::new(ui_kit::t!(
                            "↑↓ Select · Tab/Enter Insert · Esc Close",
                            "↑↓ 选择 · Tab/Enter 插入 · Esc 关闭"
                        ))
                        .size(theme::fs_px(10.0))
                        .color(p.muted),
                    );
                });
        });
    if let Some(ci) = insert_idx {
        ac_insert(
            ui.ctx(),
            te_id,
            q,
            insert_start(&word, word_start),
            cursor,
            rows.item(ci).0,
        );
        q.ac = None;
        te_resp.request_focus();
        ui.data_mut(|d| d.insert_temp(dismissed, true));
    } else if popup.response.clicked_elsewhere() && !te_resp.clicked() {
        q.ac = None;
    }
}

#[cfg(test)]
mod ac_tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    /// 窗口扫描版与整篇 collect 版语义一致(词字符集/char 下标)
    #[test]
    fn current_word_at_matches_current_word() {
        for (sql, cur) in [
            ("SELECT * FROM us", 16),
            ("SELECT u.", 9),
            ("FROM shop.users.", 16),
            ("", 0),
            ("中文列名 x", 7), // 多字节:cursor 是 char 下标,扫描按 char 回退
        ] {
            let c = chars(sql);
            let cur = cur.min(c.len());
            assert_eq!(
                current_word_at(sql, cur),
                current_word(&c, cur),
                "sql={sql:?} cur={cur}"
            );
        }
    }

    /// 大小写无关前缀:零分配版本与 to_lowercase().starts_with 等价
    #[test]
    fn starts_with_ci_matches_lowercase_compare() {
        // 契约:needle 须已小写(调用点传的是 word.to_lowercase())
        for (hay, needle) in [
            ("Users", "use"),
            ("USERS", "use"),
            ("users", "use"),
            ("用户表", "用户"),
            ("Users", "userx"),
            ("üser", "üs"),
        ] {
            assert_eq!(
                starts_with_ci(hay, needle),
                hay.to_lowercase().starts_with(needle),
                "hay={hay:?} needle={needle:?}"
            );
        }
        assert!(starts_with_ci("Users", ""), "空前缀恒真");
    }

    #[test]
    fn word_scan_basic_and_dotted() {
        let c = chars("SELECT * FROM us");
        assert_eq!(current_word(&c, c.len()), ("us".into(), 14));
        let c = chars("SELECT u.");
        assert_eq!(current_word(&c, c.len()), ("u.".into(), 7));
        // 库.表. 链
        let c = chars("FROM shop.users.");
        assert_eq!(current_word(&c, c.len()), ("shop.users.".into(), 5));
        let c = chars("FROM 用户.姓名");
        assert_eq!(
            current_word_at("FROM 用户.姓名", c.len()),
            ("用户.姓名".into(), 5)
        );
        // 空词
        let c = chars("SELECT ");
        assert_eq!(current_word(&c, c.len()), (String::new(), 7));
    }

    #[test]
    fn insert_start_keeps_dot_prefix() {
        // 无点词:整词替换
        assert_eq!(insert_start("us", 14), 14);
        // 带点:只替换最后一个点之后的段(保留 表./库.表. 前缀)
        assert_eq!(insert_start("users.id", 10), 10 + "users.".chars().count());
        assert_eq!(
            insert_start("shop.users.id", 5),
            5 + "shop.users.".chars().count()
        );
        // 词尾就是点:插入点 = 词尾
        assert_eq!(insert_start("users.", 10), 16);
    }

    #[test]
    fn exact_table_match_suppresses_duplicate_keyword() {
        let db = crate::app::DbObjects::from(vec![shujing_core::TableMeta {
            name: "Select".into(),
            kind: "table".into(),
            owner: None,
        }]);
        let c = build_candidates("sel", false, Some(&db), None);
        assert_eq!(c.len(), 1);
        assert_eq!(c.item(0), ("Select", "表"));
    }

    #[test]
    fn candidates_tables_and_keywords() {
        let tables = ["users", "user_logs"].map(|name| shujing_core::TableMeta {
            name: name.into(),
            kind: "table".into(),
            owner: None,
        });
        let db = crate::app::DbObjects::from(Vec::from(tables));
        let tables = Some(&db);
        let cols = ["id".to_string(), "user_name".to_string()];
        // 前缀 us → 两张表
        let c = build_candidates("us", false, tables, None);
        assert_eq!(c.len(), 2);
        assert_eq!(c.item(0), ("user_logs", "表"));
        assert_eq!(c.item(1), ("users", "表"));
        // 前缀 US 大小写不敏感
        assert_eq!(build_candidates("US", false, tables, None).len(), 2);
        // 词太短且未强制 → 空
        assert!(build_candidates("u", false, tables, None).is_empty());
        // 强制空词 → 表+关键字
        let c = build_candidates("", true, tables, None);
        assert_eq!(c.item(1), ("users", "表"));
        assert!(c
            .other
            .iter()
            .any(|(l, k)| *l == "SELECT" && *k == "关键字"));
        // 表.列
        let c = build_candidates("users.id", false, tables, Some(&cols));
        assert_eq!(c.other, vec![("id", "列")]);
        assert_eq!(column_table("db.orders.o"), Some("orders"));
        assert_eq!(column_table(".o"), None);
        // 列缓存缺失不展示不可插入的候选，保留编辑器键盘操作。
        assert!(build_candidates("orders.o", false, tables, None).is_empty());
    }
}

#[test]
#[ignore]
fn bench_catalog_completions() {
    let tables = crate::app::DbObjects::from(
        (0..100_000)
            .map(|i| shujing_core::TableMeta {
                name: format!("orders_{i:05}"),
                kind: "table".into(),
                owner: None,
            })
            .collect::<Vec<_>>(),
    );
    let mut changed = vec![];
    let mut repeated = vec![];
    for cycle in 0..6 {
        for word in [
            "",
            "or",
            "ord",
            "orders",
            "orders_",
            "orders_9",
            "orders_97",
            "orders_978",
            "ord",
            "xyz",
        ] {
            for dest in [&mut changed, &mut repeated] {
                let start = std::time::Instant::now();
                let result = build_candidates(word, true, Some(&tables), None);
                std::hint::black_box(&result);
                if cycle > 0 {
                    dest.push(start.elapsed());
                }
            }
        }
    }
    for (scenario, mut times) in [("changed", changed), ("repeated", repeated)] {
        times.sort();
        eprintln!(
            "completion {scenario} median={:?} p95={:?}",
            times[24], times[47]
        );
    }
}
