//! WebSocket / 原始 TCP 调试客户端:连接、收发、事件时间线。
//!
//! WebSocket 协议由 tokio-tungstenite 实现。正确性用两条独立路径锁住:
//! ① RFC 6455 的官方示例(握手应答、帧编码,见 tests/data/ws_vectors.json);
//! ② 测试内手写的"按 RFC 来"的对手服务器(握手用本模块的 accept_key,收发用
//!    RFC 的字节行)——不让 tungstenite 自己跟自己对拍。

use std::time::{Duration, Instant};

use base64::Engine as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

/// 协议规定的握手 GUID(RFC 6455 §1.3)
pub const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// RFC 6455 §1.3:服务端应答 = base64(SHA-1(客户端密钥 + GUID))
pub fn accept_key(client_key: &str) -> String {
    use sha1::{Digest, Sha1};
    let mut h = Sha1::new();
    h.update(client_key.as_bytes());
    h.update(WS_GUID.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(h.finalize())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointKind {
    Ws,
    Wss,
    Tcp,
}

impl EndpointKind {
    pub fn name(self) -> &'static str {
        match self {
            EndpointKind::Ws => i18n::t!("WebSocket (plain)", "WebSocket(明文)"),
            EndpointKind::Wss => "WebSocket(TLS)",
            EndpointKind::Tcp => "TCP",
        }
    }
}

/// 解析后的目标地址
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub kind: EndpointKind,
    pub host: String,
    pub port: u16,
    /// 路径与查询,仅 WebSocket 用(TCP 为空)
    pub path: String,
}

impl Endpoint {
    /// WebSocket 的规范 URL;TCP 是 host:port
    pub fn url(&self) -> String {
        match self.kind {
            EndpointKind::Tcp => format!("{}:{}", self.host, self.port),
            k => {
                let scheme = if k == EndpointKind::Wss { "wss" } else { "ws" };
                // IPv6 字面量要带方括号
                let host = if self.host.contains(':') {
                    format!("[{}]", self.host)
                } else {
                    self.host.clone()
                };
                format!("{scheme}://{host}:{port}{path}", port = self.port, path = self.path)
            }
        }
    }
}

/// 解析地址:`ws://host[:port][/path]`、`wss://…`,或 TCP 的 `host:port`
pub fn parse_endpoint(input: &str) -> Result<Endpoint, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err(i18n::t!("Address is empty", "地址为空").into());
    }
    let (kind, rest, default_port) = if let Some(r) = s.strip_prefix("ws://") {
        (EndpointKind::Ws, r, Some(80))
    } else if let Some(r) = s.strip_prefix("wss://") {
        (EndpointKind::Wss, r, Some(443))
    } else {
        (EndpointKind::Tcp, s, None)
    };
    let is_ws = default_port.is_some();
    // 路径与查询只对 WebSocket 有意义;切点落在 ASCII 字符上
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, if is_ws { "/".to_string() } else { String::new() }),
    };
    let (host, port_str): (String, Option<String>) = if let Some(r) = authority.strip_prefix('[') {
        // IPv6 字面量:[::1]:9000
        let end = r.find(']').ok_or(i18n::t!("IPv6 address is missing the closing bracket ]", "IPv6 地址缺少右括号 ]"))?;
        let after = &r[end + 1..];
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p.to_string()),
            None if after.is_empty() => None,
            None => return Err(i18n::tf!("Only :port may follow an IPv6 address, got {after:?}", "IPv6 地址后面只能是 :端口,实际 {after:?}")),
        };
        (r[..end].to_string(), port)
    } else {
        match authority.rfind(':') {
            Some(i) => (authority[..i].to_string(), Some(authority[i + 1..].to_string())),
            None => (authority.to_string(), None),
        }
    };
    if host.is_empty() {
        return Err(i18n::t!("Hostname is empty", "主机名为空").into());
    }
    if host.chars().any(|c| c.is_whitespace() || "/\\@".contains(c)) {
        return Err(i18n::tf!("Hostname contains illegal characters: {host:?}", "主机名里有非法字符:{host:?}"));
    }
    let port = match port_str {
        Some(p) => match p.parse::<u16>() {
            Ok(n) => n,
            Err(_) => return Err(i18n::tf!("Port must be an integer in 0..65535, got {p:?}", "端口应为 0..65535 的整数,实际 {p:?}")),
        },
        None => match default_port {
            Some(n) => n,
            None => return Err(i18n::t!("TCP addresses need a port, as host:port (e.g. 127.0.0.1:9000)", "TCP 地址需要端口,写成 主机:端口(如 127.0.0.1:9000)").into()),
        },
    };
    Ok(Endpoint { kind, host, port, path })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    Text,
    Binary,
    Ping,
    Pong,
    Close,
}

impl FrameKind {
    pub fn name(self) -> &'static str {
        match self {
            FrameKind::Text => i18n::t!("Text", "文本"),
            FrameKind::Binary => i18n::t!("Binary", "二进制"),
            FrameKind::Ping => "Ping",
            FrameKind::Pong => "Pong",
            FrameKind::Close => i18n::t!("Close", "关闭"),
        }
    }
}

/// 会话里发生的每一件事(时间线的一行)。时间在事件发生处打,不在界面线程打
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetEvent {
    /// 连接建立:WebSocket 是 HTTP 101 + 耗时,TCP 是 TCP 已建立 + 耗时
    Connected { summary: String },
    Frame {
        /// true=发出 false=收到
        sent: bool,
        kind: FrameKind,
        data: Vec<u8>,
        note: String,
    },
    /// 会话结束:code/reason 来自关闭帧(没有就是 None)
    Closed {
        code: Option<u16>,
        reason: String,
        detail: String,
    },
    /// 连不上 / 握手被拒 / 协议错误 / 读写失败
    Failed { message: String },
}

/// 界面发给会话的指令
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    SendText(String),
    SendBinary(Vec<u8>),
    Ping(Vec<u8>),
    Close,
}

fn io_message(io: &std::io::Error) -> String {
    match io.kind() {
        std::io::ErrorKind::ConnectionRefused => {
            i18n::t!("Connection refused: nothing is listening on the target port, or a firewall blocked it", "连接被拒绝:目标端口没有服务在监听,或防火墙拦截").to_string()
        }
        std::io::ErrorKind::TimedOut => i18n::t!("Connection timed out", "连接超时").to_string(),
        std::io::ErrorKind::NotFound => i18n::t!("Host not found (DNS resolution failed)", "找不到主机(域名解析失败)").to_string(),
        std::io::ErrorKind::PermissionDenied => i18n::t!("Connection refused by the system (insufficient permissions)", "连接被系统拒绝(权限不足)").to_string(),
        _ => i18n::tf!("Network error: {io}", "网络错误:{io}"),
    }
}

fn describe_error(e: &tokio_tungstenite::tungstenite::Error) -> String {
    use tokio_tungstenite::tungstenite::Error as E;
    match e {
        E::ConnectionClosed => i18n::t!("Connection closed", "连接已关闭").to_string(),
        E::Io(io) => io_message(io),
        E::Http(resp) => {
            let status = resp.status();
            let body = resp
                .body()
                .as_ref()
                .map(|b| String::from_utf8_lossy(b).trim().chars().take(200).collect::<String>())
                .unwrap_or_default();
            let mut msg = i18n::tf!("Handshake rejected: HTTP {} {}", "握手被拒:HTTP {} {}", status.as_u16(), status.canonical_reason().unwrap_or(""));
            if !body.is_empty() {
                msg.push_str(&format!(" · {body}"));
            }
            msg
        }
        E::Tls(t) => i18n::tf!("TLS failure: {t}", "TLS 失败:{t}"),
        E::Protocol(t) => {
            use tokio_tungstenite::tungstenite::error::ProtocolError as P;
            // 这些只可能出现在握手阶段:应答不像一个 WebSocket 服务端
            match t {
                P::SecWebSocketAcceptKeyMismatch => i18n::t!("Handshake failed: Sec-WebSocket-Accept does not match the locally computed value (the peer is not a WebSocket service, or a middlebox altered the response)", "握手失败:Sec-WebSocket-Accept 与本地算出的不一致(对端不是 WebSocket 服务,或中间设备改写了应答)").to_string(),
                P::MissingConnectionUpgradeHeader | P::MissingUpgradeWebSocketHeader => i18n::tf!("Handshake failed: the response is missing the Upgrade header ({t})", "握手失败:应答缺少 Upgrade 头({t})"),
                _ => i18n::tf!("Protocol error: {t}", "协议错误:{t}"),
            }
        }
        E::Utf8(_) => i18n::t!("Protocol error: text frame is not valid UTF-8", "协议错误:文本帧不是合法 UTF-8").to_string(),
        E::Capacity(t) => i18n::tf!("Message too large: {t}", "消息过大:{t}"),
        E::Url(t) => i18n::tf!("Invalid address: {t}", "地址无效:{t}"),
        E::HttpFormat(t) => i18n::tf!("Malformed request: {t}", "请求格式错误:{t}"),
        E::WriteBufferFull(_) => i18n::t!("Send buffer full (the peer reads too slowly)", "发送缓冲区已满(对端收得太慢)").to_string(),
        E::AttackAttempt => i18n::t!("The server deemed it an attack and disconnected (illegal masking/frame length)", "服务端判定为攻击并断开(掩码/帧长度不合规)").to_string(),
        E::AlreadyClosed => i18n::t!("Connection closed", "连接已关闭").to_string(),
    }
}

/// 会话异常结束时的归类:"没发关闭帧就断了"算已关闭(对调试工具更有用:
/// 能区分"正常关闭""对端裸断""真失败"),其余才是失败
fn abnormal_end(e: &tokio_tungstenite::tungstenite::Error) -> NetEvent {
    use tokio_tungstenite::tungstenite::Error as E;
    use tokio_tungstenite::tungstenite::error::ProtocolError as P;
    match e {
        E::ConnectionClosed => NetEvent::Closed {
            code: None,
            reason: String::new(),
            detail: i18n::t!("Connection closed", "连接已关闭").into(),
        },
        E::Protocol(P::ResetWithoutClosingHandshake) => NetEvent::Closed {
            code: None,
            reason: String::new(),
            detail: i18n::t!("Disconnected (the peer went away without sending a close frame)", "连接断开(对端没有发关闭帧就断了)").into(),
        },
        E::Io(io)
            if matches!(
                io.kind(),
                std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::NotConnected
            ) =>
        {
            NetEvent::Closed {
                code: None,
                reason: String::new(),
                detail: i18n::tf!("Disconnected ({}): the peer never sent a close frame", "连接断开({}):对端没有发关闭帧", io_message(io)),
            }
        }
        _ => NetEvent::Failed { message: describe_error(e) },
    }
}

fn build_request(
    ep: &Endpoint,
    headers: &[(String, String)],
) -> Result<tokio_tungstenite::tungstenite::handshake::client::Request, String> {
    let mut req = ep
        .url()
        .into_client_request()
        .map_err(|e| i18n::tf!("Invalid address: {e}", "地址无效:{e}"))?;
    for (k, v) in headers {
        let k = k.trim();
        if k.is_empty() {
            continue;
        }
        let name = tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(k.as_bytes())
            .map_err(|_| i18n::tf!("Illegal header name: {k:?}", "请求头名称不合法:{k:?}"))?;
        let value = HeaderValue::from_str(v.trim()).map_err(|_| i18n::tf!("Illegal value for header {k}", "请求头值不合法:{k}"))?;
        req.headers_mut().insert(name, value);
    }
    Ok(req)
}

/// 一行预览:合法 UTF-8 就按文本显示(控制字符转义),否则按十六进制。
/// 超过 `max` 个字符/字节截断并注明总长
pub fn preview(data: &[u8], max: usize) -> String {
    let note = |body: String| {
        if body_len_exceeds(data, max) {
            i18n::tf!("{body}… ({} bytes in total)", "{body}…(共 {} 字节)", data.len())
        } else {
            body
        }
    };
    match std::str::from_utf8(data) {
        Ok(s) => {
            let mut out = String::new();
            for ch in s.chars().take(max) {
                match ch {
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
                    c => out.push(c),
                }
            }
            note(out)
        }
        Err(_) => {
            let head: Vec<String> = data.iter().take(max).map(|b| format!("{b:02x}")).collect();
            note(head.join(" "))
        }
    }
}

/// 文本按字符数算是否超限(与 take(max) 同口径),二进制按字节数
fn body_len_exceeds(data: &[u8], max: usize) -> bool {
    match std::str::from_utf8(data) {
        Ok(s) => s.chars().count() > max,
        Err(_) => data.len() > max,
    }
}

/// WebSocket 会话:连接 → 循环(收指令 / 收消息)→ 关闭。指令通道被调用方丢弃
/// (关标签)时,会话自己发起关闭并退出
pub async fn run_ws(
    ep: &Endpoint,
    headers: &[(String, String)],
    timeout: Duration,
    mut cmds: mpsc::UnboundedReceiver<Command>,
    mut on_event: impl FnMut(NetEvent),
) {
    use futures_util::{SinkExt as _, StreamExt as _};
    let started = Instant::now();
    let request = match build_request(ep, headers) {
        Ok(r) => r,
        Err(e) => return on_event(NetEvent::Failed { message: e }),
    };
    let connected = tokio::time::timeout(
        timeout,
        tokio_tungstenite::connect_async_tls_with_config(request, None, false, None),
    )
    .await;
    let (mut ws, response) = match connected {
        Err(_) => {
            return on_event(NetEvent::Failed {
                message: i18n::tf!("Connection timed out (over {} s)", "连接超时(超过 {} 秒)", timeout.as_secs()),
            })
        }
        Ok(Err(e)) => return on_event(NetEvent::Failed { message: describe_error(&e) }),
        Ok(Ok(pair)) => pair,
    };
    on_event(NetEvent::Connected {
        summary: format!(
            "HTTP {} {} · {} ms",
            response.status().as_u16(),
            response.status().canonical_reason().unwrap_or(""),
            started.elapsed().as_millis()
        ),
    });
    let mut closing_by_us = false;
    loop {
        tokio::select! {
            cmd = cmds.recv() => {
                let msg = match cmd {
                    Some(Command::SendText(s)) => Some(Message::Text(s.into())),
                    Some(Command::SendBinary(b)) => Some(Message::Binary(b.into())),
                    Some(Command::Ping(p)) => Some(Message::Ping(p.into())),
                    Some(Command::Close) => {
                        // 本地发起关闭:发关闭帧后继续收,等对端确认(或直接断开)
                        closing_by_us = true;
                        Some(Message::Close(None))
                    }
                    // 调用方走了:礼貌关闭后退出
                    None => {
                        let _ = ws.send(Message::Close(None)).await;
                        return;
                    }
                };
                let msg = msg.expect("上面每个分支都给了消息");
                let (kind, data) = match &msg {
                    Message::Text(s) => (FrameKind::Text, s.as_bytes().to_vec()),
                    Message::Binary(b) => (FrameKind::Binary, b.to_vec()),
                    Message::Ping(p) => (FrameKind::Ping, p.to_vec()),
                    Message::Close(_) => (FrameKind::Close, Vec::new()),
                    _ => (FrameKind::Binary, Vec::new()),
                };
                match ws.send(msg).await {
                    Ok(()) => on_event(NetEvent::Frame {
                        sent: true,
                        kind,
                        data,
                        note: if kind == FrameKind::Close { i18n::t!("Close sent locally", "本地发起关闭").into() } else { String::new() },
                    }),
                    Err(tokio_tungstenite::tungstenite::Error::AlreadyClosed) => {
                        // 本地已发过关闭帧、正在等对端确认:界面此时不该再发,忽略
                    }
                    Err(e) => return on_event(abnormal_end(&e)),
                }
            }
            got = ws.next() => {
                match got {
                    Some(Ok(Message::Text(s))) => on_event(NetEvent::Frame {
                        sent: false,
                        kind: FrameKind::Text,
                        data: s.as_bytes().to_vec(),
                        note: String::new(),
                    }),
                    Some(Ok(Message::Binary(b))) => on_event(NetEvent::Frame {
                        sent: false,
                        kind: FrameKind::Binary,
                        data: b.to_vec(),
                        note: String::new(),
                    }),
                    Some(Ok(Message::Ping(p))) => {
                        on_event(NetEvent::Frame {
                            sent: false,
                            kind: FrameKind::Ping,
                            data: p.to_vec(),
                            note: i18n::t!("Pong replied automatically", "已自动回复 Pong").into(),
                        });
                        // tungstenite 读到 Ping 时只是把 Pong 排进发送队列:主动刷出去,
                        // 免得对端要等到我们下一次发消息才收到
                        if let Err(e) = ws.flush().await {
                            return on_event(NetEvent::Failed { message: describe_error(&e) });
                        }
                    }
                    Some(Ok(Message::Pong(p))) => on_event(NetEvent::Frame {
                        sent: false,
                        kind: FrameKind::Pong,
                        data: p.to_vec(),
                        note: String::new(),
                    }),
                    Some(Ok(Message::Close(frame))) => {
                        // tungstenite 收到关闭帧时会把关闭回应排进队列;记下对端给的码与原因,
                        // 退出前把回应刷出去
                        let (code, reason) = match &frame {
                            Some(f) => (Some(u16::from(f.code)), f.reason.as_str().to_string()),
                            None => (None, String::new()),
                        };
                        let _ = ws.flush().await;
                        return on_event(NetEvent::Closed {
                            code,
                            reason,
                            detail: if closing_by_us {
                                i18n::t!("Close sent locally; the peer acknowledged", "本地发起关闭,对端已确认").into()
                            } else {
                                i18n::t!("Close initiated by the peer", "对端发起关闭").to_string()
                            },
                        });
                    }
                    Some(Ok(Message::Frame(_))) => {}
                    Some(Err(e)) => return on_event(abnormal_end(&e)),
                    None => return on_event(NetEvent::Closed {
                        code: None,
                        reason: String::new(),
                        detail: i18n::t!("Connection ended", "连接结束").into(),
                    }),
                }
            }
        }
    }
}

/// 原始 TCP 会话:连接 → 循环(收指令 / 读套接字)→ 关闭。每次读到的字节块记成
/// 一条二进制事件;本地关闭后最多再等 3 秒对端 EOF
pub async fn run_tcp(
    ep: &Endpoint,
    timeout: Duration,
    mut cmds: mpsc::UnboundedReceiver<Command>,
    mut on_event: impl FnMut(NetEvent),
) {
    let started = Instant::now();
    let connected = tokio::time::timeout(
        timeout,
        TcpStream::connect((ep.host.as_str(), ep.port)),
    )
    .await;
    let sock = match connected {
        Err(_) => {
            return on_event(NetEvent::Failed {
                message: i18n::tf!("Connection timed out (over {} s)", "连接超时(超过 {} 秒)", timeout.as_secs()),
            })
        }
        Ok(Err(e)) => return on_event(NetEvent::Failed { message: io_message(&e) }),
        Ok(Ok(s)) => s,
    };
    on_event(NetEvent::Connected {
        summary: i18n::tf!("TCP established · {} ms", "TCP 已建立 · {} ms", started.elapsed().as_millis()),
    });
    let (mut rd, mut wr) = sock.into_split();
    let mut buf: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut closing_since: Option<Instant> = None;
    loop {
        tokio::select! {
            cmd = cmds.recv() => {
                let payload: Option<Vec<u8>> = match cmd {
                    Some(Command::SendText(s)) => Some(s.into_bytes()),
                    Some(Command::SendBinary(b)) => Some(b),
                    // TCP 没有心跳帧
                    Some(Command::Ping(_)) => None,
                    Some(Command::Close) => {
                        closing_since = Some(Instant::now());
                        if let Err(e) = wr.shutdown().await {
                            return on_event(NetEvent::Failed { message: io_message(&e) });
                        }
                        on_event(NetEvent::Frame {
                            sent: true,
                            kind: FrameKind::Close,
                            data: Vec::new(),
                            note: i18n::t!("Closed locally (FIN)", "本地关闭(FIN)").into(),
                        });
                        None
                    }
                    None => {
                        let _ = wr.shutdown().await;
                        return;
                    }
                };
                if let Some(bytes) = payload {
                    if let Err(e) = wr.write_all(&bytes).await {
                        return on_event(NetEvent::Failed { message: io_message(&e) });
                    }
                    on_event(NetEvent::Frame {
                        sent: true,
                        kind: FrameKind::Binary,
                        data: bytes,
                        note: String::new(),
                    });
                }
            }
            // 本地关闭后继续读:等对端 EOF(或下面 3 秒兜底)
            n = rd.read_buf(&mut buf) => {
                match n {
                    Ok(0) => {
                        return on_event(NetEvent::Closed {
                            code: None,
                            reason: String::new(),
                            detail: if closing_since.is_some() {
                                i18n::t!("Peer disconnected after local close (TCP EOF)", "本地关闭后对端断开(TCP EOF)").into()
                            } else {
                                i18n::t!("The peer closed the connection (TCP EOF)", "对端关闭了连接(TCP EOF)").into()
                            },
                        })
                    }
                    Ok(n) => {
                        let data: Vec<u8> = buf[..n].to_vec();
                        buf.clear();
                        on_event(NetEvent::Frame {
                            sent: false,
                            kind: FrameKind::Binary,
                            data,
                            note: String::new(),
                        });
                    }
                    Err(e) => return on_event(NetEvent::Failed { message: io_message(&e) }),
                }
            }
            _ = tokio::time::sleep_until((closing_since.unwrap_or_else(Instant::now) + Duration::from_secs(3)).into()), if closing_since.is_some() => {
                return on_event(NetEvent::Closed {
                    code: None,
                    reason: String::new(),
                    detail: i18n::t!("The peer did not disconnect within 3 s after local close; ending the session", "本地关闭后对端 3 秒内未断开,结束会话").into(),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream as StdTcp};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn v() -> Value {
        serde_json::from_str(include_str!("../tests/data/ws_vectors.json")).unwrap()
    }

    fn unhex(s: &str) -> Vec<u8> {
        assert_eq!(s.len() % 2, 0);
        s.as_bytes()
            .chunks(2)
            .map(|p| (p[0] as char).to_digit(16).unwrap() as u8 * 16 + (p[1] as char).to_digit(16).unwrap() as u8)
            .collect()
    }

    /// 向量里按名字取一条帧(RFC §5.7 的字节行)
    fn rfc_frame(name_part: &str) -> Vec<u8> {
        let v = v();
        let f = v["frames"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"].as_str().unwrap().contains(name_part))
            .unwrap_or_else(|| panic!("向量里没有 {name_part}"));
        unhex(f["frame_hex"].as_str().unwrap())
    }

    // ---------------------------------------------------------------- 纯函数

    /// RFC 6455 §1.3 的握手示例;python 独立复算的值也记在向量里
    #[test]
    fn accept_key_matches_rfc() {
        let h = &v()["handshake"];
        let key = h["client_key"].as_str().unwrap();
        let want = h["accept"].as_str().unwrap();
        assert_eq!(h["python_recomputed"].as_str().unwrap(), want, "向量里 python 复算值应与 RFC 一致");
        assert_eq!(accept_key(key), want);
        // 换个密钥结果必须变
        let other = accept_key(&format!("x{}", &key[1..]));
        assert_ne!(other, want);
        assert_eq!(accept_key(&format!("x{}", &key[1..])), other, "同一密钥结果稳定");
    }

    #[test]
    fn endpoint_parsing() {
        let ep = |s: &str| parse_endpoint(s).unwrap_or_else(|e| panic!("{s}: {e}"));
        assert_eq!(
            ep("ws://localhost"),
            Endpoint { kind: EndpointKind::Ws, host: "localhost".into(), port: 80, path: "/".into() }
        );
        assert_eq!(
            ep("  wss://echo.example.com/chat?x=1  "),
            Endpoint { kind: EndpointKind::Wss, host: "echo.example.com".into(), port: 443, path: "/chat?x=1".into() }
        );
        assert_eq!(ep("ws://127.0.0.1:8765/ws").port, 8765);
        assert_eq!(ep("ws://[::1]:9000/x"), Endpoint { kind: EndpointKind::Ws, host: "::1".into(), port: 9000, path: "/x".into() });
        assert_eq!(ep("ws://[::1]:9000/x").url(), "ws://[::1]:9000/x");
        assert_eq!(ep("wss://a.b").url(), "wss://a.b:443/");
        assert_eq!(ep("127.0.0.1:9000"), Endpoint { kind: EndpointKind::Tcp, host: "127.0.0.1".into(), port: 9000, path: String::new() });
        assert_eq!(ep("127.0.0.1:9000").url(), "127.0.0.1:9000");
        assert_eq!(ep("[::1]:9000").host, "::1");
        // 报错点明原因
        let err = |s: &str| parse_endpoint(s).unwrap_err();
        assert!(err("").contains("为空"));
        assert!(err("localhost").contains("需要端口"));
        assert!(err("127.0.0.1:99999").contains("端口"));
        assert!(err("127.0.0.1:abc").contains("端口"));
        assert!(err("ws://").contains("主机名为空"));
        assert!(err("ws://ho st").contains("非法字符"));
        assert!(err("ws://[::1:x").contains("右括号"));
        assert!(err("ws://[::1]junk").contains("端口"));
    }

    #[test]
    fn preview_text_binary_and_truncation() {
        assert_eq!(preview(b"Hello", 40), "Hello");
        assert_eq!(preview(b"a\nb\tc\x01\r", 40), "a\\nb\\tc\\u{1}\\r");
        assert_eq!(preview(b"\xff\x00", 40), "ff 00");
        assert_eq!(preview(&vec![b'a'; 100], 10), "aaaaaaaaaa…(共 100 字节)");
        assert_eq!(preview(&vec![0xff; 100], 4), "ff ff ff ff…(共 100 字节)");
        // 文本按字符截断:不会把多字节字符切坏
        assert_eq!(preview("数镜".as_bytes(), 1), "数…(共 6 字节)");
        assert_eq!(preview(b"", 10), "");
        // 恰好等于上限:不截断、不加注明(边界是 >,不是 >=)
        assert_eq!(preview(b"Hello", 5), "Hello");
        assert_eq!(preview(&[0xff, 0xfe, 0x80], 3), "ff fe 80");
        // 控制字符是合法 UTF-8:仍按文本走,只是转义显示
        assert_eq!(preview(&[0x01, 0x02, 0x03], 10), "\\u{1}\\u{2}\\u{3}");
    }

    // ---------------------------------------------------------------- 手写的 RFC 6455 对手服务器

    struct RawFrame {
        fin: bool,
        opcode: u8,
        masked: bool,
        payload: Vec<u8>,
    }

    /// 按 RFC 6455 §5.2 读一个帧(阻塞)
    fn read_frame(s: &mut StdTcp) -> std::io::Result<RawFrame> {
        let mut h = [0u8; 2];
        s.read_exact(&mut h)?;
        let (fin, opcode) = (h[0] & 0x80 != 0, h[0] & 0x0f);
        let (masked, len7) = (h[1] & 0x80 != 0, h[1] & 0x7f);
        let len: u64 = match len7 {
            0x7E => {
                let mut b = [0u8; 2];
                s.read_exact(&mut b)?;
                u16::from_be_bytes(b) as u64
            }
            0x7F => {
                let mut b = [0u8; 8];
                s.read_exact(&mut b)?;
                u64::from_be_bytes(b)
            }
            n => n as u64,
        };
        let mut mask = [0u8; 4];
        if masked {
            s.read_exact(&mut mask)?;
        }
        let mut payload = vec![0u8; len as usize];
        s.read_exact(&mut payload)?;
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        Ok(RawFrame { fin, opcode, masked, payload })
    }

    /// 按 RFC 组一个无掩码帧(服务器发出的帧不能带掩码,§5.1)
    fn server_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0x80 | opcode];
        match payload.len() {
            n if n < 126 => out.push(n as u8),
            n if n <= u16::MAX as usize => {
                out.push(0x7E);
                out.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                out.push(0x7F);
                out.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        out.extend_from_slice(payload);
        out
    }

    /// 关闭帧负载 = 2 字节状态码 + 原因(§5.5.1)
    fn close_payload(code: u16, reason: &str) -> Vec<u8> {
        let mut p = code.to_be_bytes().to_vec();
        p.extend_from_slice(reason.as_bytes());
        p
    }

    /// 服务器看到了什么(测试断言用)
    #[derive(Default)]
    struct ServerLog {
        request_line: String,
        headers: Vec<(String, String)>,
        client_text: Option<String>,
        client_pong: Option<String>,
        client_binary: Option<Vec<u8>>,
        client_close: Option<Option<(u16, String)>>,
        client_ping: Option<String>,
        error: Option<String>,
    }

    #[derive(Clone, Copy)]
    enum Script {
        /// 完整剧本:读文本 → 发 RFC 帧 → 读 Pong → 读二进制 → 发关闭帧
        Full,
        /// 握手拒绝对话
        Reject,
        /// 101 但应答密钥不对
        BadAccept,
        /// 握手后不发关闭帧直接断 TCP
        Abrupt,
        /// 握手后立刻发关闭帧
        CloseFirst,
        /// 回声:Ping 回 Pong,等到关闭帧后回关闭帧
        EchoClose,
    }

    fn header<'a>(log: &'a ServerLog, name: &str) -> Option<&'a str> {
        log.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// 起一个手写的 WebSocket 服务器,返回 ws:// 地址与它记录到的内容
    fn start_raw_server(script: Script) -> (String, Arc<Mutex<ServerLog>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(ServerLog::default()));
        let log2 = log.clone();
        std::thread::spawn(move || {
            let run = || -> Result<(), String> {
                let (mut s, _) = listener.accept().map_err(|e| e.to_string())?;
                s.set_read_timeout(Some(Duration::from_secs(8)))
                    .map_err(|e| e.to_string())?;
                s.set_write_timeout(Some(Duration::from_secs(8)))
                    .map_err(|e| e.to_string())?;
                // ---- 握手请求(§4.1):读到空行为止
                let mut req = Vec::new();
                let mut b = [0u8; 1];
                loop {
                    s.read_exact(&mut b).map_err(|e| e.to_string())?;
                    req.push(b[0]);
                    if req.ends_with(b"\r\n\r\n") {
                        break;
                    }
                    if req.len() > 65_536 {
                        return Err("握手请求过长".into());
                    }
                }
                let text = String::from_utf8_lossy(&req).into_owned();
                let mut lines = text.split("\r\n");
                {
                    let mut lg = log2.lock().unwrap();
                    lg.request_line = lines.next().unwrap_or("").to_string();
                    lg.headers = lines
                        .filter(|l| !l.is_empty())
                        .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())))
                        .collect();
                }
                if let Script::Reject = script {
                    let body = "missing token";
                    let resp = format!(
                        "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    s.write_all(resp.as_bytes()).map_err(|e| e.to_string())?;
                    return Ok(());
                }
                let key = {
                    let lg = log2.lock().unwrap();
                    header(&lg, "sec-websocket-key").unwrap_or("").to_string()
                };
                // ---- 握手应答(§4.2.2):应答密钥用被测函数(RFC 示例已锁住它)
                let accept = match script {
                    Script::BadAccept => accept_key("not-the-client-key"),
                    _ => accept_key(&key),
                };
                let resp = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\nX-Server: raw-rfc6455\r\n\r\n"
                );
                s.write_all(resp.as_bytes()).map_err(|e| e.to_string())?;
                match script {
                    Script::Abrupt => {
                        s.shutdown(Shutdown::Both).map_err(|e| e.to_string())?;
                        return Ok(());
                    }
                    Script::CloseFirst => {
                        s.write_all(&server_frame(0x8, &close_payload(1001, "Going away")))
                            .map_err(|e| e.to_string())?;
                        if let Ok(f) = read_frame(&mut s) {
                            if f.opcode == 0x8 {
                                log2.lock().unwrap().client_close = Some(decode_close(&f.payload));
                            }
                        }
                        let _ = s.shutdown(Shutdown::Both);
                        return Ok(());
                    }
                    Script::EchoClose => {
                        loop {
                            let f = read_frame(&mut s).map_err(|e| e.to_string())?;
                            match f.opcode {
                                0x9 => {
                                    log2.lock().unwrap().client_ping =
                                        Some(String::from_utf8_lossy(&f.payload).into_owned());
                                    s.write_all(&server_frame(0xA, &f.payload)).map_err(|e| e.to_string())?;
                                }
                                0x8 => {
                                    log2.lock().unwrap().client_close = Some(decode_close(&f.payload));
                                    // §7:回应关闭帧(同码)
                                    let code = decode_close(&f.payload).map(|(c, _)| c).unwrap_or(1000);
                                    s.write_all(&server_frame(0x8, &close_payload(code, "")))
                                        .map_err(|e| e.to_string())?;
                                    let _ = s.shutdown(Shutdown::Both);
                                    return Ok(());
                                }
                                _ => {}
                            }
                        }
                    }
                    Script::Full | Script::Reject | Script::BadAccept => {}
                }
                // ---- Full:先读客户端的文本帧
                let f = read_frame(&mut s).map_err(|e| e.to_string())?;
                if f.opcode != 1 {
                    return Err(format!("期望文本帧(opcode 1),实际 opcode {}", f.opcode));
                }
                if !f.masked {
                    return Err("客户端帧必须带掩码(RFC 6455 §5.3)".into());
                }
                if !f.fin {
                    return Err("单条消息的帧 FIN 应为 1(§5.2)".into());
                }
                log2.lock().unwrap().client_text = Some(String::from_utf8_lossy(&f.payload).into_owned());
                // ---- 发 RFC §5.7 的帧:单帧文本、分片文本、Ping、两种扩展长度的二进制
                s.write_all(&rfc_frame("单帧无掩码文本")).map_err(|e| e.to_string())?;
                s.write_all(&rfc_frame("分片文本·第一帧")).map_err(|e| e.to_string())?;
                s.write_all(&rfc_frame("分片文本·末帧")).map_err(|e| e.to_string())?;
                s.write_all(&rfc_frame("无掩码 Ping")).map_err(|e| e.to_string())?;
                // 自检:组出来的帧头与 RFC 的字节行一致
                let small: Vec<u8> = (0..=255u8).collect();
                assert_eq!(server_frame(0x2, &small)[..4], rfc_frame("256 字节")[..4]);
                s.write_all(&server_frame(0x2, &small)).map_err(|e| e.to_string())?;
                let big: Vec<u8> = (0..65_536u32).map(|i| (i % 251) as u8).collect();
                assert_eq!(server_frame(0x2, &big)[..10], rfc_frame("64KiB")[..10]);
                s.write_all(&server_frame(0x2, &big)).map_err(|e| e.to_string())?;
                // ---- 读 Pong(对 Ping 的回应),再读下一条数据帧(二进制)
                loop {
                    let f = read_frame(&mut s).map_err(|e| e.to_string())?;
                    if f.opcode == 0xA {
                        log2.lock().unwrap().client_pong = Some(String::from_utf8_lossy(&f.payload).into_owned());
                        break;
                    }
                }
                loop {
                    let f = read_frame(&mut s).map_err(|e| e.to_string())?;
                    if f.opcode == 0x2 {
                        log2.lock().unwrap().client_binary = Some(f.payload.clone());
                        break;
                    }
                }
                // ---- 对端发起关闭
                s.write_all(&server_frame(0x8, &close_payload(1001, "Going away")))
                    .map_err(|e| e.to_string())?;
                if let Ok(f) = read_frame(&mut s) {
                    if f.opcode == 0x8 {
                        log2.lock().unwrap().client_close = Some(decode_close(&f.payload));
                    }
                }
                let _ = s.shutdown(Shutdown::Both);
                Ok(())
            };
            if let Err(e) = run() {
                log2.lock().unwrap().error = Some(e);
            }
        });
        (format!("ws://127.0.0.1:{port}/echo?x=1"), log)
    }

    /// 关闭帧负载 → (码, 原因)
    fn decode_close(payload: &[u8]) -> Option<(u16, String)> {
        if payload.len() < 2 {
            return None;
        }
        Some((
            u16::from_be_bytes([payload[0], payload[1]]),
            String::from_utf8_lossy(&payload[2..]).into_owned(),
        ))
    }

    // ---------------------------------------------------------------- 会话驱动

    type Events = Arc<Mutex<Vec<NetEvent>>>;

    /// 起一个会话(后台任务),返回指令通道与事件收集器
    fn spawn_ws(ep: Endpoint, headers: Vec<(String, String)>) -> (mpsc::UnboundedSender<Command>, Events, tokio::task::JoinHandle<()>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let ev2 = events.clone();
        let handle = tokio::spawn(async move {
            run_ws(&ep, &headers, Duration::from_secs(5), rx, move |e| ev2.lock().unwrap().push(e)).await;
        });
        (tx, events, handle)
    }

    fn spawn_tcp(ep: Endpoint) -> (mpsc::UnboundedSender<Command>, Events, tokio::task::JoinHandle<()>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let ev2 = events.clone();
        let handle = tokio::spawn(async move {
            run_tcp(&ep, Duration::from_secs(5), rx, move |e| ev2.lock().unwrap().push(e)).await;
        });
        (tx, events, handle)
    }

    /// 等到事件序列满足条件(会话在后台跑,按真实时间等)
    async fn wait_for(events: &Events, what: &str, pred: impl Fn(&[NetEvent]) -> bool) -> Vec<NetEvent> {
        for _ in 0..800 {
            {
                let evs = events.lock().unwrap();
                if pred(&evs) {
                    return evs.clone();
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let evs = events.lock().unwrap().clone();
        panic!("等不到:{what};已有事件 {evs:?}");
    }

    fn is_connected(e: &NetEvent) -> bool {
        matches!(e, NetEvent::Connected { .. })
    }

    fn is_binary_len(e: &NetEvent, n: usize) -> bool {
        matches!(e, NetEvent::Frame { sent: false, kind: FrameKind::Binary, data, .. } if data.len() == n)
    }

    fn is_closed(e: &NetEvent) -> bool {
        matches!(e, NetEvent::Closed { .. })
    }

    fn frames(evs: &[NetEvent]) -> Vec<(bool, FrameKind, Vec<u8>)> {
        evs.iter()
            .filter_map(|e| match e {
                NetEvent::Frame { sent, kind, data, .. } => Some((*sent, *kind, data.clone())),
                _ => None,
            })
            .collect()
    }

    /// 对手是手写的 RFC 服务器:握手请求合规、发出的帧带掩码、RFC 的各种帧都能解、
    /// Ping 自动回 Pong、对端关闭时回关闭帧
    #[tokio::test]
    async fn ws_against_handwritten_rfc_server() {
        let (url, log) = start_raw_server(Script::Full);
        let ep = parse_endpoint(&url).unwrap();
        let (tx, events, handle) = spawn_ws(
            ep.clone(),
            vec![
                ("Authorization".into(), "Bearer demo-token".into()),
                ("X-Trace-Id".into(), "shot-001".into()),
            ],
        );
        let evs = wait_for(&events, "连接建立", |e| e.iter().any(is_connected)).await;
        assert!(matches!(&evs[0], NetEvent::Connected { summary } if summary.starts_with("HTTP 101 Switching Protocols")), "{:?}", evs[0]);
        // 发文本(服务器在等这一帧,之后才会发数据)
        tx.send(Command::SendText("Hello 数镜".into())).unwrap();
        wait_for(&events, "64KiB 二进制帧", |e| e.iter().any(|x| is_binary_len(x, 65_536))).await;
        // 发二进制,然后等服务器发起的关闭
        tx.send(Command::SendBinary(b"world".to_vec())).unwrap();
        let evs = wait_for(&events, "对端关闭", |e| e.iter().any(is_closed)).await;
        handle.await.unwrap();
        // 客户端看到的帧序列
        let got = frames(&evs);
        let text = |s: &str| (false, FrameKind::Text, s.as_bytes().to_vec());
        let bin = |n: usize, f: fn(usize) -> u8| {
            (false, FrameKind::Binary, (0..n).map(|i| f(i)).collect())
        };
        assert_eq!(
            got,
            vec![
                (true, FrameKind::Text, "Hello 数镜".as_bytes().to_vec()),
                text("Hello"),                             // 单帧文本
                text("Hello"),                             // 分片文本 Hel + lo 拼成一条消息
                (false, FrameKind::Ping, b"Hello".to_vec()),
                bin(256, |i| i as u8),                     // 16 位扩展长度
                bin(65_536, |i| (i % 251) as u8),          // 64 位扩展长度
                (true, FrameKind::Binary, b"world".to_vec()),
            ],
            "客户端收发的帧序列"
        );
        // 事件里的说明
        assert!(evs.iter().any(|e| matches!(e, NetEvent::Frame { kind: FrameKind::Ping, note, .. } if note == "已自动回复 Pong")));
        assert!(matches!(
            evs.last().unwrap(),
            NetEvent::Closed { code: Some(1001), reason, detail } if reason == "Going away" && detail == "对端发起关闭"
        ), "{:?}", evs.last().unwrap());
        // 服务器那边看到的:握手请求合规,帧带掩码且内容正确,Pong 与关闭回应都回了
        let lg = log.lock().unwrap();
        assert!(lg.error.is_none(), "服务器: {:?}", lg.error);
        assert_eq!(lg.request_line, "GET /echo?x=1 HTTP/1.1");
        let port = ep.port;
        assert_eq!(header(&lg, "host"), Some(format!("127.0.0.1:{port}").as_str()));
        assert_eq!(header(&lg, "upgrade"), Some("websocket"));
        assert!(header(&lg, "connection").unwrap().to_ascii_lowercase().contains("upgrade"), "{:?}", lg.headers);
        assert_eq!(header(&lg, "sec-websocket-version"), Some("13"));
        // §4.1:Sec-WebSocket-Key 是 16 字节的 Base64
        let key = header(&lg, "sec-websocket-key").unwrap();
        assert_eq!(base64::engine::general_purpose::STANDARD.decode(key).unwrap().len(), 16);
        // 自定义请求头送到了
        assert_eq!(header(&lg, "authorization"), Some("Bearer demo-token"));
        assert_eq!(header(&lg, "x-trace-id"), Some("shot-001"));
        assert_eq!(lg.client_text.as_deref(), Some("Hello 数镜"));
        assert_eq!(lg.client_pong.as_deref(), Some("Hello"), "收到 Ping 应回 Pong(负载相同)");
        assert_eq!(lg.client_binary.as_deref(), Some(b"world".as_slice()));
        // §7.1.1:客户端用关闭帧回应关闭帧,码沿用对端的
        assert_eq!(lg.client_close, Some(Some((1001, "Going away".into()))), "客户端应回关闭帧");
    }

    /// 客户端主动发起:Ping 有回应;本地关闭 → 对端确认 → 会话结束
    #[tokio::test]
    async fn ws_ping_and_local_close() {
        let (url, log) = start_raw_server(Script::EchoClose);
        let (tx, events, handle) = spawn_ws(parse_endpoint(&url).unwrap(), vec![]);
        wait_for(&events, "连接建立", |e| e.iter().any(is_connected)).await;
        tx.send(Command::Ping(b"hb".to_vec())).unwrap();
        let evs = wait_for(&events, "Pong", |e| {
            e.iter().any(|x| matches!(x, NetEvent::Frame { sent: false, kind: FrameKind::Pong, data, .. } if data == b"hb"))
        })
        .await;
        let got = frames(&evs);
        assert_eq!(got, vec![(true, FrameKind::Ping, b"hb".to_vec()), (false, FrameKind::Pong, b"hb".to_vec())]);
        tx.send(Command::Close).unwrap();
        let evs = wait_for(&events, "关闭完成", |e| e.iter().any(is_closed)).await;
        handle.await.unwrap();
        assert!(evs.iter().any(|e| matches!(e, NetEvent::Frame { sent: true, kind: FrameKind::Close, note, .. } if note == "本地发起关闭")));
        assert!(matches!(
            evs.last().unwrap(),
            NetEvent::Closed { code: Some(1000), detail, .. } if detail == "本地发起关闭,对端已确认"
        ), "{:?}", evs.last().unwrap());
        let lg = log.lock().unwrap();
        assert!(lg.error.is_none(), "{:?}", lg.error);
        assert_eq!(lg.client_ping.as_deref(), Some("hb"));
        assert!(lg.client_close.is_some(), "服务器应收到客户端的关闭帧");
    }

    /// 对端直接发关闭帧 / 不发关闭帧就断 TCP / 握手被拒 / 应答密钥不对 / 端口没人听:
    /// 每种结局都有可读的说明
    #[tokio::test]
    async fn ws_failure_modes_are_readable() {
        // 对端先发关闭帧
        let (url, log) = start_raw_server(Script::CloseFirst);
        let (tx, events, handle) = spawn_ws(parse_endpoint(&url).unwrap(), vec![]);
        let evs = wait_for(&events, "关闭", |e| e.iter().any(is_closed)).await;
        handle.await.unwrap();
        assert!(matches!(
            evs.last().unwrap(),
            NetEvent::Closed { code: Some(1001), reason, detail } if reason == "Going away" && detail == "对端发起关闭"
        ), "{:?}", evs.last().unwrap());
        assert!(log.lock().unwrap().client_close.is_some(), "客户端应回关闭帧");
        drop(tx);

        // 不发关闭帧直接断开
        let (url, _) = start_raw_server(Script::Abrupt);
        let (_tx, events, handle) = spawn_ws(parse_endpoint(&url).unwrap(), vec![]);
        let evs = wait_for(&events, "连接断开", |e| e.iter().any(is_closed)).await;
        handle.await.unwrap();
        assert!(matches!(
            evs.last().unwrap(),
            NetEvent::Closed { code: None, detail, .. } if detail.contains("没有发关闭帧")
        ), "{:?}", evs.last().unwrap());

        // 握手被拒:带上状态码与响应体
        let (url, _) = start_raw_server(Script::Reject);
        let (_tx, events, handle) = spawn_ws(parse_endpoint(&url).unwrap(), vec![]);
        let evs = wait_for(&events, "握手失败", |e| matches!(e.last(), Some(NetEvent::Failed { .. }))).await;
        handle.await.unwrap();
        let NetEvent::Failed { message } = &evs.last().unwrap() else { panic!("{:?}", evs) };
        assert!(message.contains("握手被拒:HTTP 403 Forbidden") && message.contains("missing token"), "{message}");

        // 101 但应答密钥不对
        let (url, _) = start_raw_server(Script::BadAccept);
        let (_tx, events, handle) = spawn_ws(parse_endpoint(&url).unwrap(), vec![]);
        let evs = wait_for(&events, "握手失败", |e| matches!(e.last(), Some(NetEvent::Failed { .. }))).await;
        handle.await.unwrap();
        let NetEvent::Failed { message } = &evs.last().unwrap() else { panic!("{:?}", evs) };
        assert!(message.contains("握手失败") && message.contains("Sec-WebSocket-Accept"), "{message}");

        // 端口没人听
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let (_tx, events, handle) = spawn_ws(parse_endpoint(&format!("ws://127.0.0.1:{port}/")).unwrap(), vec![]);
        let evs = wait_for(&events, "连接失败", |e| matches!(e.last(), Some(NetEvent::Failed { .. }))).await;
        handle.await.unwrap();
        let NetEvent::Failed { message } = &evs.last().unwrap() else { panic!("{:?}", evs) };
        assert!(message.contains("连接被拒绝"), "{message}");

        // 地址本身不合法(绕过解析直接构造)
        let (_tx, events, handle) = spawn_ws(
            Endpoint { kind: EndpointKind::Ws, host: "bad host".into(), port: 80, path: "/".into() },
            vec![],
        );
        let evs = wait_for(&events, "地址无效", |e| matches!(e.last(), Some(NetEvent::Failed { .. }))).await;
        handle.await.unwrap();
        let NetEvent::Failed { message } = &evs.last().unwrap() else { panic!("{:?}", evs) };
        assert!(message.contains("地址无效"), "{message}");
    }

    /// 指令通道被丢弃(界面上关了标签):会话自己礼貌关闭并退出,不留下连接
    #[tokio::test]
    async fn dropping_commands_closes_session() {
        let (url, log) = start_raw_server(Script::EchoClose);
        let (tx, events, handle) = spawn_ws(parse_endpoint(&url).unwrap(), vec![]);
        wait_for(&events, "连接建立", |e| e.iter().any(is_connected)).await;
        drop(tx);
        tokio::time::timeout(Duration::from_secs(5), handle).await.unwrap().unwrap();
        // 事件里只有"已连接"——指令方都走了,不必再报
        assert_eq!(events.lock().unwrap().len(), 1);
        // 服务器收到的是关闭帧(不是直接断线)
        for _ in 0..200 {
            if log.lock().unwrap().client_close.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let lg = log.lock().unwrap();
        assert!(lg.error.is_none(), "{:?}", lg.error);
        assert!(lg.client_close.is_some(), "关标签应以关闭帧收尾");
    }

    // ---------------------------------------------------------------- TCP

    /// 手写的 TCP 回声服务器:连上先打招呼,收到什么原样回;`quit_on` 收到就断开
    fn start_tcp_echo(quit_on: Option<&'static [u8]>) -> (Endpoint, Arc<Mutex<Vec<Vec<u8>>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
            s.write_all(b"hi from tcp\n").unwrap();
            let mut buf = [0u8; 4096];
            loop {
                let n = match s.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                seen2.lock().unwrap().push(buf[..n].to_vec());
                if s.write_all(&buf[..n]).is_err() {
                    break;
                }
                if quit_on.is_some_and(|q| &buf[..n] == q) {
                    break;
                }
            }
            let _ = s.shutdown(Shutdown::Both);
        });
        (
            Endpoint { kind: EndpointKind::Tcp, host: "127.0.0.1".into(), port, path: String::new() },
            seen,
        )
    }

    #[tokio::test]
    async fn tcp_echo_session() {
        let (ep, seen) = start_tcp_echo(Some(b"quit"));
        let (tx, events, handle) = spawn_tcp(ep.clone());
        let evs = wait_for(&events, "连接建立", |e| e.iter().any(is_connected)).await;
        assert!(matches!(&evs[0], NetEvent::Connected { summary } if summary.starts_with("TCP 已建立")), "{:?}", evs[0]);
        // 服务器先打招呼
        wait_for(&events, "打招呼", |e| e.iter().any(|x| matches!(x, NetEvent::Frame { sent: false, data, .. } if data == b"hi from tcp\n"))).await;
        // 停等:TCP 是字节流,连发几条可能被对端一次读走,回声也就合并在一个块里。
        // 发一条、等到它的回声再发下一条,帧序列才是确定的
        let step = |data: &'static [u8]| {
            move |evs: &[NetEvent]| {
                matches!(evs.last().unwrap(), NetEvent::Frame { sent: false, data: d, .. } if d.as_slice() == data)
            }
        };
        tx.send(Command::SendText("ping".into())).unwrap();
        wait_for(&events, "ping 回声", step(b"ping")).await;
        tx.send(Command::SendBinary(vec![0, 1, 2, 0xff])).unwrap();
        wait_for(&events, "二进制回声", step(&[0, 1, 2, 0xff][..])).await;
        tx.send(Command::SendText("quit".into())).unwrap();
        let evs = wait_for(&events, "对端断开", |e| e.iter().any(is_closed)).await;
        handle.await.unwrap();
        let got = frames(&evs);
        assert_eq!(
            got,
            vec![
                (false, FrameKind::Binary, b"hi from tcp\n".to_vec()),
                (true, FrameKind::Binary, b"ping".to_vec()),
                (false, FrameKind::Binary, b"ping".to_vec()),
                (true, FrameKind::Binary, vec![0, 1, 2, 0xff]),
                (false, FrameKind::Binary, vec![0, 1, 2, 0xff]),
                (true, FrameKind::Binary, b"quit".to_vec()),
                (false, FrameKind::Binary, b"quit".to_vec()),
            ]
        );
        assert!(matches!(
            evs.last().unwrap(),
            NetEvent::Closed { code: None, detail, .. } if detail == "对端关闭了连接(TCP EOF)"
        ), "{:?}", evs.last().unwrap());
        assert_eq!(*seen.lock().unwrap(), vec![b"ping".to_vec(), vec![0, 1, 2, 0xff], b"quit".to_vec()]);
    }

    /// TCP 本地关闭:发 FIN 后等对端 EOF;对端一直不断则 3 秒兜底结束
    #[tokio::test]
    async fn tcp_local_close() {
        // 对端收到 FIN 就断
        let (ep, _) = start_tcp_echo(None);
        let (tx, events, handle) = spawn_tcp(ep);
        wait_for(&events, "连接建立", |e| e.iter().any(is_connected)).await;
        tx.send(Command::Close).unwrap();
        let evs = wait_for(&events, "本地关闭完成", |e| e.iter().any(is_closed)).await;
        handle.await.unwrap();
        assert!(evs.iter().any(|e| matches!(e, NetEvent::Frame { sent: true, kind: FrameKind::Close, .. })));
        assert!(matches!(
            evs.last().unwrap(),
            NetEvent::Closed { code: None, detail, .. } if detail == "本地关闭后对端断开(TCP EOF)"
        ), "{:?}", evs.last().unwrap());
        // TCP 没有心跳帧:Ping 指令被忽略,不报错也不进时间线
        drop(tx);
    }

    /// 对端 EOF 不来:3 秒兜底
    #[tokio::test]
    async fn tcp_local_close_times_out_when_peer_hangs() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            // 真的挂住:收到客户端的 FIN 也既不读也不断,握着套接字睡到测试结束
            let (s, _) = listener.accept().unwrap();
            let _s = s;
            std::thread::sleep(Duration::from_secs(12));
        });
        let ep = Endpoint { kind: EndpointKind::Tcp, host: "127.0.0.1".into(), port, path: String::new() };
        let (tx, events, handle) = spawn_tcp(ep);
        wait_for(&events, "连接建立", |e| e.iter().any(is_connected)).await;
        tx.send(Command::Close).unwrap();
        let started = Instant::now();
        let evs = wait_for(&events, "3 秒兜底", |e| e.iter().any(is_closed)).await;
        handle.await.unwrap();
        assert!(started.elapsed() >= Duration::from_millis(2500), "不该早于 3 秒兜底结束");
        assert!(matches!(
            evs.last().unwrap(),
            NetEvent::Closed { detail, .. } if detail.contains("3 秒内未断开")
        ), "{:?}", evs.last().unwrap());
    }

    #[tokio::test]
    async fn tcp_connect_refused() {
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let (tx, events, handle) = spawn_tcp(Endpoint { kind: EndpointKind::Tcp, host: "127.0.0.1".into(), port, path: String::new() });
        let evs = wait_for(&events, "连接失败", |e| matches!(e.last(), Some(NetEvent::Failed { .. }))).await;
        handle.await.unwrap();
        let NetEvent::Failed { message } = &evs[0] else { panic!("{:?}", evs) };
        assert!(message.contains("连接被拒绝"), "{message}");
        drop(tx);
    }
}
