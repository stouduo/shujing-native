//! 表页和查询页共用的文件导出。UI 只选择目标路径，阻塞线程负责编码、写盘和报告结果。
use crate::app::{BgEvent, ShujingApp, TabKind};
use shujing_core::RowAccess;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::sync::mpsc::Sender;

#[derive(Clone, Copy)]
pub enum Format {
    Csv,
    Json,
    Xlsx,
    Parquet,
}

/// 详情面板只导出当前一行，包括已经暂存的编辑。不会将整页展开为字符串。
pub fn save_row(app: &mut ShujingApp, tab_id: &str, index: usize) {
    let Some(TabKind::Table(table)) = app
        .tabs
        .iter_mut()
        .find(|t| t.id == tab_id)
        .map(|t| &mut t.kind)
    else {
        return;
    };
    if index >= table.rows.len() {
        return;
    }
    let Some(path) = rfd::FileDialog::new()
        .set_file_name("row.csv")
        .add_filter("CSV", &["csv"])
        .save_file()
    else { return };
    let rows = table.rows.view();
    let row = (0..table.columns.len())
        .map(|i| rows.cell_str(index, i).map(str::to_owned))
        .collect::<Vec<_>>();
    write_background(
        table.columns.clone(),
        vec![row],
        path,
        Format::Csv,
        app.event_tx.clone(),
    );
}

pub fn save(app: &ShujingApp, tab_id: &str, format: Format) {
    let Some(tab) = app.tabs.iter().find(|t| t.id == tab_id) else {
        return;
    };
    let (filter, extension, name) = match format {
        Format::Csv => ("CSV", "csv", "export.csv".to_owned()),
        Format::Json => {
            let TabKind::Query(q) = &tab.kind else { return };
            (
                "JSON",
                "json",
                format!("query-results-{}.json", q.active_set + 1),
            )
        }
        Format::Xlsx => (
            "Excel",
            "xlsx",
            match &tab.kind {
                TabKind::Table(t) => format!("{}.xlsx", t.table),
                _ => ui_kit::t!("query-results.xlsx", "查询结果.xlsx").to_owned(),
            },
        ),
        Format::Parquet => (
            "Parquet",
            "parquet",
            ui_kit::t!("query-results.parquet", "查询结果.parquet").to_owned(),
        ),
    };
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(name)
        .add_filter(filter, &[extension])
        .save_file()
    else {
        return;
    };
    let tx = app.event_tx.clone();
    match &tab.kind {
        TabKind::Table(t) => write_background(t.columns.clone(), t.rows.clone(), path, format, tx),
        TabKind::Query(q) => {
            if let Some(r) = q
                .results
                .get(q.active_set)
                .filter(|r| !r.columns.is_empty())
            {
                // 查询结果是 Arc<RowStore>，无须展开成逐格 String。
                write_background(r.columns.clone(), r.rows.clone(), path, format, tx);
            }
        }
        _ => {}
    }
}

pub fn write_background<R: RowAccess + Send + 'static>(
    columns: Vec<String>,
    rows: R,
    path: PathBuf,
    format: Format,
    tx: Sender<BgEvent>,
) {
    crate::net::spawn_blocking(move || {
        let result = match format {
            Format::Csv | Format::Json => {
                let write = || -> io::Result<()> {
                    let mut out = BufWriter::new(std::fs::File::create(&path)?);
                    if matches!(format, Format::Csv) {
                        write_csv(&mut out, &columns, &rows)?;
                    } else {
                        write_json(&mut out, &columns, &rows)?;
                    }
                    out.flush()
                };
                write()
                    .map(|_| path.display().to_string())
                    .map_err(|e| ui_kit::tf!("Export failed: {e}", "导出失败: {e}"))
            }
            Format::Xlsx => shujing_core::excel::export_xlsx_from(&columns, &rows, &path)
                .map(|_| path.display().to_string()),
            Format::Parquet => {
                shujing_core::parquet_preview::export_parquet_from(&columns, &rows, &path)
                    .map(|n| format!("{} · {n} rows", path.display()))
            }
        };
        let _ = tx.send(BgEvent::ExportDone { result });
    });
}

fn csv_field(out: &mut impl Write, value: &str) -> io::Result<()> {
    // 四种分隔符都是 ASCII，扫字节即可，避免对长文本逐字符解码。
    if !value
        .bytes()
        .any(|b| matches!(b, b',' | b'"' | b'\n' | b'\r'))
    {
        return out.write_all(value.as_bytes());
    }
    out.write_all(b"\"")?;
    for (i, part) in value.split('"').enumerate() {
        if i != 0 {
            out.write_all(b"\"\"")?;
        }
        out.write_all(part.as_bytes())?;
    }
    out.write_all(b"\"")
}

pub fn write_csv(
    out: &mut impl Write,
    columns: &[String],
    rows: &(impl RowAccess + ?Sized),
) -> io::Result<()> {
    out.write_all("\u{FEFF}".as_bytes())?;
    for (i, name) in columns.iter().enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        csv_field(out, name)?;
    }
    out.write_all(b"\n")?;
    for r in 0..rows.row_count() {
        for i in 0..columns.len() {
            if i > 0 {
                out.write_all(b",")?;
            }
            csv_field(out, rows.cell_str(r, i).unwrap_or(""))?;
        }
        out.write_all(b"\n")?;
    }
    Ok(())
}

fn write_json(
    out: &mut impl Write,
    columns: &[String],
    rows: &(impl RowAccess + ?Sized),
) -> io::Result<()> {
    let names: Vec<_> = columns
        .iter()
        .map(serde_json::to_string)
        .collect::<Result<_, _>>()?;
    out.write_all(b"[\n")?;
    for r in 0..rows.row_count() {
        if r > 0 {
            out.write_all(b",\n")?;
        }
        out.write_all(b"  {")?;
        for (i, name) in names.iter().enumerate() {
            if i > 0 {
                out.write_all(b",")?;
            }
            write!(out, "\n    {name}: ")?;
            match rows.cell_str(r, i) {
                None => out.write_all(b"null")?,
                // 验证 JSON 数字语法，仅用 f64 检查有限性，原文写出保留大整数。
                Some(v)
                    if matches!(v, "true" | "false")
                        || (matches!(v.as_bytes().first(), Some(b'-' | b'0'..=b'9'))
                            && v.trim_end() == v
                            && serde_json::from_str::<f64>(v).is_ok_and(f64::is_finite)) =>
                {
                    out.write_all(v.as_bytes())?
                }
                Some(v) => serde_json::to_writer(&mut *out, v)?,
            }
        }
        out.write_all(b"\n  }")?;
    }
    if rows.row_count() > 0 {
        out.write_all(b"\n")?;
    }
    out.write_all(b"]")
}

/// 复制到剪贴板需要完整文本，复用与文件相同的格式。
pub fn export_rows_json(columns: &[String], rows: &(impl RowAccess + ?Sized)) -> String {
    let mut out = Vec::new();
    write_json(&mut out, columns, rows).expect("writing JSON to Vec");
    String::from_utf8(out).expect("JSON is UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;
    use shujing_core::RowStore;
    use std::sync::Arc;

    #[test]
    fn export_shared_rows_round_trip_all_formats() {
        let dir = std::env::temp_dir().join(format!("sj-export-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let columns = vec!["id".to_owned(), "a,b".to_owned(), "value".to_owned()];
        let mut data = RowStore::new();
        data.push_row([Some("1"), Some("张三"), Some("")]);
        data.push_row([Some("2"), None, Some("42")]);
        data.push_row([Some("3"), Some("abc")]);
        let rows = Arc::new(data);
        for (format, file) in [
            (Format::Csv, "out.csv"),
            (Format::Json, "out.json"),
            (Format::Xlsx, "out.xlsx"),
            (Format::Parquet, "out.parquet"),
        ] {
            let path = dir.join(file);
            let (tx, rx) = std::sync::mpsc::channel();
            write_background(columns.clone(), rows.clone(), path.clone(), format, tx);
            let BgEvent::ExportDone { result } =
                rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap()
            else {
                panic!("missing export result")
            };
            result.unwrap();
            match format {
                Format::Csv => assert_eq!(
                    std::fs::read_to_string(&path).unwrap(),
                    "\u{FEFF}id,\"a,b\",value\n1,张三,\n2,,42\n3,abc,\n"
                ),
                Format::Json => assert_eq!(
                    std::fs::read_to_string(&path).unwrap(),
                    export_rows_json(&columns, &rows)
                ),
                Format::Xlsx => {
                    let (header, records) =
                        shujing_core::excel::parse_xlsx(path.to_str().unwrap()).unwrap();
                    assert_eq!(header, columns);
                    assert_eq!(records[0][1], "张三");
                    assert_eq!(records[1][2], "42");
                }
                Format::Parquet => {
                    let data = shujing_core::parquet_preview::preview(&path, 10).unwrap();
                    assert_eq!(data.columns, columns);
                    assert_eq!(data.rows[0][2].as_deref(), Some(""));
                    assert_eq!(data.rows[1][2].as_deref(), Some("42"));
                    assert_eq!(data.rows[2][2], None);
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn export_text_preserves_identifiers_and_escapes_special_characters() {
        let columns = vec!["a\"b".to_owned()];
        let mut rows = RowStore::new();
        for v in [
            "001",
            "1.",
            "+2",
            "1e999",
            "18446744073709551619",
            "\r\"x\n",
        ] {
            rows.push_row([Some(v)]);
        }
        let json = export_rows_json(&columns, &rows);
        let data: serde_json::Value = serde_json::from_str(&json).unwrap();
        for (i, expected) in ["001", "1.", "+2", "1e999"].iter().enumerate() {
            assert_eq!(data[i]["a\"b"].as_str(), Some(*expected));
        }
        assert_eq!(data[4]["a\"b"].to_string(), "18446744073709551619");
        assert_eq!(data[5]["a\"b"], "\r\"x\n");
        let mut out = Vec::new();
        write_csv(&mut out, &columns, &rows).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("\u{FEFF}\"a\"\"b\"\n"));
        assert!(text.ends_with("\"\r\"\"x\n\"\n"));
    }
}

/// 每种格式独立进程运行，便于用 /usr/bin/time -l 采集峰值内存。
#[test]
#[ignore]
fn bench_large_export() {
    let name = std::env::var("SHUJING_BENCH_FORMAT").unwrap_or_else(|_| "parquet".into());
    let format = match name.as_str() {
        "parquet" => Format::Parquet,
        "xlsx" => Format::Xlsx,
        "json" => Format::Json,
        "csv" => Format::Csv,
        _ => panic!("expected csv/json/xlsx/parquet"),
    };
    let mut rows = shujing_core::RowStore::new();
    let columns = ["id", "name", "category", "data", "score"]
        .map(str::to_owned)
        .to_vec();
    let suffix = "x".repeat(160);
    for i in 0..150_000 {
        rows.push_row([
            Some(i.to_string().as_str()),
            Some(format!("user_{i:06}").as_str()),
            Some("已确认"),
            Some(format!("row_{i:06}_{suffix}").as_str()),
            (i % 3 != 0).then_some("4.5"),
        ]);
    }
    let rows = std::sync::Arc::new(rows);
    let path = std::env::temp_dir().join(format!("sj-test-{}.{}", uuid::Uuid::new_v4(), name));
    let (tx, rx) = std::sync::mpsc::channel();
    let start = std::time::Instant::now();
    write_background(columns, rows.clone(), path.clone(), format, tx);
    let BgEvent::ExportDone { result } = rx
        .recv_timeout(std::time::Duration::from_secs(180))
        .unwrap()
    else {
        panic!("expected export completion")
    };
    result.unwrap();
    eprintln!(
        "export {name} time={:?} bytes={}",
        start.elapsed(),
        std::fs::metadata(&path).unwrap().len()
    );
    std::fs::remove_file(path).unwrap();
}
