# lit_scan

界面文案 i18n 迁移工具。把 Rust 源文件里含中文的字符串字面量列出来(带字节位置),
按人工逐条审定的英文清单回写成 `ui_kit::t!(en, zh)` / `ui_kit::tf!(en, zh, args..)`。
为什么不用正则、每条清单字段的含义、plan.json 的格式,都写在 `src/main.rs` 文件头。

```sh
cargo build --release
L=target/release/lit_scan

$L scan  crates/app/src/foo.rs > /tmp/foo_items.json     # 1) 列清单
# 2) 逐条审定:给 /tmp/foo_plan.json 写 {"en": {"<id>": "English"}, "skip": ["<id>"]}
$L apply crates/app/src/foo.rs /tmp/foo_plan.json        # 3) 回写
$L wrap  crates/app/src/foo.rs 140                      # 4) 超长行上的 t!/tf! 参数逐行排开
```

apply 会改变文件、清单 id 随之全变:要么一次写全清单,要么每轮重新 scan。

__zcode_status=$?
if [ "$__zcode_status" -eq 0 ]; then pwd -P > '/var/folders/pv/j_2w0xpj3sn48pq79d_8n_s00000gn/T/zcode-f3a5d2a7-70bd-465a-aa62-5e2a044d802c-cwd'; fi
exit "$__zcode_status"