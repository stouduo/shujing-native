//! 表格编辑按单元格持有 String。没有显示的页只保留连续的文本和行列索引。
//! 缓存仅在内存里流转，不持久化，也不需要重新查库。
use super::RowStore;
use crate::RowAccess;
use std::cell::{Cell, OnceCell};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

type Rows = Vec<Vec<Option<String>>>;

// 切换标签在 UI 线程进行。超大页不做同步压缩，也不扫描大量单元格。
const MAX_TEXT: usize = 2 * 1024 * 1024;
const MAX_CELLS: usize = 32 * 1024;

enum Page {
    Native(Arc<RowStore>),
    // 浏览只解压连续文本，保留原索引。切走时可直接重新压缩。
    Decoded(RowStore),
    Packed {
        text: Box<[u8]>,
        cells: Vec<(u32, u32)>,
        row_starts: Vec<u32>,
    },
}

impl Page {
    fn new(mut store: Arc<RowStore>) -> Self {
        // 共享中的结果不复制；只有独占的中等大小文本值得尝试压缩。
        if let Some(rows) = Arc::get_mut(&mut store) {
            if (8192..=MAX_TEXT).contains(&rows.buf.len()) {
                if let Ok(bytes) = snap::raw::Encoder::new().compress_vec(rows.buf.as_bytes()) {
                    if bytes.len() <= rows.buf.len() * 7 / 8 {
                        return Self::Packed {
                            text: bytes.into_boxed_slice(),
                            cells: std::mem::take(&mut rows.cells),
                            row_starts: std::mem::take(&mut rows.row_starts),
                        };
                    }
                }
            }
            if rows.buf.len() <= MAX_TEXT {
                rows.buf.shrink_to_fit();
            }
        }
        Self::Native(store)
    }

    fn decode(self) -> Self {
        let Self::Packed {
            text,
            cells,
            row_starts,
        } = self
        else {
            return self;
        };
        // 仅处理本进程用 UTF-8 压缩的页。
        let bytes = snap::raw::Decoder::new()
            .decompress_vec(&text)
            .expect("internal table page must decompress");
        Self::Decoded(RowStore {
            buf: String::from_utf8(bytes).expect("table page was UTF-8"),
            cells,
            row_starts,
        })
    }

    fn expand(self) -> Rows {
        match self.decode() {
            Self::Native(rows) => rows.to_vecs(),
            Self::Decoded(rows) => rows.to_vecs(),
            Self::Packed { .. } => unreachable!(),
        }
    }
}

/// 浏览时借用连续文本，只有需要行向量的操作（如编辑）才分配每个单元格的 String。
#[derive(Default)]
pub struct TableRows {
    live: OnceCell<Rows>,
    page: Cell<Option<Page>>,
    page_len: usize,
}

impl TableRows {
    pub fn deferred(rows: Arc<RowStore>) -> Self {
        Self {
            page_len: rows.len(),
            page: Cell::new(Some(Page::new(rows))),
            live: OnceCell::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.live.get().map_or(self.page_len, Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 借用当前页。可变借用仅用于首次解压，并防止借用期间切换存储形式。
    pub fn view(&mut self) -> &dyn RowAccess {
        if self.page.get_mut().is_none() {
            return self.live.get_or_init(Vec::new);
        }
        let page = self.page.get_mut();
        if matches!(page, Some(Page::Packed { .. })) {
            *page = page.take().map(Page::decode);
        }
        match page.as_ref() {
            Some(Page::Native(rows)) => rows.as_ref(),
            Some(Page::Decoded(rows)) => rows,
            _ => unreachable!(),
        }
    }

    /// 只在离开一页时调用。检查预算通过后再移走原文，避免大字段引起切页卡顿。
    pub fn park(&mut self) -> bool {
        // Decoded 一定来自预算内的压缩页，复用索引，不逐行重建。
        if matches!(self.page.get_mut(), Some(Page::Decoded(_))) {
            let Some(Page::Decoded(rows)) = self.page.take() else {
                unreachable!()
            };
            self.page.set(Some(Page::new(Arc::new(rows))));
            return true;
        }
        let Some(rows) = self.live.get() else {
            return false;
        };
        if rows.is_empty() || rows.len() > MAX_CELLS {
            return false;
        }
        let mut bytes = 0;
        let mut cells = 0;
        for row in rows {
            cells += row.len();
            if cells > MAX_CELLS {
                return false;
            }
            for text in row.iter().flatten() {
                bytes += text.len();
                if bytes > MAX_TEXT {
                    return false;
                }
            }
        }
        let mut store = RowStore::with_capacity(rows.len(), 0);
        store.cells.reserve_exact(cells);
        store.buf.reserve_exact(bytes);
        for row in self.live.take().unwrap() {
            store.push_row(row);
        }
        *self = Self::deferred(Arc::new(store));
        true
    }
}

impl Deref for TableRows {
    type Target = Rows;

    fn deref(&self) -> &Rows {
        self.live
            .get_or_init(|| self.page.take().map(Page::expand).unwrap_or_default())
    }
}

impl DerefMut for TableRows {
    fn deref_mut(&mut self) -> &mut Rows {
        let _ = Self::deref(self);
        self.live.get_mut().unwrap()
    }
}

impl From<Rows> for TableRows {
    fn from(rows: Rows) -> Self {
        Self {
            live: OnceCell::from(rows),
            ..Default::default()
        }
    }
}

impl FromIterator<Vec<Option<String>>> for TableRows {
    fn from_iter<I: IntoIterator<Item = Vec<Option<String>>>>(iter: I) -> Self {
        Self::from(iter.into_iter().collect::<Rows>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_page_roundtrip_releases_previous_representation() {
        let mut store = RowStore::new();
        store.push_row([Some("旧"), None, Some(""), Some("\0\n\t")]);
        store.set_cell(0, 0, Some("新"));
        store.end_row();
        store.push_row([Some("华东🙂".repeat(4096))]);
        let mut expected = store.to_vecs();
        let mut rows = TableRows::deferred(Arc::new(store));
        assert_eq!(rows.len(), 3);
        assert!(!rows.is_empty());
        assert!(!rows.park());
        assert!(rows.live.get().is_none());
        let Some(Page::Packed { text, .. }) = rows.page.get_mut() else {
            panic!("repeating text was not compressed");
        };
        assert!(text.len() < 4096);
        assert_eq!(*rows, expected);
        assert!(rows.page.take().is_none());
        rows[0][0] = None;
        expected[0][0] = None;
        rows.push(vec![Some("后加的行".into())]);
        expected.push(vec![Some("后加的行".into())]);
        for _ in 0..3 {
            assert!(rows.park());
            assert_eq!(rows.len(), 4);
            assert_eq!(*rows, expected);
        }
    }

    #[test]
    fn browsing_never_expands_cells_and_edits_are_visible() {
        let mut source = RowStore::new();
        source.push_row([Some("甲".repeat(4096)), None, Some(String::new())]);
        source.end_row();
        let mut rows = TableRows::deferred(Arc::new(source));
        for _ in 0..2 {
            let page = rows.view();
            assert_eq!(page.row_count(), 2);
            assert_eq!(page.row_len(1), 0);
            assert_eq!(page.cell_str(0, 0).unwrap().len(), 3 * 4096);
            assert_eq!(page.cell_str(0, 1), None);
            assert_eq!(page.cell_str(0, 2), Some(""));
            assert!(rows.live.get().is_none());
            assert!(rows.park());
            assert!(matches!(rows.page.get_mut(), Some(Page::Packed { .. })));
        }
        rows[0][1] = Some("改".into());
        assert_eq!(rows.view().cell_str(0, 1), Some("改"));
        assert!(rows.park());
        assert_eq!(rows.view().cell_str(0, 1), Some("改"));
        assert_eq!(TableRows::default().view().row_count(), 0);
    }

    #[test]
    fn shared_page_stays_shared_until_first_read() {
        let mut store = RowStore::new();
        store.push_row([Some("abcd".repeat(4096))]);
        let shared = Arc::new(store);
        let mut rows = TableRows::deferred(Arc::clone(&shared));
        assert_eq!(rows.view().cell_str(0, 0), shared.cell(0, 0));
        assert!(!rows.park());
        assert!(rows.live.get().is_none());
        assert_eq!(rows.len(), 1);
        assert_eq!(Arc::strong_count(&shared), 2);
        assert_eq!(*rows, shared.to_vecs());
        assert_eq!(Arc::strong_count(&shared), 1);
        let mut empty = TableRows::default();
        assert!(empty.is_empty());
        assert!(!empty.park());
        empty.push(vec![None, Some(String::new())]);
        assert!(empty.park());
        assert_eq!(empty[0], [None, Some(String::new())]);
    }

    #[test]
    fn oversized_pages_keep_live_data_without_repacking_on_switch() {
        let mut rows = TableRows::from(vec![vec![Some("x".repeat(MAX_TEXT + 1))]]);
        assert!(!rows.park());
        assert_eq!(rows[0][0].as_ref().unwrap().len(), MAX_TEXT + 1);
        let mut rows = TableRows::from(vec![vec![None; MAX_CELLS + 1]]);
        assert!(!rows.park());
        assert_eq!(rows[0].len(), MAX_CELLS + 1);
    }
}
