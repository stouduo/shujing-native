//! 表页和查询页共用的待保存改动。只在编辑时更新索引，滚动时直接借用。
use super::RowAccess;
use std::collections::BTreeMap;

#[derive(Debug)]
struct Change {
    value: Option<String>,
    // 表页原地改行，首次写入时移入旧值。查询页的原值始终在 RowStore 中。
    original: Option<String>,
}

#[derive(Default, Debug)]
pub(crate) struct PendingChanges {
    rows: BTreeMap<usize, BTreeMap<String, Change>>,
    count: usize,
}

impl PendingChanges {
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn clear(&mut self) {
        self.rows.clear();
        self.count = 0;
    }

    /// 外层 None 表示未编辑，内层 None 表示显式写入 NULL。
    pub fn get(&self, row: usize, column: &str) -> Option<Option<&str>> {
        Some(self.rows.get(&row)?.get(column)?.value.as_deref())
    }

    fn remove(&mut self, row: usize, column: &str) {
        if let Some(cols) = self.rows.get_mut(&row) {
            if cols.remove(column).is_some() {
                self.count -= 1;
            }
            if cols.is_empty() {
                self.rows.remove(&row);
            }
        }
    }

    fn set(&mut self, row: usize, column: &str, value: Option<String>, original: Option<String>) {
        let cols = self.rows.entry(row).or_default();
        if let Some(change) = cols.get_mut(column) {
            change.value = value;
        } else {
            cols.insert(column.to_owned(), Change { value, original });
            self.count += 1;
        }
    }

    pub fn edit_table(
        &mut self,
        row: usize,
        column: &str,
        cell: &mut Option<String>,
        value: Option<String>,
    ) {
        if *cell == value {
            return;
        }
        if self
            .rows
            .get(&row)
            .and_then(|cols| cols.get(column))
            .is_some_and(|change| change.original == value)
        {
            *cell = value;
            self.remove(row, column);
        } else {
            let old = std::mem::replace(cell, value.clone());
            self.set(row, column, value, old);
        }
    }

    pub fn edit_query(
        &mut self,
        row: usize,
        column: &str,
        original: Option<&str>,
        value: Option<String>,
    ) {
        if value.as_deref() == original {
            self.remove(row, column);
        } else {
            self.set(row, column, value, None);
        }
    }

    /// 保存时直接逐行生成 SET 字段，避免重新分组。
    pub fn updates(&self) -> impl Iterator<Item = (usize, Vec<(String, Option<String>)>)> + '_ {
        self.rows.iter().map(|(&row, cols)| {
            (
                row,
                cols.iter()
                    .map(|(name, change)| (name.clone(), change.value.clone()))
                    .collect(),
            )
        })
    }

    #[cfg(test)]
    pub fn snapshot(&self) -> Vec<(usize, String, Option<String>)> {
        self.updates()
            .flat_map(|(row, cols)| {
                cols.into_iter()
                    .map(move |(name, value)| (row, name, value))
            })
            .collect()
    }
}

/// 单格绘制、编辑、复制及查看全文统一从这里读，原始结果仍留给主键定位和回滚。
pub(super) struct DisplayRows<'a, R: ?Sized> {
    pub rows: &'a R,
    pub columns: &'a [String],
    pub changes: Option<&'a PendingChanges>,
}

impl<R: RowAccess + ?Sized> RowAccess for DisplayRows<'_, R> {
    fn row_count(&self) -> usize {
        self.rows.row_count()
    }

    fn row_len(&self, row: usize) -> usize {
        self.rows.row_len(row)
    }

    fn cell_str(&self, row: usize, col: usize) -> Option<&str> {
        self.display(row, col).0
    }
}

impl<R: RowAccess + ?Sized> DisplayRows<'_, R> {
    pub fn display(&self, row: usize, col: usize) -> (Option<&str>, bool) {
        if let Some(changes) = self.changes {
            if let Some(value) = self
                .columns
                .get(col)
                .and_then(|name| changes.get(row, name))
            {
                return (value, true);
            }
        }
        (self.rows.cell_str(row, col), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_changes_group_by_row_and_restore_null_and_primary_values() {
        let mut edits = PendingChanges::default();
        let mut cell = None;
        edits.edit_table(1, "city", &mut cell, Some("杭州".into()));
        edits.edit_table(1, "city", &mut cell, Some("杭州".into()));
        assert_eq!(edits.len(), 1);
        edits.edit_table(1, "city", &mut cell, Some("宁波".into()));
        edits.edit_query(0, "name", Some("old"), None);
        edits.edit_query(0, "city", None, Some("北京".into()));
        assert_eq!(edits.len(), 3);
        assert_eq!(edits.get(0, "name"), Some(None));
        assert_eq!(edits.get(0, "unknown"), None);
        assert_eq!(edits.updates().next().unwrap().1.len(), 2);
        edits.edit_table(1, "city", &mut cell, None);
        assert_eq!(cell, None);
        assert_eq!(edits.updates().count(), 1);
        edits.edit_query(0, "name", Some("old"), Some("old".into()));
        edits.edit_query(0, "city", None, None);
        assert!(edits.is_empty());
        assert!(edits.rows.is_empty());
    }
}
