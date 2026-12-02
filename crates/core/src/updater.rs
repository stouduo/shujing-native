//! 自动更新检查:GitHub Releases latest 与当前版本比较(批次11 只铺了管道,
//! 检查本体此前从未落地——侧栏 ⬆ chip 永远不亮)。
//! 网络/接口失败一律静默(更新检查不该打扰使用)。

/// 查 GitHub 最新 Release;比 `current` 新时返回 (tag, 下载页 URL)
pub async fn check_latest_release(current: &str) -> Result<Option<(String, String)>, String> {
    let resp = reqwest::Client::new()
        .get("https://api.github.com/repos/stouduo/shujing-native/releases/latest")
        .header("User-Agent", "shujing-native")
        .header("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    let tag = v
        .get("tag_name")
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_string();
    let url = v
        .get("html_url")
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_string();
    if tag.is_empty() || url.is_empty() {
        return Ok(None);
    }
    Ok(version_gt(&tag, current).then_some((tag, url)))
}

/// 宽松版本比较:v 是否比 cur 新。容忍 v 前缀与预发布后缀(按发布段比较,
/// `v1.0.0-rc.1` 视同 1.0.0);逐段数字比,防 0.13.10 < 0.13.9 的字典序错判
pub fn version_gt(v: &str, cur: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.trim()
            .trim_start_matches(['v', 'V'])
            .split(['.', '-', '+'])
            .map_while(|p| p.parse::<u64>().ok())
            .collect()
    };
    let (a, b) = (parse(v), parse(cur));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

// ===== 官方插件资产(批次127):从 latest Release 找到并下载插件二进制 =====

/// 从 assets JSON 里挑出官方插件资产:名字按前缀匹配,取 (名字, 下载 URL)。
/// 纯函数便于单测;返回 None 表示该 Release 没带这个插件的资产
pub fn pick_asset(assets: &serde_json::Value, prefix: &str) -> Option<(String, u64)> {
    let arr = assets.as_array()?;
    for a in arr {
        let name = a.get("name").and_then(|x| x.as_str()).unwrap_or_default();
        if name.starts_with(prefix) {
            let id = a.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
            if id != 0 {
                return Some((name.to_string(), id));
            }
        }
    }
    None
}

/// latest Release 的 tag(去 v 前缀)——官方插件行「可更新到 vX」的版本来源
pub async fn latest_tag() -> Result<String, String> {
    let v: serde_json::Value = reqwest::Client::new()
        .get("https://api.github.com/repos/stouduo/shujing-native/releases/latest")
        .header("User-Agent", "shujing-native")
        .header("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let tag = v
        .get("tag_name")
        .and_then(|x| x.as_str())
        .map(|s| s.trim_start_matches('v').to_string())
        .unwrap_or_default();
    if tag.is_empty() {
        return Err("latest Release 没有 tag_name".into());
    }
    Ok(tag)
}

pub struct DriverDownload {
    /// Release tag(去掉 v 前缀)作为插件版本
    pub version: String,
    pub bytes: Vec<u8>,
}

/// 下载官方插件二进制:releases/latest 按资产名前缀定位,跟随 browser_download_url
/// 下载(GitHub 会 302 到对象存储,reqwest 默认跟随)。网络失败如实报错
pub async fn download_driver(asset_prefix: &str) -> Result<DriverDownload, String> {
    let cli = reqwest::Client::new();
    let v: serde_json::Value = cli
        .get("https://api.github.com/repos/stouduo/shujing-native/releases/latest")
        .header("User-Agent", "shujing-native")
        .header("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let tag = v.get("tag_name").and_then(|x| x.as_str()).unwrap_or_default().to_string();
    let (_name, asset_id) = pick_asset(v.get("assets").unwrap_or(&serde_json::Value::Null), asset_prefix)
        .ok_or_else(|| format!("latest Release 未提供资产 {asset_prefix}*(发布产物缺失?)"))?;
    // 走 API 资产端点(Accept: octet-stream 直出内容):不经 github.com 的
    // 302 跳转域,受限网络下可达性更好
    let bytes = cli
        .get(format!(
            "https://api.github.com/repos/stouduo/shujing-native/releases/assets/{asset_id}"
        ))
        .header("User-Agent", "shujing-native")
        .header("Accept", "application/octet-stream")
        .timeout(std::time::Duration::from_secs(1800))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .bytes()
        .await
        .map_err(|e| e.to_string())?
        .to_vec();
    if bytes.is_empty() {
        return Err("下载内容为空".into());
    }
    Ok(DriverDownload {
        version: tag.trim_start_matches('v').to_string(),
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_asset_matches_prefix_and_skips_others() {
        let assets = serde_json::json!([
            {"id": 1, "name": "shujing-v0.14.1.dmg"},
            {"id": 2, "name": "shujing-duckdb-driver-macos-arm64"},
            {"id": 3, "name": "shujing-duckdb-driver-windows-x64.exe"}
        ]);
        let (name, id) = pick_asset(&assets, "shujing-duckdb-driver-").unwrap();
        assert_eq!(name, "shujing-duckdb-driver-macos-arm64", "取第一个匹配(资产按平台命名)");
        assert_eq!(id, 2);
        assert!(pick_asset(&assets, "shujing-oracle-").is_none(), "无匹配资产返回 None");
        assert!(pick_asset(&serde_json::Value::Null, "shujing-duckdb-driver-").is_none());
        let no_id = serde_json::json!([{"name": "shujing-duckdb-driver-x"}]);
        assert!(pick_asset(&no_id, "shujing-duckdb-driver-").is_none(), "无 id 的资产不采用");
    }

    #[test]
    fn version_compare_numeric_and_prefix() {
        assert!(version_gt("v0.14.0", "0.13.2"));
        assert!(version_gt("0.13.10", "0.13.9"), "数字比非字典序");
        assert!(version_gt("V1.0.0", "0.99.99"));
        assert!(!version_gt("0.13.2", "0.13.2"));
        assert!(!version_gt("v0.13.1", "0.13.2"));
        assert!(!version_gt("0.13.2", "0.13.2-beta.1"), "后缀视同发布段");
        assert!(version_gt("1.0.0-rc.1", "0.99.9"), "预发布主体仍参与比较");
        assert!(!version_gt("garbage", "0.13.2"), "解析不出数字段=不更新");
    }
}
