//! 网格与文件导出共用的只读接口。查询结果借用字符串池，普通表页借用行数组。
use crate::RowStore;
use std::sync::Arc;

pub trait RowAccess {
    fn row_count(&self) -> usize;
    fn row_len(&self, row: usize) -> usize;
    fn cell_str(&self, row: usize, col: usize) -> Option<&str>;
    fn has_cell(&self, row: usize, col: usize) -> bool {
        row < self.row_count() && col < self.row_len(row)
    }
}

impl RowAccess for RowStore {
    fn row_count(&self) -> usize {
        self.len()
    }
    fn row_len(&self, row: usize) -> usize {
        RowStore::row_len(self, row)
    }
    fn cell_str(&self, row: usize, col: usize) -> Option<&str> {
        self.cell(row, col)
    }
}

impl<R: RowAccess + ?Sized> RowAccess for Arc<R> {
    fn row_count(&self) -> usize {
        self.as_ref().row_count()
    }
    fn row_len(&self, row: usize) -> usize {
        self.as_ref().row_len(row)
    }
    fn cell_str(&self, row: usize, col: usize) -> Option<&str> {
        self.as_ref().cell_str(row, col)
    }
}

impl RowAccess for [Vec<Option<String>>] {
    fn row_count(&self) -> usize {
        self.len()
    }
    fn row_len(&self, row: usize) -> usize {
        self.get(row).map_or(0, Vec::len)
    }
    fn cell_str(&self, row: usize, col: usize) -> Option<&str> {
        self.get(row)?.get(col)?.as_deref()
    }
}

impl RowAccess for Vec<Vec<Option<String>>> {
    fn row_count(&self) -> usize {
        self.len()
    }
    fn row_len(&self, row: usize) -> usize {
        self.as_slice().row_len(row)
    }
    fn cell_str(&self, row: usize, col: usize) -> Option<&str> {
        self.as_slice().cell_str(row, col)
    }
}
