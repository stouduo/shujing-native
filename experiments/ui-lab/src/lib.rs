//! Both frontends use the same temporary SQLite database, page cache and commands.
#[cfg(feature = "profile-ui")]
pub mod profile;
use rusqlite::Connection;
use shujing_core::{ConnInfo, DbType, ExecResult, Perm, Service, TableRows};
use std::{cmp::Ordering, path::Path, time::Instant};
use tempfile::TempDir;
use tokio::runtime::Runtime;

pub const ROW_LIMIT: usize = 10_000;
pub const DEFAULT_PAGE: usize = 100;
pub const WIDTH: u32 = 1360;
pub const HEIGHT: u32 = 860;
pub const SIDEBAR: f32 = 202.;
pub const ROW_H: f32 = 31.;
pub const INK: u32 = 0x202b3f;
pub const MUTED: u32 = 0x66758b;
pub const LINE: u32 = 0xe1e6ef;
pub const CANVAS: u32 = 0xf6f8fc;
pub const BLUE: u32 = 0x245edb;
pub const ACTIVE: u32 = 0xe6efff;
pub const GOOD: u32 = 0x107858;

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Table(usize),
    Run,
    Reset,
    Next,
    Prev,
    Sort(usize),
    Select(usize),
    Stress,
    Copy,
    Columns(bool),
}

pub struct Page {
    pub name: String,
    pub draft: String,
    pub columns: Vec<String>,
    pub rows: TableRows,
    pub order: Vec<usize>,
    pub sort: Option<(usize, bool)>,
    pub selected: Option<usize>,
    pub offset: Option<usize>,
    pub more: bool,
    pub elapsed: u128,
    pub error: Option<String>,
}
impl Page {
    fn new(name: String) -> Self {
        Self {
            name,
            draft: String::new(),
            columns: vec![],
            rows: TableRows::default(),
            order: vec![],
            sort: None,
            selected: None,
            offset: Some(0),
            more: false,
            elapsed: 0,
            error: None,
        }
    }
    fn query(&self, offset: usize) -> String {
        format!(
            "SELECT * FROM \"{}\" LIMIT {DEFAULT_PAGE} OFFSET {offset}",
            self.name.replace('"', "\"\"")
        )
    }
    pub fn heading(&self, col: usize) -> String {
        let arrow = match self.sort {
            Some((i, true)) if i == col => " ↑",
            Some((i, false)) if i == col => " ↓",
            _ => "",
        };
        format!("{}{arrow}", self.columns[col])
    }
    pub fn value(&self, index: usize, col: usize) -> &str {
        self.rows[self.order[index]]
            .get(col)
            .and_then(Option::as_deref)
            .unwrap_or("NULL")
    }
    pub fn preview(&self, index: usize, col: usize) -> String {
        let s = self.value(index, col);
        let mut out = s
            .chars()
            .take(96)
            .collect::<String>()
            .replace(['\n', '\r', '\t'], " ");
        if out.len() < s.len() {
            out.push('…');
        }
        out
    }
    pub fn detail(&self) -> String {
        if let Some(r) = self.selected {
            self.columns
                .iter()
                .enumerate()
                .map(|(i, c)| format!("{c}  {}", self.preview(r, i)))
                .collect::<Vec<_>>()
                .join("     ·     ")
        } else {
            "选择一行查看详情，可复制为 TSV".into()
        }
    }
    fn copy(&self) -> Option<String> {
        let r = self.selected?;
        Some(
            self.rows[self.order[r]]
                .iter()
                .map(|c| c.as_deref().unwrap_or("").replace(['\r', '\n', '\t'], " "))
                .collect::<Vec<_>>()
                .join("\t"),
        )
    }
    pub fn stats(&self) -> String {
        let where_ = match self.offset {
            Some(n) => format!("第 {} 页", n / DEFAULT_PAGE + 1),
            None if self.more => format!("已截取前 {ROW_LIMIT} 行"),
            None => "查询结果".to_owned(),
        };
        format!(
            "{}    ·    {} 行 × {} 列    ·    {} ms",
            where_,
            self.rows.len(),
            self.columns.len(),
            self.elapsed
        )
    }
    fn sort_by(&mut self, col: usize) {
        if col >= self.columns.len() {
            return;
        }
        let asc = self.sort != Some((col, true));
        let selected = self.selected.map(|r| self.order[r]);
        let rows = &self.rows;
        self.order.sort_by(|&a, &b| {
            let a = rows[a].get(col).and_then(Option::as_deref);
            let b = rows[b].get(col).and_then(Option::as_deref);
            let ord = match (a, b) {
                (Some(a), Some(b)) => match (a.parse::<f64>(), b.parse::<f64>()) {
                    (Ok(a), Ok(b)) => a.total_cmp(&b),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    _ => a.cmp(b),
                },
                _ => a.cmp(&b),
            };
            if asc { ord } else { ord.reverse() }
        });
        self.selected = selected.and_then(|r| self.order.iter().position(|&v| v == r));
        self.sort = Some((col, asc));
    }
}

pub struct Lab {
    pub pages: Vec<Page>,
    pub active: usize,
    pub col_start: usize,
    pub revision: u64,
    pub message: String,
    service: Service,
    rt: Runtime,
    _dir: TempDir,
}

// Each run owns its files and connection settings. Never open the production configuration.
fn create_demo(path: &Path) -> rusqlite::Result<()> {
    let mut db = Connection::open(path)?;
    let tx = db.transaction()?;
    for month in 1..=10 {
        tx.execute_batch(&format!(r#"
            CREATE TABLE orders_{month:02} (id INTEGER PRIMARY KEY, customer TEXT, region TEXT, amount REAL, status TEXT, note TEXT);
            WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<1000)
            INSERT INTO orders_{month:02} SELECT {month}*10000+i,
            CASE i%6 WHEN 1 THEN '林晓' WHEN 2 THEN '陈思远' WHEN 3 THEN '王欣' WHEN 4 THEN '顾文博' WHEN 5 THEN '周雨桐' ELSE '郑新' END,
            CASE i%4 WHEN 1 THEN '华东' WHEN 2 THEN '华南' WHEN 3 THEN '华北' ELSE '西南' END,
            round((i*1379+{month}*257)%200000/100.0,2),
            CASE i%5 WHEN 1 THEN '已完成' WHEN 2 THEN '运输中' WHEN 3 THEN '待付款' WHEN 4 THEN '已完成' ELSE '已退款' END,
            CASE WHEN i%7=0 THEN NULL ELSE printf('SJC-{month:02}-%06d', i) END FROM n;
        "#))?;
    }
    let union = (1..=10)
        .map(|n| format!("SELECT * FROM orders_{n:02}"))
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    tx.execute_batch(&format!("CREATE VIEW orders_all AS {union}"))?;
    tx.commit()
}

impl Lab {
    pub fn start() -> Result<Self, String> {
        let mut lab = Self::open()?;
        if std::env::var_os("SHUJING_LAB_STRESS").is_some() {
            lab.act(Action::Stress, "");
        }
        Ok(lab)
    }

    /// Called inside the virtual row renderer. The comparison script waits for this
    /// marker instead of sampling a process that is still preparing its database.
    pub fn report_visible(&self) {
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| {
            if std::env::var_os("SHUJING_LAB_PROFILE").is_some() {
                eprintln!(
                    "[lab] tables={} rows={} first={}",
                    self.pages.len(),
                    self.page().rows.len(),
                    self.page().value(0, 0)
                );
            }
        });
    }

    pub fn open() -> Result<Self, String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let db = dir.path().join("lab.db");
        // The benchmark supplies its own disposable database, using the same environment
        // variable as the main app. Copy it before connecting, even for this read-only UI.
        if let Some(file) = std::env::var_os("SHUJING_AUTOOPEN") {
            std::fs::copy(file, &db).map_err(|e| e.to_string())?;
        } else {
            create_demo(&db).map_err(|e| e.to_string())?;
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let service = Service::new(dir.path());
        rt.block_on(service.connect(ConnInfo {
            id: "lab".into(),
            name: "SQLite".into(),
            db_type: DbType::Sqlite,
            file_path: Some(db.to_string_lossy().into_owned()),
            read_only: true,
            perm: Some(Perm::ReadOnly),
            host: None,
            port: None,
            user: None,
            password: None,
            database: None,
            color: None,
            group: None,
            plugin: None,
            ssh: None,
        }))?;
        let mut names = rt
            .block_on(service.list_tables("lab", None))?
            .into_iter()
            .filter(|t| t.kind == "table")
            .map(|t| t.name)
            .collect::<Vec<_>>();
        names.sort();
        if names.is_empty() {
            return Err("数据库中没有可显示的表".into());
        }
        let mut lab = Self {
            pages: names.into_iter().map(Page::new).collect(),
            active: 0,
            col_start: 0,
            revision: 0,
            message: String::new(),
            service,
            rt,
            _dir: dir,
        };
        for i in 0..lab.pages.len() {
            let sql = lab.pages[i].query(0);
            lab.query(i, sql, Some(0));
        }
        Ok(lab)
    }

    pub fn visible(&self) -> std::ops::Range<usize> {
        self.col_start..(self.col_start + 6).min(self.page().columns.len())
    }
    pub fn page(&self) -> &Page {
        &self.pages[self.active]
    }
    fn query(&mut self, index: usize, sql: String, offset: Option<usize>) {
        let start = Instant::now();
        let p = &mut self.pages[index];
        p.draft = sql.clone();
        let limit = if offset.is_some() {
            DEFAULT_PAGE
        } else {
            ROW_LIMIT
        };
        let result = self
            .rt
            .block_on(self.service.run_sql("lab", sql, Some(limit)))
            .and_then(|mut results| {
                if results.len() == 1 {
                    Ok(results.remove(0))
                } else {
                    Err("请一次执行一条 SELECT".into())
                }
            });
        match result {
            Ok(ExecResult {
                columns,
                rows,
                truncated,
                ..
            }) => {
                p.more = if let Some(off) = offset {
                    rows.len() == DEFAULT_PAGE
                        && self
                            .rt
                            .block_on(self.service.run_sql(
                                "lab",
                                format!(
                                    "SELECT 1 FROM \"{}\" LIMIT 1 OFFSET {}",
                                    p.name.replace('"', "\"\""),
                                    off + DEFAULT_PAGE
                                ),
                                Some(1),
                            ))
                            .is_ok_and(|r| r.first().is_some_and(|r| !r.rows.is_empty()))
                } else {
                    truncated
                };
                p.columns = columns;
                self.col_start = 0;
                p.rows = TableRows::deferred(rows);
                p.order = (0..p.rows.len()).collect();
                p.selected = None;
                p.offset = offset;
                p.error = None;
                p.sort = None;
                p.elapsed = start.elapsed().as_millis();
                self.revision += 1;
            }
            Err(e) => p.error = Some(e),
        }
    }

    /// The editor owns the draft until the next action. Only Copy returns clipboard data.
    pub fn act(&mut self, a: Action, draft: &str) -> Option<String> {
        let i = self.active;
        self.message.clear();
        self.pages[i].draft = draft.to_owned();
        match a {
            Action::Table(n) if n != i && n < self.pages.len() => {
                self.pages[i].rows.park();
                self.active = n;
                self.col_start = 0;
                self.revision += 1;
            }
            Action::Run => self.query(i, draft.to_owned(), None),
            Action::Reset => self.query(i, self.page().query(0), Some(0)),
            Action::Stress => {
                let query = if self.pages.len() == 10 && self.pages[0].name == "orders_01" {
                    "SELECT * FROM orders_all LIMIT 10000".to_owned()
                } else {
                    format!(
                        "SELECT * FROM \"{}\" LIMIT 10000",
                        self.page().name.replace('"', "\"\"")
                    )
                };
                self.query(i, query, None);
            }
            Action::Next | Action::Prev => {
                if let Some(off) = self.page().offset {
                    let new = match a {
                        Action::Next if self.page().more => off + DEFAULT_PAGE,
                        Action::Prev => off.saturating_sub(DEFAULT_PAGE),
                        _ => off,
                    };
                    if new != off {
                        self.query(i, self.page().query(new), Some(new));
                    }
                }
            }
            Action::Sort(col) => self.pages[i].sort_by(col),
            Action::Select(row) if row < self.page().rows.len() => {
                self.pages[i].selected = Some(row)
            }
            Action::Columns(next) => {
                if next && self.col_start + 6 < self.page().columns.len() {
                    self.col_start += 6;
                }
                if !next {
                    self.col_start = self.col_start.saturating_sub(6);
                }
            }
            Action::Copy => {
                let text = self.page().copy();
                self.message = if text.is_some() {
                    "已复制所选行"
                } else {
                    "请先选择一行"
                }
                .into();
                return text;
            }
            _ => {}
        }
        None
    }
}

// Two views use identical column widths at the same logical window size.
pub fn widths(available: f32, n: usize) -> Vec<f32> {
    let weights: &[f32] = match n {
        6 => &[0.13, 0.17, 0.13, 0.15, 0.15, 0.27],
        5 => &[0.13, 0.20, 0.16, 0.16, 0.35],
        _ => &[],
    };
    (0..n)
        .map(|i| {
            (weights.get(i).copied().unwrap_or(1. / n as f32) * available)
                .floor()
                .max(78.)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn narrow_layout_and_column_paging() {
        let available = 950. - SIDEBAR - 67.;
        for n in 1..=6 {
            assert!(widths(available, n).iter().sum::<f32>() <= available);
        }
        let mut lab = Lab::open().unwrap();
        lab.act(Action::Run, "SELECT 1,2,3,4,5,6,7,8");
        assert_eq!(lab.visible(), 0..6);
        lab.act(Action::Columns(true), "");
        assert_eq!(lab.visible(), 6..8);
        lab.act(Action::Run, "SELECT NULL");
        assert_eq!(lab.visible(), 0..1);
        assert_eq!(lab.page().value(0, 0), "NULL");
        lab.act(Action::Run, "SELECT bad_syntax");
        assert!(lab.page().error.is_some());
        assert_eq!(lab.page().value(0, 0), "NULL");
    }

    #[test]
    fn pages_query_sort_copy_and_switch() {
        let mut lab = Lab::open().unwrap();
        assert_eq!(lab.pages.len(), 10);
        assert!(lab.pages.iter().all(|p| p.rows.len() == 100 && p.more));
        let sql = lab.page().draft.clone();
        lab.act(Action::Next, &sql);
        assert_eq!(lab.page().value(0, 0), "10101");
        lab.act(Action::Table(1), "SELECT 42");
        assert_eq!(lab.page().value(0, 0), "20001");
        lab.act(Action::Table(0), "abc");
        assert_eq!(lab.page().draft, "SELECT 42");
        assert_eq!(lab.page().value(0, 0), "10101");
        lab.act(Action::Run, "SELECT 10 AS amount UNION ALL SELECT 2");
        lab.act(Action::Select(0), "");
        lab.act(Action::Sort(0), "");
        assert_eq!(lab.page().value(0, 0), "2");
        assert_eq!(lab.act(Action::Copy, "").as_deref(), Some("10"));
        lab.act(Action::Stress, "");
        assert_eq!(lab.page().rows.len(), ROW_LIMIT);
        lab.act(Action::Run, "DELETE FROM orders_01");
        assert!(lab.page().error.is_some());
        lab.act(Action::Reset, "");
        assert_eq!(lab.page().value(0, 0), "10001");
        lab.act(Action::Run, "SELECT * FROM orders_01 WHERE 0");
        assert!(lab.page().rows.is_empty());
        assert_eq!(lab.page().columns.len(), 6);
    }
}

pub fn cell_color(value: &str) -> u32 {
    match value {
        "已完成" => GOOD,
        "运输中" => BLUE,
        "待付款" => 0xa56310,
        "已退款" | "NULL" => MUTED,
        _ => INK,
    }
}
