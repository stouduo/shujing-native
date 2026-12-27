//! 查询、表页、冻结列和右键菜单共用的剪贴板格式。
use super::RowAccess;

/// 原生菜单有时只发送 Copy，键盘则可能同时发送两种事件。每帧只处理一次。
pub(crate) fn copy_requested(input: &egui::InputState) -> bool {
    (input.modifiers.command && input.key_pressed(egui::Key::C))
        || input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::Copy))
}

/// 只借用剪贴板文本。读到目标区域边界即可，至少看两行两列以区分单值填充和块粘贴。
pub(crate) fn parse_clipboard(text: &str, remaining: (usize, usize)) -> Vec<Vec<&str>> {
    text.trim_matches('\n')
        .split('\n')
        .take(remaining.0.max(2))
        .map(|line| {
            line.trim_end_matches('\r')
                .split('\t')
                .take(remaining.1.max(2))
                .collect()
        })
        .collect()
}

/// TSV 需要保持矩形。多格复制时压平换行和制表符，单格复制仍保留原始内容。
fn push_field(out: &mut String, text: &str) {
    let mut start = 0;
    for (i, &b) in text.as_bytes().iter().enumerate() {
        if matches!(b, b'\r' | b'\n' | b'\t') {
            out.push_str(&text[start..i]);
            if b != b'\n' || i == 0 || text.as_bytes()[i - 1] != b'\r' {
                out.push(' ');
            }
            start = i + 1;
        }
    }
    out.push_str(&text[start..]);
}

pub(crate) fn rows_tsv<R: RowAccess + ?Sized>(
    rows: &R,
    columns: &[usize],
    indices: impl IntoIterator<Item = usize>,
    headers: Option<&[String]>,
) -> String {
    if columns.is_empty() {
        return String::new();
    }
    let indices = indices.into_iter();
    let count = indices.size_hint().0.min(rows.row_count());
    let capacity = count
        .saturating_mul(columns.len())
        .saturating_mul(8)
        .min(8 << 20);
    let mut out = String::with_capacity(capacity);
    let mut first = true;
    if let Some(names) = headers {
        for (pos, &col) in columns.iter().enumerate() {
            if pos > 0 {
                out.push('\t');
            }
            push_field(&mut out, names.get(col).map_or("", String::as_str));
        }
        first = false;
    }
    for row in indices {
        if row >= rows.row_count() {
            continue;
        }
        if !first {
            out.push('\n');
        }
        first = false;
        for (pos, &col) in columns.iter().enumerate() {
            if pos > 0 {
                out.push('\t');
            }
            push_field(&mut out, rows.cell_str(row, col).unwrap_or("NULL"));
        }
    }
    out
}

pub(crate) fn selection_tsv_vis<R: RowAccess + ?Sized>(
    columns: &[String],
    rows: &R,
    vis: &[usize],
    ((r1, c1), (r2, c2)): ((usize, usize), (usize, usize)),
    headers: bool,
) -> String {
    let end = c2.saturating_add(1).min(vis.len());
    let selected = vis.get(c1..end).unwrap_or_default();
    let indices = r1..r2.saturating_add(1).min(rows.row_count());
    rows_tsv(rows, selected, indices, headers.then_some(columns))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_window_preserves_block_semantics_at_edges() {
        let text = "00\t01\t02\n10\t11\t12\n20\t21\t22";
        let block = parse_clipboard(text, (1, 1));
        assert_eq!(block, vec![vec!["00", "01"], vec!["10", "11"]]);
        assert_eq!(block[0][0].as_ptr(), text.as_ptr());
        assert_eq!(parse_clipboard("单值\r\n", (1, 1)), vec![vec!["单值"]]);
    }

    #[test]
    fn reordered_tsv_keeps_empty_rows_nulls_and_multibyte_text_aligned() {
        let names = ["名\t称", "隐藏", "列\r\n名"].map(String::from);
        let rows = vec![
            vec![Some("甲\r\n乙\r丙\n\t丁".into()), Some("x".into())],
            vec![Some("".into()), None, Some("末".into())],
        ];
        assert_eq!(
            rows_tsv(&rows, &[2, 0], [1, 7, 0], Some(&names)),
            "列 名\t名 称\n末\t\nNULL\t甲 乙 丙  丁"
        );
        assert_eq!(rows_tsv(&rows, &[0], [1, 0], None), "\n甲 乙 丙  丁");
        assert_eq!(
            selection_tsv_vis(
                &names,
                &rows,
                &[0],
                ((0, 1), (usize::MAX, usize::MAX)),
                true
            ),
            ""
        );
    }
}
