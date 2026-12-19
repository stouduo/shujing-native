#!/bin/bash
# 数镜发版一条命令:构建 → DMG/driver → GitHub Release(tag+notes+assets)
# 用法: scripts/release.sh <tag> <notes文件>
#   例: scripts/release.sh v0.20.1 /tmp/notes.md
# notes 文件是 Release body 的 Markdown(用户视角,中文)。
# 前置:①crates/app/Cargo.toml 的 version 已 bump 且与 tag 一致(唯一定版本号处);
#      ②工作树干净、HEAD 已推到 origin/master(tag 落在当前 HEAD);
#      ③全量测试已绿。
# 坑(2026-12-19 实证):Release API 的 target_commitish 传**短 SHA**会整单被拒,
# 错误第一个字段误导性地写 "tag_name is not a valid tag"(真因是 target_commitish
# invalid,errors 数组最后一项才说真话)。本脚本固定用 `git rev-parse` 的完整 SHA,
# 不用短 SHA、不用分支名。
set -euo pipefail
cd "$(dirname "$0")/.."

TAG="${1:?用法: scripts/release.sh <tag> <notes.md>}"
NOTES="${2:?缺 notes 文件(Release body 的 Markdown)}"
[ -f "$NOTES" ] || { echo "notes 文件不存在: $NOTES"; exit 1; }
[[ "$TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "tag 形如 v0.20.1: $TAG"; exit 1; }

# ①版本号一致
VER=$(grep '^version' crates/app/Cargo.toml | sed 's/.*"\(.*\)"/\1/')
[ "$TAG" = "v$VER" ] || { echo "Cargo.toml 版本($VER)与 tag($TAG)不一致——先 bump 版本号"; exit 1; }
echo "==> 版本一致: v$VER"

# ②工作树干净 + HEAD 已推 + tag 不存在
[ -z "$(git status --porcelain)" ] || { echo "工作树有未提交改动"; exit 1; }
git fetch origin master --quiet
HEAD_SHA=$(git rev-parse HEAD)          # 完整 SHA:短 SHA 会让 Release API 误报 tag 无效
ORIGIN_HEAD=$(git rev-parse origin/master)
[ "$HEAD_SHA" = "$ORIGIN_HEAD" ] || { echo "HEAD($HEAD_SHA)未推到 origin/master($ORIGIN_HEAD)"; exit 1; }
TOKEN=$(security find-generic-password -s shujing-github-token -w)
TAGGED=$(curl -s -o /dev/null -w "%{http_code}" -H "Authorization: Bearer $TOKEN" \
    "https://api.github.com/repos/stouduo/shujing-native/releases/tags/$TAG")
[ "$TAGGED" = "404" ] || { echo "tag $TAG 已有 Release(防重复发版,想重发先删)"; exit 1; }
echo "==> HEAD 已推: ${HEAD_SHA:0:7} / tag 未占用"

REPO_API="https://api.github.com/repos/stouduo/shujing-native"
UPLOAD_API="https://uploads.github.com/repos/stouduo/shujing-native/releases"

# ③构建(三条分开:一条命令编 app 会做 feature 并集,mcp 白拿 heavy 配置)
bash build-bundle.sh
gzip -9 -c target/release/plugin-duckdb > /tmp/shujing-duckdb-driver-macos-arm64.gz
hdiutil create -volname 数镜 -srcfolder /tmp/数镜.app -ov -format UDZO \
    "/tmp/shujing-$TAG.dmg" 2>/dev/null
DMG="/tmp/shujing-$TAG.dmg"
[ -f "$DMG" ] || { echo "DMG 未生成"; exit 1; }
echo "==> 产物: $(du -m "$DMG" | cut -f1)MB dmg / $(du -m /tmp/shujing-duckdb-driver-macos-arm64.gz | cut -f1)MB driver.gz"

# ④Release API:先最小 payload 创建(tag 落在完整 SHA),再 PATCH body。
# body 不进首个 POST——中文长文混进去排查时多一个变量,分开后语义更清晰
python3 - "$TAG" "$HEAD_SHA" <<'EOF' > /tmp/shujing_min_rel.json
import json, sys
print(json.dumps({"tag_name": sys.argv[1], "target_commitish": sys.argv[2],
                  "draft": False, "prerelease": False}))
EOF
REL_ID=$(curl -s -X POST -H "Authorization: Bearer $TOKEN" -H "Accept: application/vnd.github+json" \
    "$REPO_API/releases" -d @/tmp/shujing_min_rel.json \
    | python3 -c "import json,sys; r=json.load(sys.stdin); print(r.get('id') or '')")
[ -n "$REL_ID" ] || { echo "Release 创建失败(见上方 API 输出)"; exit 1; }
echo "==> Release id: $REL_ID"

python3 - "$NOTES" <<'EOF' > /tmp/shujing_rel_notes.json
import json, sys
print(json.dumps({"body": open(sys.argv[1], encoding="utf-8").read()}, ensure_ascii=False))
EOF
curl -s -X PATCH -H "Authorization: Bearer $TOKEN" -H "Accept: application/vnd.github+json" \
    "$REPO_API/releases/$REL_ID" -d @/tmp/shujing_rel_notes.json \
    | python3 -c "import json,sys; r=json.load(sys.stdin); print('==> body:', len(r.get('body','')), 'chars')"

# ⑤两 asset(DMG octet-stream / driver gz)
curl -s -X POST -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/octet-stream" \
    --data-binary "@$DMG" "$UPLOAD_API/$REL_ID/assets?name=shujing-$TAG.dmg" \
    | python3 -c "import json,sys; r=json.load(sys.stdin); print('==> asset:', r.get('name'), r.get('state'))"
curl -s -X POST -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/gzip" \
    --data-binary @/tmp/shujing-duckdb-driver-macos-arm64.gz \
    "$UPLOAD_API/$REL_ID/assets?name=shujing-duckdb-driver-macos-arm64" \
    | python3 -c "import json,sys; r=json.load(sys.stdin); print('==> asset:', r.get('name'), r.get('state'))"

shasum -a 256 "$DMG" /tmp/shujing-duckdb-driver-macos-arm64.gz
echo "==> 发版完成: https://github.com/stouduo/shujing-native/releases/tag/$TAG"
echo "    别忘了:①CI 绿确认 ②装机(bash build-bundle.sh 产物 /tmp/数镜.app,ditto+原子改名) ③记忆更新"
