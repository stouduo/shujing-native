//! HTTP 客户端:方法/URL/请求头/请求体,后台异步发送,响应含状态/头/体/耗时。
//!
//! 这里的"正确"用真实往返定义:测试内起一个 std::net 微型 HTTP 服务器,
//! 断言客户端发出的请求行/头/体逐字节到达、响应解析正确(状态/头/体/截断),
//! 重定向与超时走真实 302 与真睡眠。请求体超过预览上限只截断显示,
//! 原始大小如实报;curl 命令按 POSIX shell 单引号转义输出。

use std::time::{Duration, Instant};

/// 一次请求:方法/URL/头/体。body 的 content_type 由 UI 按 body 模式给
/// (JSON/表单/原文),用户在头表里显式写了 Content-Type 时以用户为准
/// 从 cURL 命令行导入(批次134)。支持:方法(-X/--request,含 -XPOST 与
/// --request=POST 连写)、请求头(-H/--header,可多个)、请求体(-d/--data/
/// --data-raw/--data-ascii/--data-binary/--data-urlencode,多个用 & 连接)、
/// Basic 认证(-u/--user)、--url 与裸 URL、-L/--location(照抄到跟随重定向)、
/// -I/--head。其余开关(-s/-k/-v 等)忽略;未知开关若下一个 token 不以 - 开头
/// 且不是 URL,按“开关带值”吞掉。引号与反斜杠按 shell 词法处理
#[derive(Debug, Clone)]
pub struct CurlImport {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub follow: bool,
}

/// shell 词法切词:单引号字面;双引号内对 " \ $ ` 转义,其余反斜杠保留;
/// 反斜杠转义下一个字符
fn shell_tokens(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = cmd.chars().peekable();
    let mut started = false;
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                for c2 in chars.by_ref() {
                    if c2 == '\'' {
                        break;
                    }
                    cur.push(c2);
                }
            }
            '"' => {
                started = true;
                while let Some(c2) = chars.next() {
                    if c2 == '"' {
                        break;
                    }
                    if c2 == '\\' {
                        if let Some(c3) = chars.next() {
                            if matches!(c3, '"' | '\\' | '$' | '`') {
                                cur.push(c3);
                            } else {
                                cur.push('\\');
                                cur.push(c3);
                            }
                        }
                    } else {
                        cur.push(c2);
                    }
                }
            }
            '\\' => {
                started = true;
                if let Some(c2) = chars.next() {
                    cur.push(c2);
                }
            }
            c if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            c => {
                started = true;
                cur.push(c);
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

/// 解析 curl 命令 → 请求要素。没有 URL 时如实报错;
/// 有请求体而未显式给方法时按 curl 的行为默认 POST
pub fn parse_curl(cmd: &str) -> Result<CurlImport, String> {
    let mut vals = shell_tokens(cmd).into_iter().peekable();
    if let Some(f) = vals.peek() {
        let fl = f.trim().to_lowercase();
        if fl == "curl" || fl == "curl.exe" {
            vals.next();
        }
    }
    let mut method: Option<String> = None;
    let mut url = String::new();
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut bodies: Vec<String> = Vec::new();
    let mut follow = false;
    let mut data_seen = false;
    while let Some(tok) = vals.next() {
        let (flag, inline): (String, Option<String>) = if let Some(rest) = tok.strip_prefix("--") {
            match rest.split_once('=') {
                Some((k, v)) => (format!("--{k}"), Some(v.to_string())),
                None => (tok.clone(), None),
            }
        } else if tok.len() > 2 && tok.starts_with("-X") {
            ("-x".into(), Some(tok[2..].to_string()))
        } else {
            (tok.clone(), None)
        };
        match flag.to_lowercase().as_str() {
            "-x" | "--request" => {
                if let Some(v) = inline.or_else(|| vals.next()) {
                    method = Some(v.to_uppercase());
                }
            }
            "-h" | "--header" => {
                if let Some(v) = inline.or_else(|| vals.next()) {
                    if let Some((k, val)) = v.split_once(':') {
                        headers.push((k.trim().to_string(), val.trim().to_string()));
                    }
                }
            }
            "-d" | "--data" | "--data-raw" | "--data-ascii" | "--data-binary" | "--data-urlencode" => {
                if let Some(v) = inline.or_else(|| vals.next()) {
                    bodies.push(v);
                    data_seen = true;
                }
            }
            "-u" | "--user" => {
                if let Some(v) = inline.or_else(|| vals.next()) {
                    use base64::Engine as _;
                    let enc = base64::engine::general_purpose::STANDARD.encode(v.as_bytes());
                    headers.push(("Authorization".into(), format!("Basic {enc}")));
                }
            }
            "--url" => {
                if let Some(v) = inline.or_else(|| vals.next()) {
                    url = v;
                }
            }
            "-l" | "--location" => follow = true,
            "-i" | "--head" => method = Some("HEAD".into()),
            "-g" | "--get" => {}
            _ if tok.starts_with('-') => {
                // 未知开关:若下一个 token 不以 - 开头且不是 URL,按“开关带值”吞掉
                if let Some(n) = vals.peek() {
                    if !n.starts_with('-') && !n.contains("://") {
                        vals.next();
                    }
                }
            }
            _ => {
                if url.is_empty() {
                    url = tok;
                }
            }
        }
    }
    if url.is_empty() {
        return Err(i18n::t!("No URL found in the curl command", "cURL 里没有找到 URL").to_string());
    }
    let method = method
        .or_else(|| (data_seen || !bodies.is_empty()).then(|| "POST".to_string()))
        .unwrap_or_else(|| "GET".into());
    let body = (!bodies.is_empty()).then(|| bodies.join("&"));
    Ok(CurlImport {
        method,
        url,
        headers,
        body,
        follow,
    })
}

#[derive(Debug, Clone, Default)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<RequestBody>,
}

#[derive(Debug, Clone)]
pub struct RequestBody {
    pub content_type: String,
    pub text: String,
}

/// 一次响应:状态/原因短语/响应头/体/耗时/是否发生重定向
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// 体超过预览上限被截断(原始大小在 body_bytes)
    pub body_truncated: bool,
    pub body_bytes: usize,
    pub duration_ms: u64,
    /// 跟随重定向后的最终 URL
    pub final_url: String,
    pub redirected: bool,
}

/// 响应体预览上限(1MB):预览框不渲染几 MB 文本,超出截断
const MAX_BODY_PREVIEW: usize = 1_000_000;

/// 发送请求。异步(调用方在 tokio runtime 上跑)
pub async fn send(
    req: &HttpRequest,
    timeout: Duration,
    follow_redirects: bool,
) -> Result<HttpResponse, String> {
    let url = req.url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(i18n::t!("The URL must start with http:// or https://", "URL 需以 http:// 或 https:// 开头").into());
    }
    let method = if req.method.trim().is_empty() {
        "GET"
    } else {
        req.method.trim()
    };
    let verb = reqwest::Method::from_bytes(method.to_uppercase().as_bytes())
        .map_err(|_| i18n::tf!("Unknown method: {method}", "未知方法: {method}"))?;
    let mut builder = reqwest::Client::builder().timeout(timeout);
    // 重定向以「实际发生的跳转次数」为准:此前用 final_url != 请求 URL 判断,
    // 服务器补尾斜杠/补默认端口这类规范化也会被误报成「已重定向」
    let redirects = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    if !follow_redirects {
        builder = builder.redirect(reqwest::redirect::Policy::none());
    } else {
        let seen = redirects.clone();
        builder = builder.redirect(reqwest::redirect::Policy::custom(move |attempt| {
            // 与 reqwest 默认 Policy::limited(10) 同判据:>10 才拒,10 跳以内(含
            // 第 10 跳)放行——`>= 10` 会在第 10 跳就报 too many redirects
            if attempt.previous().len() > 10 {
                attempt.error(TooManyRedirects)
            } else {
                seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                attempt.follow()
            }
        }));
    }
    let client = builder.build().map_err(|e| e.to_string())?;
    let mut rb = client.request(verb, url);
    for (k, v) in &req.headers {
        if k.trim().is_empty() {
            continue;
        }
        rb = rb.header(k.trim(), v);
    }
    if let Some(body) = &req.body {
        // 用户没写 Content-Type 才按 body 模式补
        if !body.text.is_empty()
            && !req
                .headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        {
            rb = rb.header("Content-Type", &body.content_type);
        }
        rb = rb.body(body.text.clone());
    }
    let started = Instant::now();
    let resp = rb.send().await.map_err(readable_err)?;
    let duration_ms = started.elapsed().as_millis() as u64;
    let status = resp.status().as_u16();
    let reason = resp.status().canonical_reason().unwrap_or("").to_string();
    let final_url = resp.url().to_string();
    let redirected = redirects.load(std::sync::atomic::Ordering::Relaxed) > 0;
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string()))
        .collect();
    let bytes = resp.bytes().await.map_err(readable_err)?;
    let body_bytes = bytes.len();
    let (body, body_truncated) = if body_bytes > MAX_BODY_PREVIEW {
        (
            String::from_utf8_lossy(&bytes[..MAX_BODY_PREVIEW]).into_owned(),
            true,
        )
    } else {
        (String::from_utf8_lossy(&bytes).into_owned(), false)
    };
    Ok(HttpResponse {
        status,
        reason,
        headers,
        body,
        body_truncated,
        body_bytes,
        duration_ms,
        final_url,
        redirected,
    })
}

/// 重定向超过 10 次(与 reqwest 默认 Policy::limited(10) 的报错行为一致)
#[derive(Debug)]
struct TooManyRedirects;

impl std::fmt::Display for TooManyRedirects {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("too many redirects")
    }
}

impl std::error::Error for TooManyRedirects {}

/// reqwest 错误转人话:超时/连接失败是常见两类,点明而不是甩 error 链
fn readable_err(e: reqwest::Error) -> String {
    if e.is_timeout() {
        i18n::tf!("Request timed out (over the configured limit): {e}", "请求超时(超过设定时限): {e}")
    } else if e.is_connect() {
        i18n::tf!("Connection failed: {e}", "连接失败: {e}")
    } else {
        e.to_string()
    }
}

/// 导出为 POSIX shell 的 cURL 命令(单引号包裹,内部单引号按 '\'')
pub fn to_curl(req: &HttpRequest) -> String {
    fn shq(s: &str) -> String {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
    let method = if req.method.trim().is_empty() {
        "GET"
    } else {
        req.method.trim()
    };
    let mut out = format!("curl -X {} {}", method, shq(req.url.trim()));
    for (k, v) in &req.headers {
        if k.trim().is_empty() {
            continue;
        }
        out += &format!(" -H {}", shq(&format!("{k}: {v}")));
    }
    if let Some(body) = &req.body {
        if !body.text.is_empty() {
            // 与 send 一致:用户已写 Content-Type 头时不重复补
            let user_ct = req
                .headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
            if !user_ct {
                out += &format!(" -H {}", shq(&format!("Content-Type: {}", body.content_type)));
            }
            out += &format!(" --data-raw {}", shq(&body.text));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener};
    use std::sync::{Arc, Mutex};

    /// 测试内微型 HTTP 服务器:每个连接读一个完整请求(头+按 Content-Length 的体),
    /// 交给 handler 回响应字节,然后关连接;收到的请求原文都存进 Arc 供断言
    fn start_server(
        handler: impl Fn(&str) -> Vec<u8> + Send + 'static,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let received = Arc::new(Mutex::new(Vec::new()));
        let recv2 = received.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut s = match stream {
                    Ok(s) => s,
                    Err(_) => break,
                };
                let (req_text, leftover_closed) = match read_request(&mut s) {
                    Ok(x) => x,
                    Err(_) => break,
                };
                recv2.lock().unwrap().push(req_text.clone());
                let resp = handler(&req_text);
                let _ = s.write_all(&resp);
                let _ = s.flush();
                let _ = s.shutdown(Shutdown::Both);
                if leftover_closed {
                    break;
                }
            }
        });
        (format!("http://{addr}"), received)
    }

    /// 读到 \r\n\r\n 后按 Content-Length 把体读满;返回请求原文
    fn read_request(s: &mut std::net::TcpStream) -> std::io::Result<(String, bool)> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let head_end = loop {
            let n = s.read(&mut tmp)?;
            if n == 0 {
                return Ok((String::from_utf8_lossy(&buf).into_owned(), true));
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i;
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).to_lowercase();
        let cl: usize = head
            .split("content-length:")
            .nth(1)
            .map(|x| {
                x.lines()
                    .next()
                    .unwrap_or("0")
                    .trim()
                    .parse()
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        let want = head_end + 4 + cl;
        while buf.len() < want {
            let n = s.read(&mut tmp)?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        Ok((
            String::from_utf8_lossy(&buf[..want.min(buf.len())]).into_owned(),
            false,
        ))
    }

    fn http_resp(status: u16, reason: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
        for (k, v) in headers {
            out += &format!("{k}: {v}\r\n");
        }
        out += &format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        let mut b = out.into_bytes();
        b.extend_from_slice(body);
        b
    }

    fn req_text_has(req: &str, needle: &str) -> bool {
        req.contains(needle)
    }

    /// GET 往返:请求行/自定义头逐字节到达;响应状态/头/体解析正确
    #[tokio::test(flavor = "multi_thread")]
    async fn get_roundtrip() {
        let (base, received) = start_server(move |_| {
            http_resp(200, "OK", &[("X-Test", "1")], b"hello from test")
        });
        let req = HttpRequest {
            method: "GET".into(),
            url: format!("{base}/api?x=1"),
            headers: vec![("X-Marker".into(), "1".into())],
            body: None,
        };
        let resp = send(&req, Duration::from_secs(5), true).await.unwrap();
        let sent = received.lock().unwrap();
        assert_eq!(sent.len(), 1);
        let r0 = &sent[0];
        assert!(req_text_has(r0, "GET /api?x=1 HTTP/1.1"), "请求行: {r0}");
        assert!(req_text_has(r0, "host:"), "Host 头应有(reqwest 发小写头名): {r0}");
        // http crate 把头名规范化为小写,用户传 X-Marker 落到线上是 x-marker
        assert!(req_text_has(r0, "x-marker: 1"), "自定义头应到达: {r0}");
        drop(sent);
        assert_eq!(resp.status, 200);
        assert_eq!(resp.reason, "OK");
        assert!(resp.headers.iter().any(|(k, v)| k == "x-test" && v == "1"), "响应头: {:?}", resp.headers);
        assert_eq!(resp.body, "hello from test");
        assert!(!resp.body_truncated);
        assert_eq!(resp.body_bytes, 15);
        assert_eq!(resp.final_url, req.url, "无重定向时 final_url == 请求 URL");
        assert!(!resp.redirected);
        drop(received);
    }

    /// 正好 10 跳的重定向链应走完(与 reqwest 默认 limited(10) 同口径:第 k 次
    /// 决策时 previous().len()==k,`>10` 才拒)。此前 `>= 10` 判据在第 10 跳
    /// 的决策(len==10)就报 too many redirects,实际只放行 9 跳
    #[tokio::test(flavor = "multi_thread")]
    async fn ten_redirects_are_allowed() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let landed = std::sync::Arc::new(AtomicUsize::new(0));
        let landed_srv = landed.clone();
        let (base, _received) = start_server(move |req: &str| {
            // /r1 → /r2 → … → /r11 → 200(10 次跳转,第 k 次决策 len==k)
            let path = req.split(' ').nth(1).unwrap_or("");
            let n: usize = path.trim_start_matches("/r").parse().unwrap_or(0);
            if (1..11).contains(&n) {
                let loc = format!("/r{}", n + 1);
                http_resp(302, "Found", &[("Location", &loc)], b"")
            } else {
                landed_srv.fetch_add(1, Ordering::Relaxed);
                http_resp(200, "OK", &[], b"landed")
            }
        });
        let req = HttpRequest {
            method: "GET".into(),
            url: format!("{base}/r1"),
            headers: vec![],
            body: None,
        };
        let resp = send(&req, Duration::from_secs(5), true).await.unwrap();
        assert_eq!(resp.status, 200, "10 跳链应走完");
        assert_eq!(resp.body, "landed");
        assert!(resp.redirected);
        assert_eq!(landed.load(Ordering::Relaxed), 1);
        // 第 11 跳才拒(超过 reqwest 默认上限)
        let (base, _received) = start_server(move |req: &str| {
            let path = req.split(' ').nth(1).unwrap_or("");
            let n: usize = path.trim_start_matches("/r").parse().unwrap_or(0);
            if n < 13 {
                let loc = format!("/r{}", n + 1);
                http_resp(302, "Found", &[("Location", &loc)], b"")
            } else {
                http_resp(200, "OK", &[], b"landed")
            }
        });
        let req = HttpRequest {
            method: "GET".into(),
            url: format!("{base}/r1"),
            headers: vec![],
            body: None,
        };
        let resp = send(&req, Duration::from_secs(5), true).await;
        assert!(resp.is_err(), "11 跳应被拒(too many redirects)");
    }

    /// 服务器只把 URL 规范化(补尾斜杠)而没有跳转:不算「已重定向」。
    /// 此前 redirected = final_url != url 会在这里误报
    #[tokio::test(flavor = "multi_thread")]
    async fn url_normalization_is_not_a_redirect() {
        let (base, received) = start_server(move |_| http_resp(200, "OK", &[], b"plain"));
        let req = HttpRequest {
            method: "GET".into(),
            url: base.clone(), // 不带路径:最终 URL 会被 reqwest 规范化成 base + "/"
            headers: vec![],
            body: None,
        };
        let resp = send(&req, Duration::from_secs(5), true).await.unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.final_url, format!("{base}/"), "final_url: {}", resp.final_url);
        assert_ne!(resp.final_url, req.url, "规范化确实发生了,误报才有意义");
        assert!(!resp.redirected, "补尾斜杠不是重定向");
        assert!(resp.duration_ms < 10_000);
    }

    /// POST JSON:体原样到达,Content-Type 按体模式自动补(用户没写时)
    #[tokio::test(flavor = "multi_thread")]
    async fn post_json_roundtrip() {
        let (base, received) = start_server(move |_| http_resp(201, "Created", &[], b"{}"));
        let req = HttpRequest {
            method: "POST".into(),
            url: format!("{base}/users"),
            headers: vec![],
            body: Some(RequestBody {
                content_type: "application/json".into(),
                text: r#"{"name":"张三","n":42}"#.into(),
            }),
        };
        let resp = send(&req, Duration::from_secs(5), true).await.unwrap();
        let sent = received.lock().unwrap();
        let r0 = &sent[0];
        assert!(req_text_has(r0, "POST /users HTTP/1.1"), "请求行: {r0}");
        assert!(
            req_text_has(r0, "content-type: application/json"),
            "自动补 Content-Type(原文 Content-Type): {r0}"
        );
        assert!(req_text_has(r0, r#""name":"张三""#), "体应原样到达: {r0}");
        drop(sent);
        assert_eq!(resp.status, 201);
        assert_eq!(resp.reason, "Created");
    }

    /// 用户显式写了 Content-Type 时以用户为准,不重复补
    #[tokio::test(flavor = "multi_thread")]
    async fn user_content_type_wins() {
        let (base, received) = start_server(move |_| http_resp(200, "OK", &[], b"ok"));
        let req = HttpRequest {
            method: "POST".into(),
            url: format!("{base}/up"),
            headers: vec![("Content-Type".into(), "text/csv".into())],
            body: Some(RequestBody {
                content_type: "application/json".into(),
                text: "a,b".into(),
            }),
        };
        send(&req, Duration::from_secs(5), true).await.unwrap();
        let sent = received.lock().unwrap();
        let r0 = &sent[0];
        assert!(req_text_has(r0, "content-type: text/csv"), "{r0}");
        assert!(!req_text_has(r0, "application/json"), "不应重复补: {r0}");
    }

    /// 重定向:跟随到底(302→200,final_url 变),不跟随则原样回 302
    #[tokio::test(flavor = "multi_thread")]
    async fn redirect_follow_and_not() {
        let (base, _received) = start_server(move |req| {
            if req.starts_with("GET /a ") {
                http_resp(302, "Moved Permanently", &[("Location", "/b")], b"")
            } else {
                http_resp(200, "OK", &[], b"final landing")
            }
        });
        let make = || HttpRequest {
            method: "GET".into(),
            url: format!("{base}/a"),
            headers: vec![],
            body: None,
        };
        let resp = send(&make(), Duration::from_secs(5), true).await.unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, "final landing");
        assert!(resp.final_url.ends_with("/b"), "final_url 应是跳转后: {}", resp.final_url);
        assert!(resp.redirected);
        let resp = send(&make(), Duration::from_secs(5), false).await.unwrap();
        assert_eq!(resp.status, 302, "不跟随应停在 302");
        // reason 是按状态码查的 canonical_reason(302→Found),不是服务器短语
        assert_eq!(resp.reason, "Found");
        assert!(!resp.redirected);
    }

    /// 超时:服务器睡得比时限久,如实报超时而不是挂起
    #[tokio::test(flavor = "multi_thread")]
    async fn timeout_is_error() {
        let (base, _received) = start_server(move |_| {
            std::thread::sleep(Duration::from_millis(600));
            http_resp(200, "OK", &[], b"late")
        });
        let req = HttpRequest {
            method: "GET".into(),
            url: format!("{base}/slow"),
            headers: vec![],
            body: None,
        };
        let err = send(&req, Duration::from_millis(150), true).await.unwrap_err();
        assert!(err.contains("超时"), "应点明超时: {err}");
    }

    /// 非法 URL:可读错误点明要求,不是 reqwest 的底层报错
    #[tokio::test]
    async fn invalid_url_is_readable_error() {
        for url in ["", "  ", "htp://x", "ftp://a", "/local/path"] {
            let err = send(
                &HttpRequest { url: url.into(), ..Default::default() },
                Duration::from_secs(5),
                true,
            )
            .await
            .unwrap_err();
            assert!(err.contains("http://"), "{url}: {err}");
        }
    }

    /// cURL 导出:方法/URL/头/体齐,单引号按 shell 规则转义,无体时无 --data-raw
    #[test]
    fn parse_curl_covers_common_shapes() {
        use super::parse_curl;
        use base64::Engine as _;
        // 常规:双引号、-X、多 -H、-d
        let c = parse_curl(
            r#"curl -X 'POST' 'https://api.example.com/v1/users' -H 'Content-Type: application/json' -H "Authorization: Bearer abc" --data-raw '{"name":"张三"}'"#,
        )
        .unwrap();
        assert_eq!(c.method, "POST");
        assert_eq!(c.url, "https://api.example.com/v1/users");
        assert_eq!(c.headers.len(), 2);
        assert_eq!(c.headers[0].0, "Content-Type");
        assert_eq!(c.body.as_deref(), Some(r#"{"name":"张三"}"#));

        // 裸 URL + GET 默认;多个 -d 用 & 连接;-L 照抄跟随
        let c = parse_curl(r#"curl https://a.example.com/ping -d a=1 -d b=2 -L"#).unwrap();
        assert_eq!(c.method, "POST"); // 有 -d 未显式给方法 → POST(curl 行为)
        assert_eq!(c.body.as_deref(), Some("a=1&b=2"));
        assert!(c.follow);

        // -u 转 Basic;-XPOST 连写;--request=POST 连写;未知开关吞值
        let c = parse_curl(r#"curl -u zhang:pw --url https://x.example.com/ -XGET"#).unwrap();
        assert_eq!(c.method, "GET");
        assert_eq!(c.headers[0], ("Authorization".into(), format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("zhang:pw"))));
        let c = parse_curl(r#"curl --request=PUT https://x.example.com/ --retry 3"#).unwrap();
        assert_eq!(c.method, "PUT");
        // 无 URL 报错
        assert!(parse_curl("curl -sS").is_err());
        // 反斜杠转义(转义空格不切词)
        let c = parse_curl(r#"curl https://a.example.com/a\ b"#).unwrap();
        assert_eq!(c.url, "https://a.example.com/a b");
    }

    #[test]
    fn curl_export() {
        let req = HttpRequest {
            method: "POST".into(),
            url: "https://api.example.com/v1/u".into(),
            headers: vec![("X-Note".into(), "it's a \"test\"".into())],
            body: Some(RequestBody {
                content_type: "application/json".into(),
                text: r#"{"a":1}"#.into(),
            }),
        };
        let c = to_curl(&req);
        assert!(c.starts_with("curl -X POST 'https://api.example.com/v1/u'"), "{c}");
        assert!(c.contains(r#"-H 'X-Note: it'\''s a "test"'"#), "单引号转义: {c}");
        assert!(c.contains("-H 'Content-Type: application/json'"), "{c}");
        assert!(c.contains(r#"--data-raw '{"a":1}'"#), "{c}");
        let bare = to_curl(&HttpRequest { url: "https://a.b/".into(), ..Default::default() });
        assert_eq!(bare, "curl -X GET 'https://a.b/'");
        assert!(!bare.contains("--data-raw"), "无体不应带 --data-raw: {bare}");
    }

    /// 大响应:体按上限截断预览,原始大小如实报
    #[tokio::test(flavor = "multi_thread")]
    async fn large_body_truncated() {
        let big = vec![b'x'; MAX_BODY_PREVIEW + 500_000];
        let (base, _received) = start_server(move |_| http_resp(200, "OK", &[], &big));
        let req = HttpRequest { url: format!("{base}/big"), ..Default::default() };
        let resp = send(&req, Duration::from_secs(10), true).await.unwrap();
        assert!(resp.body_truncated);
        assert_eq!(resp.body_bytes, MAX_BODY_PREVIEW + 500_000);
        assert_eq!(resp.body.len(), MAX_BODY_PREVIEW);
        // 小响应不截断
        let (base2, _) = start_server(move |_| http_resp(200, "OK", &[], b"tiny"));
        let req = HttpRequest { url: format!("{base2}/tiny"), ..Default::default() };
        let resp = send(&req, Duration::from_secs(5), true).await.unwrap();
        assert!(!resp.body_truncated);
        assert_eq!(resp.body, "tiny");
    }
}
