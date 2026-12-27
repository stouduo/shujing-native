//! 每个已加载库一个只读快照。刷新时整份替换，分组、搜索缓存随旧快照一起释放。
//! UI 线程可以在处理点击时修改应用状态，无需为解除借用复制表名或属主。

use shujing_core::TableMeta;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct DbObjects(Arc<Catalog>);

struct Catalog {
    objects: Vec<TableMeta>,
    tables: Vec<usize>,
    views: Vec<usize>,
    programs: Vec<usize>,
    table_count: usize,
    signature: u64,
    // 只保留最近一次搜索的下标。滚动/悬停无需再逐个转换大小写。
    search: Mutex<Option<(String, Arc<[usize]>)>>,
    names: NameIndex,
}

/// 共用一份小写 UTF-8 文字和偏移表。侧栏按驱动顺序做子串搜索，
/// SQL 补全只需两次二分，用返回的下标切片直接绘制可见候选。
struct NameIndex {
    text: String,
    offsets: Vec<usize>,
    sorted: Vec<usize>,
}

impl NameIndex {
    fn new(objects: &[TableMeta]) -> Self {
        let mut text = String::with_capacity(objects.iter().map(|o| o.name.len()).sum());
        let mut offsets = Vec::with_capacity(objects.len() + 1);
        for object in objects {
            let start = text.len();
            offsets.push(start);
            if object.name.is_ascii() {
                text.push_str(&object.name);
                text[start..].make_ascii_lowercase();
            } else {
                text.push_str(&object.name.to_lowercase());
            }
        }
        offsets.push(text.len());
        let mut sorted: Vec<_> = (0..objects.len()).collect();
        sorted.sort_by_key(|&i| &text[offsets[i]..offsets[i + 1]]);
        Self {
            text,
            offsets,
            sorted,
        }
    }

    fn name(&self, i: usize) -> &str {
        &self.text[self.offsets[i]..self.offsets[i + 1]]
    }

    fn prefix(&self, lower: &str) -> &[usize] {
        if lower.is_empty() {
            return &self.sorted;
        }
        let start = self.sorted.partition_point(|&i| self.name(i) < lower);
        let rest = &self.sorted[start..];
        &rest[..rest.partition_point(|&i| self.name(i).starts_with(lower))]
    }
}

pub fn is_program(kind: &str) -> bool {
    matches!(kind, "trigger" | "function" | "procedure")
}

impl From<Vec<TableMeta>> for DbObjects {
    fn from(objects: Vec<TableMeta>) -> Self {
        let mut tables = Vec::new();
        let mut views = Vec::new();
        let mut programs = Vec::new();
        let mut table_count = 0;
        let mut signature = std::collections::hash_map::DefaultHasher::new();
        for (i, object) in objects.iter().enumerate() {
            match object.kind.as_str() {
                "table" => {
                    table_count += 1;
                    object.name.hash(&mut signature);
                    tables.push(i);
                }
                "view" => views.push(i),
                kind if is_program(kind) => programs.push(i),
                kind if kind.starts_with("redis-db:")
                    || kind.starts_with("kafka-console:")
                    || kind.starts_with("rabbit-console:")
                    || kind.starts_with("mqtt-console")
                    || kind.starts_with("kv-console:") =>
                {
                    tables.push(i)
                }
                _ => {}
            }
        }
        Self(Arc::new(Catalog {
            names: NameIndex::new(&objects),
            objects,
            tables,
            views,
            programs,
            table_count,
            signature: signature.finish(),
            search: Mutex::default(),
        }))
    }
}

impl DbObjects {
    pub fn all(&self) -> &[TableMeta] {
        &self.0.objects
    }

    /// 含 Redis 等中间件虚拟入口，按驱动返回顺序。
    pub fn tables(&self) -> &[usize] {
        &self.0.tables
    }

    pub fn views(&self) -> &[usize] {
        &self.0.views
    }

    pub fn programs(&self) -> &[usize] {
        &self.0.programs
    }

    /// 快速打开只列出真实表。
    pub fn table_count(&self) -> usize {
        self.0.table_count
    }

    /// 签名在加载时计算，表数不变的重命名也能被发现。
    pub fn table_signature(&self) -> u64 {
        self.0.signature
    }

    pub fn prefix(&self, lower: &str) -> &[usize] {
        self.0.names.prefix(lower)
    }

    pub fn contains_name(&self, lower: &str) -> bool {
        self.0
            .names
            .sorted
            .binary_search_by(|&i| self.0.names.name(i).cmp(lower))
            .is_ok()
    }

    pub fn search(&self, lowercase: &str) -> Arc<[usize]> {
        let mut cache = self.0.search.lock().unwrap_or_else(|e| e.into_inner());
        let names = &self.0.names;
        let narrowed = if let Some((last, indices)) = &*cache {
            if last == lowercase {
                return indices.clone();
            }
            // 追加字符时只检查已有命中项。退格、替换、粘贴仍从全集查找。
            (indices.len() < self.all().len() && lowercase.starts_with(last.as_str()))
                .then_some(indices.as_ref())
        } else {
            None
        };
        let matches = |&i: &usize| names.name(i).contains(lowercase);
        let indices: Arc<[usize]> = match narrowed {
            Some(previous) => previous.iter().copied().filter(matches).collect(),
            None => (0..self.all().len()).filter(matches).collect(),
        };
        *cache = Some((lowercase.to_owned(), indices.clone()));
        indices
    }

    /// 先在后台建索引再交给 UI。大量对象的排序交给阻塞池，避免挤占网络工作线程。
    pub async fn prepare(objects: Vec<TableMeta>) -> Self {
        if objects.len() < 4096 {
            return objects.into();
        }
        tokio::task::spawn_blocking(move || Self::from(objects))
            .await
            .expect("catalog builder failed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substring_and_prefix_match_reference_after_edits() {
        let objects = [
            "ORDERS_b",
            "我的订单",
            "Orders_A",
            "x_orders",
            "orders_a",
            "İzmir",
            "Äbc",
            "订单",
            "ΣΟΣ",
            "foo",
            "bar",
        ];
        let db = DbObjects::from(
            objects
                .map(|name| TableMeta {
                    name: name.to_owned(),
                    kind: "table".into(),
                    owner: None,
                })
                .to_vec(),
        );
        for q in [
            "o",
            "or",
            "orders",
            "orders_",
            "orders_a",
            "orders_ab",
            "or",
            "r",
            "订单",
            "订单1",
            "我的",
            "äb",
            "i",
            "σος",
            "oob",
            "foo",
            "",
            "xyz",
        ] {
            let mut starts: Vec<_> = objects
                .iter()
                .enumerate()
                .filter(|(_, s)| s.to_lowercase().starts_with(q))
                .map(|(i, _)| i)
                .collect();
            starts.sort_by_key(|&i| objects[i].to_lowercase());
            assert_eq!(db.prefix(q), starts, "{q}");
            let contains: Vec<_> = objects
                .iter()
                .enumerate()
                .filter(|(_, s)| s.to_lowercase().contains(q))
                .map(|(i, _)| i)
                .collect();
            assert_eq!(db.search(q).as_ref(), contains, "{q}");
            assert_eq!(
                db.contains_name(q),
                objects.iter().any(|s| s.to_lowercase() == q)
            );
        }
    }
}
