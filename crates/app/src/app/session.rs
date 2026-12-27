//! 会话保存和按需恢复。先还原标签布局，再等待活动标签的连接就绪。
use super::*;

// ---------------------------------------------------------------- 会话持久化

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct SessionData {
    #[serde(default)]
    tabs: Vec<SessionTab>,
    #[serde(default)]
    active: usize,
    #[serde(default)]
    online: Vec<String>,
    #[serde(default)]
    expanded: HashMap<String, String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SessionTab {
    Table {
        conn: String,
        table: String,
        database: Option<String>,
        /// 冻结的前 N 个可见列(旧档缺省 0)
        #[serde(default)]
        frozen: usize,
        /// 列头拖动重排的列顺序(旧档缺省 = 自然顺序)
        #[serde(default)]
        col_order: Vec<String>,
    },
    Structure {
        conn: String,
        table: String,
        database: Option<String>,
    },
    Query {
        conn: String,
        sql: String,
        #[serde(default)]
        history: Vec<String>,
        /// 执行前的会话库(None=连接默认库)
        #[serde(default)]
        database: Option<String>,
    },
    Designer {
        conn: String,
        database: Option<String>,
        table: Option<String>,
        table_name: String,
    },
    Redis {
        conn: String,
        db: u8,
    },
    Er {
        conn: String,
        database: Option<String>,
    },
    Ddl {
        conn: String,
        database: Option<String>,
        name: String,
        #[serde(rename = "obj_kind")]
        kind: String,
    },
}

impl ShujingApp {
    /// 每帧只检查布局和在线库状态，不复制库名，也不遍历全部查询历史。
    pub(crate) fn session_signature(&self) -> (usize, usize, u64) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for (id, tree) in &self.trees {
            if tree.online {
                id.hash(&mut h);
                tree.expanded_db.hash(&mut h);
            }
        }
        (self.tabs.len(), self.active_tab, h.finish())
    }

    pub fn mark_session_dirty(&mut self) {
        self.session_dirty = true;
    }

    fn session_path(&self) -> std::path::PathBuf {
        self.config_dir.join("session.json")
    }

    pub fn save_session(&mut self) {
        // 压测(AUTOOPEN)/自截图入口不落盘:否则调试进程退出时会把用户真实会话覆盖成临时标签。
        // 判据与 restore_session 一致直接看环境变量:测试夹具会把 autoopen_done 置 true
        if self.shot.is_some() || std::env::var("SHUJING_AUTOOPEN").is_ok() {
            return;
        }
        let mut tabs = Vec::new();
        // active 必须是"保存下来的标签列表"里的下标:原样存 self.active_tab 时,
        // 排在活动标签之前的 Tool/Kafka/Rabbit 等不入会话的标签会让恢复后落到别的标签。
        let mut active_saved = 0usize;
        for (i, t) in self.tabs.iter().enumerate() {
            let before = tabs.len();
            match &t.kind {
                // 工具页不入会话(重启后从右上角工具箱重开)
                TabKind::Tool(_) => {}
                TabKind::Table(x) => tabs.push(SessionTab::Table {
                    conn: x.conn_id.clone(),
                    table: x.table.clone(),
                    database: x.database.clone(),
                    frozen: x.frozen_vis,
                    col_order: x.col_order.clone(),
                }),
                TabKind::Structure(x) => tabs.push(SessionTab::Structure {
                    conn: x.conn_id.clone(),
                    table: x.table.clone(),
                    database: x.database.clone(),
                }),
                TabKind::Query(q) => tabs.push(SessionTab::Query {
                    conn: q.conn_id.clone(),
                    sql: q.sql.clone(),
                    history: q.history.clone(),
                    database: q.database.clone(),
                }),
                TabKind::Designer(d) => tabs.push(SessionTab::Designer {
                    conn: d.conn_id.clone(),
                    database: d.database.clone(),
                    table: d.original_table.clone(),
                    table_name: d.table_name.clone(),
                }),
                TabKind::Redis(r) => tabs.push(SessionTab::Redis {
                    conn: r.conn_id.clone(),
                    db: r.db,
                }),
                TabKind::Er(e) => tabs.push(SessionTab::Er {
                    conn: e.conn_id.clone(),
                    database: e.database.clone(),
                }),
                // Kafka/Rabbit/MQTT/会话面板/工具箱不入会话(重启后重开)
                TabKind::Kafka(_) => {}
                TabKind::Rabbit(_) => {}
                TabKind::Mqtt(_) => {}
                TabKind::Kv(_) => {}
                TabKind::Session(_) => {}
                TabKind::Ddl(d) => tabs.push(SessionTab::Ddl {
                    conn: d.conn_id.clone(),
                    database: d.database.clone(),
                    name: d.name.clone(),
                    kind: d.kind.clone(),
                }),
            }
            // 活动标签本身不入会话(工具/Kafka/…):取它之前最近的一个入会话标签
            if tabs.len() > before && i <= self.active_tab {
                active_saved = tabs.len() - 1;
            }
        }
        let data = SessionData {
            tabs,
            active: active_saved,
            online: self
                .trees
                .iter()
                .filter(|(_, t)| t.online)
                .map(|(id, _)| id.clone())
                .collect(),
            // 快连接先上线时保留其他连接尚未恢复的展开库。
            expanded: self
                .pending_expanded
                .iter()
                .map(|(id, db)| (id.clone(), db.clone()))
                .chain(
                    self.trees
                        .iter()
                        .filter_map(|(id, t)| t.expanded_db.clone().map(|db| (id.clone(), db))),
                )
                .collect(),
        };
        // 临时文件和目标在同一目录。写入失败保留旧会话，下一次变更再尝试。
        let tmp = self
            .config_dir
            .join(format!("session-{}.tmp", uuid::Uuid::new_v4()));
        let save = || -> std::io::Result<()> {
            use std::io::Write;
            let mut out = std::io::BufWriter::new(std::fs::File::create_new(&tmp)?);
            serde_json::to_writer_pretty(&mut out, &data)?;
            out.flush()?;
            drop(out);
            std::fs::rename(&tmp, self.session_path())
        };
        if let Err(e) = save() {
            let _ = std::fs::remove_file(&tmp);
            self.toast_error(ui_kit::tf!(
                "Failed to save session: {e}",
                "会话保存失败：{e}"
            ));
        }
        self.session_dirty = false;
        self.last_session_save = Some(std::time::Instant::now());
    }

    /// 距上次保存超过 1 秒且有变更时落盘(update 循环调用)。
    /// 处于 1 秒节流期内尚未落盘时返回剩余等待时长,供调用方排一帧到期唤醒
    /// (去掉 1Hz 空转帧后空闲不再有帧,不排就会把这次变更拖到下次交互)
    pub fn save_session_if_due(&mut self) -> Option<std::time::Duration> {
        if !self.session_dirty {
            return None;
        }
        let throttle = std::time::Duration::from_secs(1);
        match self.last_session_save {
            Some(t) => {
                let elapsed = t.elapsed();
                if elapsed >= throttle {
                    self.save_session();
                    None
                } else {
                    Some((throttle - elapsed).max(std::time::Duration::from_millis(1)))
                }
            }
            None => {
                self.save_session();
                None
            }
        }
    }

    /// 启动时恢复会话(标签结构/在线连接/展开库);压测模式跳过
    pub fn restore_session(&mut self) -> bool {
        if std::env::var("SHUJING_AUTOOPEN").is_ok() {
            return false;
        }
        let Ok(json) = std::fs::read_to_string(self.session_path()) else {
            return false;
        };
        let Ok(data) = serde_json::from_str::<SessionData>(&json) else {
            return false;
        };
        let restored = !data.tabs.is_empty() || !data.online.is_empty();
        self.tabs.reserve(data.tabs.len());
        self.restoring_tabs.reserve(data.tabs.len());
        for st in data.tabs {
            match st {
                SessionTab::Table {
                    conn,
                    table,
                    database,
                    frozen,
                    col_order,
                } => {
                    let mut tab = TableTab::new(conn, table, database);
                    tab.frozen_vis = frozen;
                    tab.col_order = col_order;
                    let id = format!("t{}", rand_suffix());
                    self.tabs.push(Tab {
                        id: id.clone(),
                        title: tab.table.clone(),
                        kind: TabKind::Table(tab),
                    });
                    self.restoring_tabs.insert(id);
                }
                SessionTab::Structure {
                    conn,
                    table,
                    database,
                } => {
                    let id = format!("s{}", rand_suffix());
                    self.tabs.push(Tab {
                        id: id.clone(),
                        title: format!("{table} {}", ui_kit::t!("Structure", "结构")),
                        kind: TabKind::Structure(StructureTab {
                            conn_id: conn,
                            table,
                            database,
                            data: None,
                            fks: vec![],
                            loading: true,
                            error: None,
                        }),
                    });
                    self.restoring_tabs.insert(id);
                }
                SessionTab::Query {
                    conn,
                    sql,
                    history,
                    database,
                } => {
                    self.query_seq += 1;
                    let id = format!("q{}", rand_suffix());
                    // 旧会话里可能存着绑到中间件/MongoDB 连接的查询标签(当时入口没按
                    // 类型限制):还原成未选连接,SQL 文本保留——否则留着的是一个点运行
                    // 才报"无 SQL 执行面"的标签
                    let conn = if self.conn_can_query(&conn) {
                        conn
                    } else {
                        String::new()
                    };
                    self.tabs.push(Tab {
                        id: id.clone(),
                        title: format!("{} {}", ui_kit::t!("Query", "查询"), self.query_seq),
                        kind: TabKind::Query(QueryTab {
                            conn_id: conn,
                            database,
                            max_rows: crate::app::DEFAULT_QUERY_MAX_ROWS,
                            sql,
                            history,
                            results: vec![],
                            active_set: 0,
                            running: false,
                            error: None,
                            optimize: None,
                            result_table: None,
                            result_conn_id: None,
                            result_sql: None,
                            result_db: None,
                            result_pk: vec![],
                            pk_checked: false,
                            result_gen: 0,
                            result_lineage: None,
                            q_changes: Default::default(),
                            q_changes_set: 0,
                            q_editing: None,
                            q_draft: String::new(),
                            ac: None,
                            q_frozen: 0,
                            lint_cache: None,
                            col_comments: Default::default(),
                        }),
                    });
                }
                SessionTab::Designer {
                    conn,
                    database,
                    table,
                    table_name,
                } => {
                    let id = format!("d{}", rand_suffix());
                    self.tabs.push(Tab {
                        id: id.clone(),
                        title: match &table {
                            Some(t) => format!("{} {t}", ui_kit::t!("Design", "设计")),
                            None => ui_kit::t!("New Table", "新表").to_string(),
                        },
                        kind: TabKind::Designer(DesignerTab {
                            conn_id: conn,
                            database,
                            original_table: table.clone(),
                            table_name,
                            columns: if table.is_some() {
                                vec![]
                            } else {
                                vec![DesignerColumn {
                                    name: "id".into(),
                                    data_type: "INTEGER".into(),
                                    nullable: false,
                                    pk: true,
                                    auto_inc: true,
                                    ..Default::default()
                                }]
                            },
                            baseline: vec![],
                            loaded: table.is_none(),
                            loading: table.is_some(),
                            saving: false,
                            error: None,
                            info: None,
                        }),
                    });
                    if table.is_some() {
                        self.restoring_tabs.insert(id);
                    }
                }
                SessionTab::Redis { conn, db } => {
                    let id = format!("r{}", rand_suffix());
                    self.tabs.push(Tab {
                        id: id.clone(),
                        title: format!("db{db}"),
                        kind: TabKind::Redis(RedisTab {
                            stream_add_text: String::new(),
                            stream_groups: None,
                            stream_busy: false,
                            shown_cache: None,
                            keys_rev: 0,
                            conn_id: conn,
                            db,
                            pattern: "*".to_string(),
                            cursor: 0,
                            keys: vec![],
                            selected_key: None,
                            detail: None,
                            detail_loading: false,
                            detail_more_loading: false,
                            detail_gen: 0,
                            scanning: false,
                            pending_scan: None,
                            error: None,
                            key_types: HashMap::new(),
                            key_ttls: HashMap::new(),
                            sort: 0,
                            op_running: false,
                            new_key: None,
                            analyze: None,
                            rename_draft: None,
                            ttl_draft: None,
                            edit_value: None,
                            member_add: None,
                            member_set_hash: false,
                            list_edit: None,
                        }),
                    });
                    self.restoring_tabs.insert(id);
                }
                SessionTab::Er { conn, database } => {
                    let id = format!("e{}", rand_suffix());
                    self.tabs.push(Tab {
                        id: id.clone(),
                        title: ui_kit::t!("ER Diagram", "ER 图").to_string(),
                        kind: TabKind::Er(ErTab {
                            conn_id: conn,
                            database,
                            loading: true,
                            error: None,
                            tables: vec![],
                            structures: Default::default(),
                            fks: vec![],
                            zoom: 0.9,
                            pan: egui::vec2(60.0, 40.0),
                            positions: Default::default(),
                            fit_done: false,
                            fit_tries: 0,
                            last_fit_size: egui::Vec2::ZERO,
                            dragging_node: None,
                            refit: false,
                            layout_cache: None,
                        }),
                    });
                    self.restoring_tabs.insert(id);
                }
                SessionTab::Ddl {
                    conn,
                    database,
                    name,
                    kind,
                } => {
                    let id = format!("o{}", rand_suffix());
                    self.tabs.push(Tab {
                        id: id.clone(),
                        title: format!("{name} DDL"),
                        kind: TabKind::Ddl(DdlTab {
                            conn_id: conn,
                            database,
                            name,
                            kind,
                            ddl: None,
                            loading: true,
                            error: None,
                        }),
                    });
                    self.restoring_tabs.insert(id);
                }
            }
        }
        self.active_tab = data.active.min(self.tabs.len().saturating_sub(1));
        self.pending_expanded = data.expanded;
        // 首帧不把尚未连上的空树写回会话。
        self.last_session_sig = self.session_signature();
        self.last_session_save = Some(std::time::Instant::now());
        // 会话中的连接可能已经被删除。显示可诊断的状态，不让加载动画永久运行。
        let missing: std::collections::HashSet<_> = self
            .tabs
            .iter()
            .filter(|tab| self.restoring_tabs.contains(&tab.id))
            .filter_map(Tab::connection_id)
            .filter(|id| !self.conns.iter().any(|c| c.id == *id))
            .map(str::to_owned)
            .collect();
        for id in missing {
            self.restore_connection_error(
                &id,
                ui_kit::t!("Connection not found", "未找到已保存的连接"),
            );
        }
        restored
    }

    /// 仅从已经在线的连接加载活动标签。切换标签不会自动执行 SQL 编辑器内容。
    pub(crate) fn resume_active_tab(&mut self) {
        if self.restoring_tabs.is_empty() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        if !self.restoring_tabs.contains(&tab.id) {
            return;
        }
        let Some(conn) = tab.connection_id() else {
            return;
        };
        if !self.trees.get(conn).is_some_and(|t| t.online) {
            return;
        }
        let id = tab.id.clone();
        self.restoring_tabs.remove(&id);
        match &tab.kind {
            TabKind::Table(t) if t.changes.is_empty() => self.load_rows(&id),
            TabKind::Structure(_) => self.load_structure(&id),
            TabKind::Designer(_) => self.load_designer_structure(&id),
            TabKind::Redis(_) => self.redis_scan(&id, true),
            TabKind::Er(_) => self.load_er(&id),
            TabKind::Ddl(_) => self.load_ddl(&id),
            _ => {}
        }
    }

    /// 保留待加载标记，失败后用户重连可以按原规则继续恢复。
    pub(super) fn restore_connection_error(&mut self, conn: &str, error: &str) {
        for t in &mut self.tabs {
            if !self.restoring_tabs.contains(&t.id) || t.connection_id() != Some(conn) {
                continue;
            }
            let (loading, message) = match &mut t.kind {
                TabKind::Table(x) => (&mut x.loading, &mut x.error),
                TabKind::Structure(x) => (&mut x.loading, &mut x.error),
                TabKind::Designer(x) => (&mut x.loading, &mut x.error),
                TabKind::Redis(x) => (&mut x.scanning, &mut x.error),
                TabKind::Er(x) => (&mut x.loading, &mut x.error),
                TabKind::Ddl(x) => (&mut x.loading, &mut x.error),
                _ => continue,
            };
            *loading = false;
            *message = Some(error.to_owned());
        }
    }
}
