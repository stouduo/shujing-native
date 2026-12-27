//! Parquet 文件预览:只读前 N 行转字符串网格(行组顺序),不做 schema 推断。

use parquet::file::reader::{FileReader, SerializedFileReader};
use std::path::Path;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParquetPreview {
    pub columns: Vec<String>,
    /// 各列的类型名(逻辑注解优先,退到物理类型),与 columns 等长;
    /// 嵌套列取不到时为空串。给结果网格表头第二行
    pub column_types: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub total_rows: i64,
    pub row_groups: usize,
    pub file_size: u64,
    /// 预览是否截断(total_rows > rows.len())
    pub truncated: bool,
}

pub fn preview(path: &std::path::Path, max_rows: usize) -> Result<ParquetPreview, String> {
    let file_size = std::fs::metadata(path)
        .map(|m| m.len())
        .map_err(|e| i18n::tf!("Failed to read file metadata: {e}", "读取文件信息失败: {e}"))?;
    let reader = SerializedFileReader::try_from(path)
        .map_err(|e| i18n::tf!("Failed to open the Parquet file: {e}", "打开 Parquet 失败: {e}"))?;
    let meta = reader.metadata();
    let total_rows = meta.file_metadata().num_rows();
    let row_groups = meta.num_row_groups();

    // 列名:取第一个行组的 schema(各行组一致)
    let mut columns: Vec<String> = meta
        .file_metadata()
        .schema_descr()
        .columns()
        .iter()
        .map(|c| c.name().to_string())
        .collect();

    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    let mut first_row_cols: Option<Vec<String>> = None;
    for row in reader
        .get_row_iter(None)
        .map_err(|e| i18n::tf!("Failed to read rows: {e}", "读取行失败: {e}"))?
    {
        if rows.len() >= max_rows {
            break;
        }
        let Ok(row) = row else { continue };
        let cols: Vec<(String, parquet::record::Field)> = row.into_columns();
        if first_row_cols.is_none() {
            first_row_cols = Some(cols.iter().map(|(n, _)| n.clone()).collect());
        }
        let cells = cols
            .into_iter()
            .map(|(_, f)| field_to_string(&f))
            .collect();
        rows.push(cells);
    }
    // 行迭代器给出的列名最可靠(与单元格一一对应)
    if let Some(names) = first_row_cols {
        columns = names;
    }

    let truncated = rows.len() < total_rows.max(0) as usize;
    // 列类型按 schema 描述符取(列名可能被行迭代器的名字覆盖,类型按下标对齐;
    // 行数不一致的嵌套 schema 取不到的类型留空)
    let mut column_types: Vec<String> = meta
        .file_metadata()
        .schema_descr()
        .columns()
        .iter()
        .map(|c| column_type_name(c))
        .collect();
    column_types.resize(columns.len(), String::new());
    Ok(ParquetPreview {
        columns,
        column_types,
        rows,
        total_rows,
        row_groups,
        file_size,
        truncated,
    })
}

/// 列描述符 → 类型名(小写,写法与各连接器上报的一致,归入同一套类别色):
/// 逻辑注解优先(UTF8/DECIMAL/TIMESTAMP/整数位宽…),没有注解退到物理类型。
/// BYTE_ARRAY/FIXED_LEN_BYTE_ARRAY 裸写通常是二进制;INT96 是遗留时间戳。
fn column_type_name(desc: &parquet::schema::types::ColumnDescriptor) -> String {
    // PhysicalType 是 basic::Type 的别名(物理类型枚举)
    use parquet::basic::{LogicalType, Type as PhysicalType};
    let logical = desc.logical_type();
    match logical {
        Some(LogicalType::String | LogicalType::Enum) => "string",
        Some(LogicalType::Json) => "json",
        Some(LogicalType::Bson) => "binary",
        Some(LogicalType::Uuid) => "uuid",
        Some(LogicalType::Date) => "date",
        Some(LogicalType::Time { .. }) => "time",
        Some(LogicalType::Timestamp { .. }) => "timestamp",
        Some(LogicalType::Decimal { .. }) => "decimal",
        Some(LogicalType::Float16) => "float",
        Some(LogicalType::Integer {
            bit_width,
            is_signed,
        }) => {
            let base = match bit_width {
                8 => "tinyint",
                16 => "smallint",
                32 => "int",
                _ => "bigint",
            };
            return if is_signed {
                base.to_string()
            } else {
                // classify_type 认 uint8/uint16/uint32/uint64
                format!("uint{}", match bit_width {
                    8 => 8,
                    16 => 16,
                    32 => 32,
                    _ => 64,
                })
            };
        }
        // Map/List 是分组注解,叶子列没有自己的注解,退到物理类型
        Some(LogicalType::Map | LogicalType::List | LogicalType::Unknown) | None => {
            match desc.physical_type() {
                PhysicalType::BOOLEAN => "bool",
                PhysicalType::INT32 => "int",
                PhysicalType::INT64 => "bigint",
                PhysicalType::INT96 => "timestamp",
                PhysicalType::FLOAT => "float",
                PhysicalType::DOUBLE => "double",
                PhysicalType::BYTE_ARRAY | PhysicalType::FIXED_LEN_BYTE_ARRAY => "binary",
            }
        }
    }
    .to_string()
}

/// Field → 文本:数值/字符串直接转,Float16/Decimal/Date/时间戳/嵌套类型
/// 走 Display(语义正确且稳定);preview 只读展示不需要更高保真
/// Field → Option<String>:Null=None,基础类型直接转,其余走 Display(语义正确)
fn field_to_string(f: &parquet::record::Field) -> Option<String> {
    use parquet::record::Field;
    match f {
        Field::Null => None,
        Field::Str(s) => Some(s.clone()),
        Field::Bool(v) => Some(v.to_string()),
        Field::Byte(v) => Some(v.to_string()),
        Field::Short(v) => Some(v.to_string()),
        Field::Int(v) => Some(v.to_string()),
        Field::Long(v) => Some(v.to_string()),
        Field::UByte(v) => Some(v.to_string()),
        Field::UShort(v) => Some(v.to_string()),
        Field::UInt(v) => Some(v.to_string()),
        Field::ULong(v) => Some(v.to_string()),
        Field::Float(v) => Some(v.to_string()),
        Field::Double(v) => Some(v.to_string()),
        // BYTE_ARRAY 无逻辑类型时回来是 Bytes:优先按 UTF-8 还原文本(导出工具
        // 常不写 STRING 逻辑注解),非 UTF-8 才退到字节表示
        Field::Bytes(b) => match std::str::from_utf8(b.data()) {
            Ok(t) => Some(t.to_string()),
            Err(_) => Some(f.to_string()),
        },
        Field::Float16(_) | Field::Decimal(_) | Field::Date(_) | Field::TimestampMillis(_)
        | Field::TimestampMicros(_) | Field::Group(_)
        | Field::ListInternal(_) | Field::MapInternal(_) => Some(f.to_string()),
    }
}

/// 行集导出为 Parquet 文件。列类型自动推断:
/// 全列可解析 i32 → INT32;可解析 i64 → INT64;可解析 f64 → DOUBLE;其余 BYTE_ARRAY/UTF8。
/// 值按文本协议进出(与网格一致),NULL 保留。返回写入行数。
pub fn export_parquet(
    columns: &[String],
    rows: &[Vec<Option<String>>],
    path: &Path,
) -> Result<u64, String> {
    export_parquet_from(columns, rows, path)
}

// 大文本列的值和非空标记仅在当前行组内有效。
const EXPORT_GROUP_ROWS: usize = 8192;

/// 类型推断扫描整列，后续所有行组使用同一份 schema。
pub fn export_parquet_from<R: crate::RowAccess + ?Sized>(
    columns: &[String],
    rows: &R,
    path: &Path,
) -> Result<u64, String> {
    use parquet::basic::{Repetition, Type as PType};
    use parquet::data_type::{ByteArray, ByteArrayType, DoubleType, Int32Type, Int64Type};
    use parquet::file::properties::WriterProperties;
    use parquet::file::writer::SerializedFileWriter;
    use parquet::schema::types::Type as SchemaType;

    #[derive(Clone, Copy, PartialEq)]
    enum ColKind {
        I32,
        I64,
        F64,
        Str,
    }

    let n = rows.row_count();

    let infer_kind = |ci| -> ColKind {
        let mut kind = ColKind::I32;
        for v in (0..n).filter_map(|r| rows.cell_str(r, ci)) {
            // 空字符串是有效值，不能跳过，否则非空标记与数值列长度不一致。
            let t = v.trim();
            let next = match kind {
                ColKind::I32 => {
                    if t.parse::<i32>().is_ok() {
                        ColKind::I32
                    } else if t.parse::<i64>().is_ok() {
                        ColKind::I64
                    } else if t.parse::<f64>().is_ok() {
                        ColKind::F64
                    } else {
                        ColKind::Str
                    }
                }
                ColKind::I64 => {
                    if t.parse::<i64>().is_ok() {
                        ColKind::I64
                    } else if t.parse::<f64>().is_ok() {
                        ColKind::F64
                    } else {
                        ColKind::Str
                    }
                }
                ColKind::F64 => {
                    if t.parse::<f64>().is_ok() {
                        ColKind::F64
                    } else {
                        ColKind::Str
                    }
                }
                ColKind::Str => ColKind::Str,
            };
            kind = next;
            if kind == ColKind::Str {
                break;
            }
        }
        kind
    };

    let kinds: Vec<ColKind> = (0..columns.len()).map(infer_kind).collect();

    let mut fields: Vec<std::sync::Arc<SchemaType>> = Vec::new();
    for (i, name) in columns.iter().enumerate() {
        let ty = match kinds[i] {
            ColKind::I32 => PType::INT32,
            ColKind::I64 => PType::INT64,
            ColKind::F64 => PType::DOUBLE,
            ColKind::Str => PType::BYTE_ARRAY,
        };
        // 字符串列补 UTF8 逻辑注解:回读时类型名能标成 string(否则按裸 BYTE_ARRAY 报 binary)
        let mut b = SchemaType::primitive_type_builder(name, ty)
            .with_repetition(Repetition::OPTIONAL);
        if ty == PType::BYTE_ARRAY {
            b = b.with_logical_type(Some(parquet::basic::LogicalType::String));
        }
        let f = b
            .build()
            .map_err(|e| i18n::tf!("Failed to build the Parquet schema: {e}", "Parquet schema 构建失败: {e}"))?;
        fields.push(std::sync::Arc::new(f));
    }
    let schema = SchemaType::group_type_builder("schema")
        .with_fields(fields)
        .build()
        .map_err(|e| i18n::tf!("Failed to build the Parquet schema: {e}", "Parquet schema 构建失败: {e}"))?;
    let file = std::fs::File::create(path).map_err(|e| i18n::tf!("Failed to create the Parquet file: {e}", "Parquet 创建失败: {e}"))?;
    let props = WriterProperties::builder().build();
    let mut writer = SerializedFileWriter::new(
        file,
        std::sync::Arc::new(schema),
        std::sync::Arc::new(props),
    )
    .map_err(|e| i18n::tf!("Parquet write failed: {e}", "Parquet 写入失败: {e}"))?;
    // 空表也保留一个空行组，和之前的文件布局一致。
    for start in (0..n.max(1)).step_by(EXPORT_GROUP_ROWS) {
        let end = (start + EXPORT_GROUP_ROWS).min(n);
        let values = |ci| (start..end).filter_map(move |r| rows.cell_str(r, ci));
        let mut rg = writer
            .next_row_group()
            .map_err(|e| i18n::tf!("Parquet write failed: {e}", "Parquet 写入失败: {e}"))?;

        for (ci, col_name) in columns.iter().enumerate() {
            let mut col = rg
                .next_column()
                .map_err(|e| i18n::tf!("Parquet write failed: {e}", "Parquet 写入失败: {e}"))?
                .ok_or_else(|| i18n::tf!("Parquet column missing: {col_name}", "Parquet 列缺失: {col_name}"))?;
            let def: Vec<i16> = (start..end)
                .map(|r| i16::from(rows.cell_str(r, ci).is_some()))
                .collect();
            // 类型已由上面的完整扫描确认。解析失败要报错，不能漏掉非 NULL 值。
            macro_rules! write_numbers {
                ($rust:ty, $parquet:ty) => {{
                    let vals = values(ci)
                        .map(|v| v.trim().parse::<$rust>())
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| e.to_string())?;
                    col.typed::<$parquet>().write_batch(&vals, Some(&def), None)
                }};
            }
            match kinds[ci] {
                ColKind::I32 => write_numbers!(i32, Int32Type),
                ColKind::I64 => write_numbers!(i64, Int64Type),
                ColKind::F64 => write_numbers!(f64, DoubleType),
                ColKind::Str => {
                    let vals: Vec<_> = values(ci).map(ByteArray::from).collect();
                    col.typed::<ByteArrayType>().write_batch(&vals, Some(&def), None)
                }
            }
            .map_err(|e| i18n::tf!("Parquet write failed: {e}", "Parquet 写入失败: {e}"))?;
            col.close().map_err(|e| i18n::tf!("Parquet write failed: {e}", "Parquet 写入失败: {e}"))?;
        }
        rg.close().map_err(|e| i18n::tf!("Parquet write failed: {e}", "Parquet 写入失败: {e}"))?;
    }
    writer
        .close()
        .map_err(|e| i18n::tf!("Parquet write failed: {e}", "Parquet 写入失败: {e}"))?;
    Ok(n as u64)
}

#[cfg(test)]
mod tests {
    #[test]
    fn export_preserves_types_across_groups_and_empty_tables() {
        let path = std::env::temp_dir().join(format!("sj-groups-{}.parquet", std::process::id()));
        let columns = ["n".to_owned(), "text".to_owned(), "nulls".to_owned()];
        let mut rows = crate::RowStore::new();
        export_parquet_from(&columns, &rows, &path).unwrap();
        let empty = preview(&path, 10).unwrap();
        assert_eq!(empty.total_rows, 0);
        assert_eq!(empty.columns, columns);
        for _ in 0..EXPORT_GROUP_ROWS {
            rows.push_row([Some("1"), Some("42"), None]);
        }
        rows.push_row([Some("3000000000"), Some(""), None]);
        rows.push_row([None, Some("最后一行"), None]);
        export_parquet_from(&columns, &rows, &path).unwrap();
        let data = preview(&path, rows.len()).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(data.row_groups, 2);
        assert_eq!(data.column_types, ["bigint", "string", "int"]);
        assert_eq!(data.rows.len(), rows.len());
        assert_eq!(data.rows[EXPORT_GROUP_ROWS - 1][1].as_deref(), Some("42"));
        assert_eq!(data.rows[EXPORT_GROUP_ROWS], [Some("3000000000".into()), Some("".into()), None]);
        assert_eq!(data.rows[EXPORT_GROUP_ROWS + 1], [None, Some("最后一行".into()), None]);
    }

    /// 导出→预览往返:列类型要标出来(int/double/string);字符串列带 UTF8 注解
    #[test]
    fn preview_reports_column_types_roundtrip() {
        let dir = std::env::temp_dir().join("shujing-parquet-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("types.parquet");
        let columns = ["id".to_string(), "name".to_string(), "amount".to_string()];
        let rows = vec![
            vec![Some("1".into()), Some("张三".into()), Some("12.5".into())],
            vec![Some("2".into()), None, Some("-3".into())],
            vec![None, Some("李四".into()), Some("0.25".into())],
        ];
        let n = export_parquet(&columns, &rows, &path).unwrap();
        assert_eq!(n, 3);
        let pv = preview(&path, 10).unwrap();
        assert_eq!(pv.columns, ["id", "name", "amount"]);
        assert_eq!(pv.column_types, ["int", "string", "double"]);
        assert_eq!(pv.total_rows, 3);
        assert_eq!(pv.rows[1][1], None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;
    use parquet::basic::{Repetition, Type};
    use parquet::file::properties::WriterProperties;
    use parquet::file::writer::SerializedFileWriter;
    use parquet::schema::types::Type as SchemaType;

    /// 写一个小 parquet(2 列 × 3 行,含 NULL)再预览——全链路自证
    #[test]
    fn export_roundtrip_types_null_chinese() {
        let dir = std::env::temp_dir().join(format!("sj-pqx-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("out.parquet");
        let columns = vec!["id".to_string(), "score".to_string(), "name".to_string()];
        let rows = vec![
            vec![Some("1".into()), Some("91.5".into()), Some("张三".into())],
            vec![Some("2".into()), None, Some("lisi".into())],
            vec![Some("3000000000".into()), Some("72.25".into()), None],
        ];
        let n = export_parquet(&columns, &rows, &path).unwrap();
        assert_eq!(n, 3);
        let pv = preview(&path, 200).unwrap();
        assert_eq!(pv.columns, columns);
        assert_eq!(pv.rows.len(), 3);
        assert_eq!(pv.rows[0][2].as_deref(), Some("张三"));
        assert_eq!(pv.rows[1][1], None, "NULL 保真");
        assert_eq!(pv.rows[2][0].as_deref(), Some("3000000000"), "i64 溢出 i32 的值走 INT64");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_then_preview() {
        let dir = std::env::temp_dir().join(format!("sj-pq-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("t.parquet");

        let schema = SchemaType::group_type_builder("schema")
            .with_fields(vec![
                std::sync::Arc::new(
                    SchemaType::primitive_type_builder("name", Type::BYTE_ARRAY)
                        .with_repetition(Repetition::OPTIONAL)
                        .build()
                        .unwrap(),
                ),
                std::sync::Arc::new(
                    SchemaType::primitive_type_builder("age", Type::INT32)
                        .with_repetition(Repetition::OPTIONAL)
                        .build()
                        .unwrap(),
                ),
            ])
            .build()
            .unwrap();
        let file = std::fs::File::create(&path).unwrap();
        let props = WriterProperties::builder().build();
        let mut writer =
            SerializedFileWriter::new(file, std::sync::Arc::new(schema), std::sync::Arc::new(props)).unwrap();
        let mut rg = writer.next_row_group().unwrap();
        {
            use parquet::data_type::ByteArrayType;
            let mut col = rg.next_column().unwrap().unwrap();
            col.typed::<ByteArrayType>()
                .write_batch(
                    &[
                        parquet::data_type::ByteArray::from(b"\xe5\xbc\xa0\xe4\xb8\x89".to_vec()), // 张三
                        parquet::data_type::ByteArray::from(b"lisi".to_vec()),
                    ],
                    Some(&[1, 1]),
                    None,
                )
                .unwrap();
            col.close().unwrap();
        }
        {
            use parquet::data_type::Int32Type;
            let mut col = rg.next_column().unwrap().unwrap();
            col.typed::<Int32Type>()
                .write_batch(&[30, 25], Some(&[1, 1]), None)
                .unwrap();
            col.close().unwrap();
        }
        let rg_closed = rg.close().unwrap();
        let _ = rg_closed;
        writer.close().unwrap();

        let pv = preview(&path, 200).unwrap();
        assert_eq!(pv.columns, vec!["name", "age"]);
        assert_eq!(pv.rows.len(), 2);
        assert_eq!(pv.rows[0][0].as_deref(), Some("张三"));
        assert_eq!(pv.rows[0][1].as_deref(), Some("30"));
        assert!(!pv.truncated);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// CSV/JSON 文件预览(与 Parquet 同结构;row_groups=0)
pub fn preview_csv(path: &std::path::Path, max_rows: usize) -> Result<ParquetPreview, String> {
    let (headers, all) = crate::composite::parse_csv(
        path.to_str().ok_or(i18n::t!("The path contains non-UTF-8 characters", "路径含非 UTF-8 字符"))?,
    )?;
    let total = all.len() as i64;
    let rows: Vec<Vec<Option<String>>> = all
        .into_iter()
        .take(max_rows)
        .map(|r| r.into_iter().map(Some).collect())
        .collect();
    let truncated = rows.len() < total as usize;
    let file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    Ok(ParquetPreview {
        columns: headers,
        // CSV 是无 schema 来源:类型未知留空,网格退回按值判断
        column_types: vec![String::new(); rows.first().map(|r| r.len()).unwrap_or(0)],
        rows,
        total_rows: total,
        row_groups: 0,
        file_size,
        truncated,
    })
}

/// JSON 文件预览:对象数组展平(顶层键并集)/对象转键值两列/标量数组单列
pub fn preview_json(path: &std::path::Path, max_rows: usize) -> Result<ParquetPreview, String> {
    let text = std::fs::read_to_string(path).map_err(|e| i18n::tf!("Read failed: {e}", "读取失败: {e}"))?;
    let file_size = text.len() as u64;
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| i18n::tf!("JSON parsing failed: {e}", "JSON 解析失败: {e}"))?;
    fn cell(v: &serde_json::Value) -> Option<String> {
        match v {
            serde_json::Value::Null => None,
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
                Some(serde_json::to_string(v).unwrap_or_default())
            }
            other => Some(other.to_string()),
        }
    }
    let (columns, rows): (Vec<String>, Vec<Vec<Option<String>>>) = match v {
        serde_json::Value::Array(items) => {
            let mut cols: Vec<String> = Vec::new();
            for it in &items {
                if let serde_json::Value::Object(o) = it {
                    for k in o.keys() {
                        if !cols.contains(k) {
                            cols.push(k.clone());
                        }
                    }
                }
            }
            if cols.is_empty() {
                (
                    vec!["value".into()],
                    items.iter().map(|it| vec![cell(it)]).collect(),
                )
            } else {
                let rows = items
                    .iter()
                    .map(|it| match it {
                        serde_json::Value::Object(o) => {
                            cols.iter().map(|c| o.get(c).and_then(cell)).collect()
                        }
                        other => vec![cell(other)],
                    })
                    .collect();
                (cols, rows)
            }
        }
        serde_json::Value::Object(o) => (
            vec!["key".into(), "value".into()],
            o.into_iter()
                .map(|(k, v)| vec![Some(k), cell(&v)])
                .collect(),
        ),
        _ => return Err(i18n::t!("The JSON top level must be an array or an object", "JSON 顶层应是数组或对象").into()),
    };
    let total = rows.len() as i64;
    let rows: Vec<Vec<Option<String>>> = rows.into_iter().take(max_rows).collect();
    let truncated = rows.len() < total as usize;
    Ok(ParquetPreview {
        column_types: vec![String::new(); columns.len()],
        columns,
        rows,
        total_rows: total,
        row_groups: 0,
        file_size,
        truncated,
    })
}

/// 按扩展名分发(拖拽与菜单共用)
pub fn preview_data_file(path: &std::path::Path, max_rows: usize) -> Result<ParquetPreview, String> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .as_deref()
    {
        Some("parquet") => preview(path, max_rows),
        Some("csv") | Some("tsv") => preview_csv(path, max_rows),
        Some("json") | Some("ndjson") => preview_json(path, max_rows),
        other => Err(i18n::tf!("Unsupported file type: {:?} (parquet/csv/tsv/json are supported)", "不支持的文件类型: {:?}(支持 parquet/csv/tsv/json)", other)),
    }
}
