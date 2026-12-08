use crate::config::*;
use crate::crypto::xor_mask_in_place;
use crate::{ldebug};
use base64::Engine;
use byteorder::{BigEndian, ByteOrder};
use rand::RngCore;
use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::ServerName;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use futures_util::{stream::FuturesUnordered, StreamExt};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

// ---------------------------------------------------------------------------
// WS opcodes — proxy/raw_websocket.py
// ---------------------------------------------------------------------------

pub const OP_CONT: u8 = 0x0;
pub const OP_TEXT: u8 = 0x1;
pub const OP_BINARY: u8 = 0x2;
pub const OP_CLOSE: u8 = 0x8;
pub const OP_PING: u8 = 0x9;
pub const OP_PONG: u8 = 0xA;

pub const MAX_MESSAGE_LEN: u64 = 16 * 1024 * 1024;
const MAX_FRAME_PAYLOAD: u64 = 16 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Direct-test trust configuration: ordinary public roots, hostname and signature checks.
// ---------------------------------------------------------------------------

use once_cell::sync::Lazy;

static TLS_CONFIG: Lazy<Arc<ClientConfig>> = Lazy::new(|| {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut cfg = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    cfg.resumption = rustls::client::Resumption::in_memory_sessions(100);
    Arc::new(cfg)
});

pub fn tls_client_config() -> Arc<ClientConfig> {
    TLS_CONFIG.clone()
}

const RELAY_HOST: &str = "aerolink-beta.kopytovdv1999.workers.dev";
static RELAY_TOKEN: Lazy<parking_lot::RwLock<String>> =
    Lazy::new(|| parking_lot::RwLock::new(String::new()));

fn valid_relay_token(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn set_relay_token(token: &str) {
    let mut slot = RELAY_TOKEN.write();
    slot.clear();
    if valid_relay_token(token) { slot.push_str(token); }
}

fn relay_path(domain: &str) -> Option<String> {
    if !telegram_ws_domain(domain) { return None; }
    Some(format!("/relay/{}", domain.split('.').next()?))
}

fn telegram_ws_domain(domain: &str) -> bool {
    let Some(name) = domain.strip_suffix(".web.telegram.org") else { return false };
    let Some(dc) = name.strip_prefix("kws") else { return false };
    let dc = dc.strip_suffix("-1").unwrap_or(dc);
    matches!(dc, "1" | "2" | "3" | "4" | "5")
}

/// Snapshot of the blocks published at https://core.telegram.org/resources/cidr.txt.
/// Never accept an override; use only a checked address from the system resolver.
fn telegram_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            match (a, b) {
                (91, 108) => matches!(c, 4..=23 | 56..=59),
                (149, 154) => matches!(c, 160..=175),
                (91, 105) => matches!(c, 192..=193),
                (185, 76) => c == 151,
                _ => false,
            }
        }
        IpAddr::V6(ip) => {
            let [a, b, c, ..] = ip.segments();
            matches!((a, b, c), (0x2001, 0x0b28, 0xf23c | 0xf23d | 0xf23f) | (0x2001, 0x067c, 0x04e8))
                || (a, b) == (0x2a0a, 0xf280)
        }
    }
}

fn is_public_relay_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a,b,_,_] = v4.octets();
            !v4.is_private() && !v4.is_loopback() && !v4.is_link_local()
                && a != 0 && a < 224 && !(a == 100 && (64..=127).contains(&b))
                && !(a == 198 && (18..=19).contains(&b))
        }
        IpAddr::V6(v6) => v6.segments()[0] & 0xe000 == 0x2000,
    }
}

fn permitted_route(dial: &str, domain: &str, path: &str, sni: Option<&str>, secure: bool) -> bool {
    secure && sni.is_none() && dial == domain && path == WS_PATH && telegram_ws_domain(domain)
}

// ---------------------------------------------------------------------------
// WsHandshakeError
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct WsHandshakeError {
    pub status_code: i32,
    pub status_line: String,
    pub headers: HashMap<String, String>,
    pub location: String,
}

impl WsHandshakeError {
    pub fn is_redirect(&self) -> bool {
        matches!(self.status_code, 301 | 302 | 303 | 307 | 308)
    }
}

#[derive(Debug)]
pub enum WsError {
    Io(std::io::Error),
    Handshake(WsHandshakeError),
    Timeout,
    Canceled,
    Other(String),
}

impl WsError {
    pub fn compact(&self) -> String {
        match self {
            WsError::Canceled => "canceled".to_string(),
            WsError::Timeout => "timeout".to_string(),
            WsError::Handshake(h) => format!("http {}", h.status_code),
            WsError::Io(e) => {
                if e.kind() == std::io::ErrorKind::TimedOut
                    || e.kind() == std::io::ErrorKind::WouldBlock
                {
                    "timeout".to_string()
                } else {
                    e.to_string()
                }
            }
            WsError::Other(s) => s.clone(),
        }
    }
    pub fn handshake_status(&self) -> Option<i32> {
        if let WsError::Handshake(h) = self {
            Some(h.status_code)
        } else {
            None
        }
    }
    pub fn handshake(&self) -> Option<&WsHandshakeError> {
        if let WsError::Handshake(h) = self {
            Some(h)
        } else {
            None
        }
    }
}

pub fn is_http_status_error(err: &WsError, code: i32) -> bool {
    err.handshake_status() == Some(code)
}

impl From<std::io::Error> for WsError {
    fn from(e: std::io::Error) -> Self {
        WsError::Io(e)
    }
}

// ---------------------------------------------------------------------------
// RawWebSocket — порт proxy/raw_websocket.py
// Поддерживает TLS (443) и plain (80, disable_secure), SNI-fronting,
// фрагментацию (CONT/TEXT/BINARY reassembly), close reasons.
// ---------------------------------------------------------------------------

enum WsReader {
    Tls(BufReader<tokio::io::ReadHalf<TlsStream<TcpStream>>>),
    Plain(BufReader<tokio::io::ReadHalf<TcpStream>>),
}

enum WsWriter {
    Tls(tokio::io::WriteHalf<TlsStream<TcpStream>>),
    Plain(tokio::io::WriteHalf<TcpStream>),
}

pub struct RawWebSocket {
    reader: tokio::sync::Mutex<WsReader>,
    writer: tokio::sync::Mutex<WsWriter>,
    frag: tokio::sync::Mutex<Vec<u8>>,
    pub closed: AtomicBool,
    pub secure: bool,
    /// Дескриптор TCP-сокета (живёт столько же, сколько сам RawWebSocket).
    /// Нужен, чтобы без чтения потока понять, не закрыл ли сервер соединение.
    raw_fd: i32,
}

impl RawWebSocket {
    /// Аналог pool._is_stale в оригинале (reader.at_eof / exception).
    /// Простаивающее соединение из пула никто не читает, поэтому раньше
    /// закрытие со стороны сервера (FIN/RST, close-фрейм) замечалось только
    /// после того, как его отдавали Telegram, — и подключение «висело».
    /// Проверяем сокет неблокирующим peek: EOF, ошибка или любые пришедшие
    /// данные (до отправки relay_init сервер молчит) — соединение негодно.
    pub fn is_stale(&self) -> bool {
        if self.is_closed() {
            return true;
        }
        if let Ok(r) = self.reader.try_lock() {
            let buffered = match &*r {
                WsReader::Tls(b) => !b.buffer().is_empty(),
                WsReader::Plain(b) => !b.buffer().is_empty(),
            };
            if buffered {
                return true;
            }
        }
        if self.raw_fd < 0 {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::fd::BorrowedFd;
            // SAFETY: fd принадлежит TcpStream внутри self и жив, пока жив self.
            let fd = unsafe { BorrowedFd::borrow_raw(self.raw_fd) };
            let sock = socket2::SockRef::from(&fd);
            let mut buf = [std::mem::MaybeUninit::<u8>::uninit(); 1];
            return match sock.peek(&mut buf) {
                Ok(_) => true, // 0 = EOF, >0 = неожиданные данные
                Err(e) => e.kind() != std::io::ErrorKind::WouldBlock,
            };
        }
        #[allow(unreachable_code)]
        false
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Совместимость: закрыт ли транспорт (аналог writer.transport.is_closing()).
    pub fn transport_closing(&self) -> bool {
        self.is_closed()
    }

    pub async fn send(&self, data: &[u8]) -> Result<(), WsError> {
        if self.is_closed() {
            return Err(WsError::Other("WebSocket closed".to_string()));
        }
        let frame = build_frame(OP_BINARY, data, true);
        self.write_frame(&frame, WS_WRITE_TIMEOUT).await
    }

    pub async fn send_batch(&self, parts: &[Vec<u8>]) -> Result<(), WsError> {
        if self.is_closed() {
            return Err(WsError::Other("WebSocket closed".to_string()));
        }
        let mut writer = self.writer.lock().await;
        for part in parts {
            let frame = build_frame(OP_BINARY, part, true);
            let res = tokio::time::timeout(WS_WRITE_TIMEOUT, write_all_match(&mut writer, &frame)).await;
            match res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    self.closed.store(true, Ordering::Relaxed);
                    return Err(WsError::Io(e));
                }
                Err(_) => {
                    self.closed.store(true, Ordering::Relaxed);
                    return Err(WsError::Timeout);
                }
            }
        }
        Ok(())
    }

    pub async fn send_ping(&self) -> Result<(), WsError> {
        if self.is_closed() {
            return Err(WsError::Other("WebSocket closed".to_string()));
        }
        let frame = build_frame(OP_PING, &[], true);
        self.write_frame(&frame, WS_CONTROL_TIMEOUT).await
    }

    async fn write_frame(&self, frame: &[u8], timeout: Duration) -> Result<(), WsError> {
        let mut writer = self.writer.lock().await;
        let res = if timeout > Duration::ZERO {
            tokio::time::timeout(timeout, write_all_match(&mut writer, frame)).await
        } else {
            Ok(write_all_match(&mut writer, frame).await)
        };
        match res {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                self.closed.store(true, Ordering::Relaxed);
                Err(WsError::Io(e))
            }
            Err(_) => {
                self.closed.store(true, Ordering::Relaxed);
                Err(WsError::Timeout)
            }
        }
    }

    // Recv с реассемблированием фрагментов (как Go/Python Recv).
    pub async fn recv(&self) -> Result<Vec<u8>, WsError> {
        loop {
            if self.is_closed() {
                return Err(WsError::Io(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "EOF",
                )));
            }
            let (opcode, payload, fin) = match self.read_frame().await {
                Ok(v) => v,
                Err(e) => {
                    self.closed.store(true, Ordering::Relaxed);
                    return Err(e);
                }
            };
            match opcode {
                OP_CLOSE => {
                    self.closed.store(true, Ordering::Relaxed);
                    let (code, reason) = parse_close(&payload);
                    ldebug!("WS OP_CLOSE from upstream: code={:?} reason={:?}", code, reason);
                    let mut close_payload = payload;
                    if close_payload.len() > 2 {
                        close_payload.truncate(2);
                    }
                    let reply = build_frame(OP_CLOSE, &close_payload, true);
                    let _ = self.write_frame(&reply, WS_CONTROL_TIMEOUT).await;
                    return Err(WsError::Io(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "EOF",
                    )));
                }
                OP_PING => {
                    let pong = build_frame(OP_PONG, &payload, true);
                    let _ = self.write_frame(&pong, WS_CONTROL_TIMEOUT).await;
                    continue;
                }
                OP_PONG => continue,
                OP_CONT | OP_TEXT | OP_BINARY => {
                    let mut frag = self.frag.lock().await;
                    if fin && frag.is_empty() {
                        return Ok(payload);
                    }
                    if frag.len() + payload.len() > MAX_MESSAGE_LEN as usize {
                        frag.clear();
                        return Err(WsError::Other(format!(
                            "WS message too large: {} bytes",
                            frag.len() + payload.len()
                        )));
                    }
                    frag.extend_from_slice(&payload);
                    if !fin {
                        continue;
                    }
                    let msg = std::mem::take(&mut *frag);
                    return Ok(msg);
                }
                _ => continue,
            }
        }
    }

    pub async fn close(&self) {
        // Оригинал (#1517): close-фрейм — только если ещё не закрыто, но
        // транспорт закрываем всегда. Раньше соединение, помеченное закрытым
        // после ошибки чтения/записи, так и оставалось открытым.
        if !self.closed.swap(true, Ordering::Relaxed) {
            let frame = build_frame(OP_CLOSE, &[], true);
            let _ = self.write_frame(&frame, WS_CONTROL_TIMEOUT).await;
        }
        let mut writer = self.writer.lock().await;
        let _ = tokio::time::timeout(WS_CONTROL_TIMEOUT, shutdown_match(&mut writer)).await;
    }

    // recv с дедлайном чтения (для bridge).
    // ВАЖНО: таймаут оборачивает только чтение ОДНОГО фрейма целиком под
    // удержанием lock, чтобы НЕ дропать future посреди read_exact (иначе
    // теряются уже прочитанные байты BufReader → рассинхрон потока).
    pub async fn recv_with_timeout(&self, dur: Duration) -> Result<Vec<u8>, WsError> {
        loop {
            if self.is_closed() {
                return Err(WsError::Io(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "EOF",
                )));
            }
            let frame = {
                let mut reader = self.reader.lock().await;
                match tokio::time::timeout(dur, read_frame_match(&mut reader)).await {
                    Ok(Ok(v)) => v,
                    Ok(Err(e)) => {
                        self.closed.store(true, Ordering::Relaxed);
                        return Err(e);
                    }
                    Err(_) => return Err(WsError::Timeout),
                }
            };
            let (opcode, payload, fin) = frame;
            match opcode {
                OP_CLOSE => {
                    self.closed.store(true, Ordering::Relaxed);
                    let mut close_payload = payload;
                    if close_payload.len() > 2 {
                        close_payload.truncate(2);
                    }
                    let reply = build_frame(OP_CLOSE, &close_payload, true);
                    let _ = self.write_frame(&reply, WS_CONTROL_TIMEOUT).await;
                    return Err(WsError::Io(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "EOF",
                    )));
                }
                OP_PING => {
                    let pong = build_frame(OP_PONG, &payload, true);
                    let _ = self.write_frame(&pong, WS_CONTROL_TIMEOUT).await;
                    continue;
                }
                OP_PONG => continue,
                OP_CONT | OP_TEXT | OP_BINARY => {
                    let mut frag = self.frag.lock().await;
                    if fin && frag.is_empty() {
                        return Ok(payload);
                    }
                    if frag.len() + payload.len() > MAX_MESSAGE_LEN as usize {
                        frag.clear();
                        return Err(WsError::Other("WS message too large".to_string()));
                    }
                    frag.extend_from_slice(&payload);
                    if !fin {
                        continue;
                    }
                    let msg = std::mem::take(&mut *frag);
                    return Ok(msg);
                }
                _ => continue,
            }
        }
    }

    async fn read_frame(&self) -> Result<(u8, Vec<u8>, bool), WsError> {
        let mut reader = self.reader.lock().await;
        read_frame_match(&mut reader).await
    }
}

async fn write_all_match(writer: &mut WsWriter, frame: &[u8]) -> std::io::Result<()> {
    match writer {
        WsWriter::Tls(w) => w.write_all(frame).await,
        WsWriter::Plain(w) => w.write_all(frame).await,
    }
}

async fn shutdown_match(writer: &mut WsWriter) -> std::io::Result<()> {
    match writer {
        WsWriter::Tls(w) => w.shutdown().await,
        WsWriter::Plain(w) => w.shutdown().await,
    }
}

async fn read_frame_match(reader: &mut WsReader) -> Result<(u8, Vec<u8>, bool), WsError> {
    match reader {
        WsReader::Tls(r) => read_frame_generic(r).await,
        WsReader::Plain(r) => read_frame_generic(r).await,
    }
}

// Чтение одного фрейма (generic над TLS/plain reader).
async fn read_frame_generic<R>(reader: &mut BufReader<R>) -> Result<(u8, Vec<u8>, bool), WsError>
where
    R: AsyncReadExt + Unpin,
{
    let mut hdr = [0u8; 2];
    reader.read_exact(&mut hdr).await?;

    let fin = (hdr[0] & 0x80) != 0;
    let opcode = hdr[0] & 0x0F;
    let mut length = (hdr[1] & 0x7F) as u64;

    if length == 126 {
        let mut buf = [0u8; 2];
        reader.read_exact(&mut buf).await?;
        length = BigEndian::read_u16(&buf) as u64;
    } else if length == 127 {
        let mut buf = [0u8; 8];
        reader.read_exact(&mut buf).await?;
        length = BigEndian::read_u64(&buf);
    }

    let has_mask = (hdr[1] & 0x80) != 0;
    let mut mask_key = [0u8; 4];
    if has_mask {
        reader.read_exact(&mut mask_key).await?;
    }

    if length > MAX_FRAME_PAYLOAD {
        return Err(WsError::Other(format!("frame too large: {} bytes", length)));
    }
    let mut payload = vec![0u8; length as usize];
    if length > 0 {
        reader.read_exact(&mut payload).await?;
    }
    if has_mask {
        xor_mask_in_place(&mut payload, &mask_key);
    }
    Ok((opcode, payload, fin))
}

fn parse_close(payload: &[u8]) -> (Option<u16>, String) {
    if payload.len() < 2 {
        return (None, String::new());
    }
    let code = BigEndian::read_u16(&payload[..2]);
    let text = String::from_utf8_lossy(&payload[2..]).to_string();
    let name = match code {
        1000 => "normal",
        1001 => "going_away",
        1002 => "protocol_error",
        1003 => "unsupported_data",
        1006 => "abnormal",
        1007 => "bad_data",
        1008 => "policy_violation",
        1009 => "too_big",
        1010 => "missing_extension",
        1011 => "internal_error",
        _ => "",
    };
    if name.is_empty() {
        (Some(code), text)
    } else if text.is_empty() {
        (Some(code), name.to_string())
    } else {
        (Some(code), format!("{} ({})", text, name))
    }
}

// ---------------------------------------------------------------------------
// Frame builder (mask=true всегда для клиента)
// ---------------------------------------------------------------------------

pub fn build_frame(opcode: u8, data: &[u8], mask: bool) -> Vec<u8> {
    let length = data.len();
    let fb = 0x80 | opcode;

    let mut header_size = 2;
    if mask {
        header_size += 4;
    }
    if length >= 126 && length < 65536 {
        header_size += 2;
    } else if length >= 65536 {
        header_size += 8;
    }

    let total_size = header_size + length;
    let mut result = vec![0u8; total_size];

    let mut pos = 0;
    result[pos] = fb;
    pos += 1;

    let mut mask_key = [0u8; 4];
    if mask {
        rand::thread_rng().fill_bytes(&mut mask_key);
    }

    if length < 126 {
        let mut lb = length as u8;
        if mask {
            lb |= 0x80;
        }
        result[pos] = lb;
        pos += 1;
    } else if length < 65536 {
        let mut lb = 126u8;
        if mask {
            lb |= 0x80;
        }
        result[pos] = lb;
        pos += 1;
        BigEndian::write_u16(&mut result[pos..], length as u16);
        pos += 2;
    } else {
        let mut lb = 127u8;
        if mask {
            lb |= 0x80;
        }
        result[pos] = lb;
        pos += 1;
        BigEndian::write_u64(&mut result[pos..], length as u64);
        pos += 8;
    }

    if mask {
        result[pos..pos + 4].copy_from_slice(&mask_key);
        pos += 4;
        result[pos..pos + length].copy_from_slice(data);
        xor_mask_in_place(&mut result[pos..pos + length], &mask_key);
    } else {
        result[pos..pos + length].copy_from_slice(data);
    }
    result
}

// ---------------------------------------------------------------------------
// Connection helpers — порт RawWebSocket.connect(host, domain, timeout,
// path, sni, secure) из proxy/raw_websocket.py
// ---------------------------------------------------------------------------

fn set_sock_opts(stream: &TcpStream) {
    if TCP_NODELAY {
        let _ = stream.set_nodelay(true);
    }
    // TCP keepalive. Было 30с: каждый простаивающий сокет будил радиомодуль
    // каждые полминуты — заметный расход батареи. Мёртвые соединения теперь
    // ловят is_stale() и ping моста, так что хватает 120с.
    let sock = socket2::SockRef::from(stream);
    let ka = socket2::TcpKeepalive::new().with_time(TCP_KEEPALIVE_IDLE);
    let _ = sock.set_tcp_keepalive(&ka);
    // proxy/raw_websocket.py::set_sock_opts — buffer_size из конфига.
    let buf = BUFFER_SIZE.load(std::sync::atomic::Ordering::Relaxed);
    if buf > 0 {
        let b = buf as usize;
        let _ = sock.set_recv_buffer_size(b);
        let _ = sock.set_send_buffer_size(b);
    }
}

pub fn ws_connect_timeout(timeout: f64) -> Duration {
    if timeout <= 0.0 {
        Duration::from_secs(5)
    } else {
        Duration::from_secs_f64(timeout)
    }
}

pub fn ws_handshake_timeout(total: Duration) -> Duration {
    if total <= Duration::ZERO {
        Duration::from_secs(3)
    } else if total > Duration::from_secs(3) {
        Duration::from_secs(3)
    } else {
        total
    }
}

// Типизированный handshake: возвращает готовый RawWebSocket без type-erasure.
async fn handshake_tls(
    read_half: tokio::io::ReadHalf<TlsStream<TcpStream>>,
    mut write_half: tokio::io::WriteHalf<TlsStream<TcpStream>>,
    domain: &str,
    path: &str,
    timeout: Duration,
    token: &str,
) -> Result<RawWebSocket, WsError> {
    let mut ws_key_bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut ws_key_bytes);
    let ws_key = base64::engine::general_purpose::STANDARD.encode(ws_key_bytes);
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: binary\r\nAuthorization: Bearer {}\r\n\r\n",
        path, domain, ws_key, token
    );
    match tokio::time::timeout(timeout, write_half.write_all(req.as_bytes())).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(WsError::Io(e)),
        Err(_) => return Err(WsError::Timeout),
    }
    let mut bufreader = BufReader::with_capacity(4096, read_half);
    let (status_code, first_line, headers) =
        read_http_response(&mut bufreader, timeout).await?;
    if status_code == 101 {
        return Ok(RawWebSocket {
            reader: tokio::sync::Mutex::new(WsReader::Tls(bufreader)),
            writer: tokio::sync::Mutex::new(WsWriter::Tls(write_half)),
            frag: tokio::sync::Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
            secure: true,
            raw_fd: -1,
        });
    }
    let location = headers.get("location").cloned().unwrap_or_default();
    Err(WsError::Handshake(WsHandshakeError {
        status_code,
        status_line: first_line,
        headers,
        location,
    }))
}

async fn handshake_plain(
    read_half: tokio::io::ReadHalf<TcpStream>,
    mut write_half: tokio::io::WriteHalf<TcpStream>,
    domain: &str,
    path: &str,
    timeout: Duration,
) -> Result<RawWebSocket, WsError> {
    let mut ws_key_bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut ws_key_bytes);
    let ws_key = base64::engine::general_purpose::STANDARD.encode(ws_key_bytes);
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: binary\r\n\r\n",
        path, domain, ws_key
    );
    match tokio::time::timeout(timeout, write_half.write_all(req.as_bytes())).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(WsError::Io(e)),
        Err(_) => return Err(WsError::Timeout),
    }
    let mut bufreader = BufReader::with_capacity(4096, read_half);
    let (status_code, first_line, headers) =
        read_http_response(&mut bufreader, timeout).await?;
    if status_code == 101 {
        return Ok(RawWebSocket {
            reader: tokio::sync::Mutex::new(WsReader::Plain(bufreader)),
            writer: tokio::sync::Mutex::new(WsWriter::Plain(write_half)),
            frag: tokio::sync::Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
            secure: false,
            raw_fd: -1,
        });
    }
    let location = headers.get("location").cloned().unwrap_or_default();
    Err(WsError::Handshake(WsHandshakeError {
        status_code,
        status_line: first_line,
        headers,
        location,
    }))
}

async fn read_http_response<R: AsyncReadExt + Unpin>(
    bufreader: &mut BufReader<R>,
    timeout: Duration,
) -> Result<(i32, String, HashMap<String, String>), WsError> {
    let mut response_lines: Vec<String> = Vec::new();
    let read_result = tokio::time::timeout(timeout, async {
        loop {
            let line = read_line(bufreader).await?;
            let line = line.trim_end_matches(['\r', '\n']).to_string();
            if line.is_empty() {
                break;
            }
            response_lines.push(line);
            if response_lines.len() > 100 {
                return Err(WsError::Other("too many HTTP headers".to_string()));
            }
        }
        Ok::<(), WsError>(())
    })
    .await;
    match read_result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err(WsError::Timeout),
    }
    if response_lines.is_empty() {
        return Err(WsError::Handshake(WsHandshakeError {
            status_code: 0,
            status_line: "empty response".to_string(),
            headers: HashMap::new(),
            location: String::new(),
        }));
    }
    let first_line = response_lines[0].clone();
    let parts: Vec<&str> = first_line.splitn(3, ' ').collect();
    let mut status_code = 0;
    if parts.len() >= 2 {
        status_code = parts[1].parse::<i32>().unwrap_or(0);
    }
    let mut headers = HashMap::new();
    for hl in &response_lines[1..] {
        if let Some(idx) = hl.find(':') {
            headers.insert(
                hl[..idx].trim().to_lowercase(),
                hl[idx + 1..].trim().to_string(),
            );
        }
    }
    Ok((status_code, first_line, headers))
}

async fn read_line<R: AsyncReadExt + Unpin>(reader: &mut R) -> Result<String, WsError> {
    let mut buf = Vec::with_capacity(128);
    let mut byte = [0u8; 1];
    loop {
        let n = reader.read(&mut byte).await?;
        if n == 0 {
            return Err(WsError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "EOF",
            )));
        }
        buf.push(byte[0]);
        if byte[0] == b'\n' {
            break;
        }
        if buf.len() > 16384 {
            return Err(WsError::Other("header line too long".to_string()));
        }
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
}

// wsConnectOnce — заголовки 1-в-1 как в Python raw_websocket.py (без User-Agent).
pub async fn ws_connect_once(
    dial_addr: &str,
    domain: &str,
    path: &str,
    timeout: Duration,
) -> Result<RawWebSocket, WsError> {
    ws_connect_once_full(dial_addr, domain, path, timeout, None, true).await
}

const DIAG_PREFIX: &str = "AERO-DIAG";
const CF_DIAL_DELAY: Duration = Duration::from_millis(250);
static NETWORK_KIND: AtomicU8 = AtomicU8::new(0);

pub fn set_network_kind(kind: u8) {
    NETWORK_KIND.store(kind.min(4), Ordering::Relaxed);
}

fn network_label(kind: u8) -> &'static str {
    match kind { 1 => "Wi-Fi", 2 => "mobile", 3 => "VPN", 4 => "other", _ => "unknown" }
}

fn interleave_relay_addrs(addrs: impl IntoIterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    let (mut v4, mut v6) = (Vec::new(), Vec::new());
    let mut first_is_v6 = None;
    for addr in addrs {
        first_is_v6.get_or_insert(addr.is_ipv6());
        let target = if addr.is_ipv6() { &mut v6 } else { &mut v4 };
        if target.len() < 4 && !target.contains(&addr) { target.push(addr); }
    }
    let (preferred, alternate) = if first_is_v6.unwrap_or(false) { (v6, v4) } else { (v4, v6) };
    let mut ordered = Vec::with_capacity(preferred.len() + alternate.len());
    let mut others = alternate.into_iter();
    for one in preferred {
        ordered.push(one);
        if let Some(two) = others.next() { ordered.push(two); }
    }
    ordered.extend(others);
    ordered
}

// Pace transport attempts; the caller defines success as TCP plus verified TLS.
async fn race_relay_candidates<F, Fut, T>(
    addrs: &[SocketAddr], delay: Duration, connect: F,
) -> Result<T, WsError>
where F: Fn(SocketAddr) -> Fut,
      Fut: std::future::Future<Output = Result<T, WsError>>,
{
    let mut addrs = addrs.iter().copied().peekable();
    let mut pending = FuturesUnordered::new();
    let mut last_error = WsError::Io(std::io::ErrorKind::AddrNotAvailable.into());
    let Some(first) = addrs.next() else { return Err(last_error); };
    pending.push(connect(first));
    loop {
        if addrs.peek().is_none() {
            while let Some(result) = pending.next().await {
                match result { Ok(value) => return Ok(value), Err(err) => last_error = err }
            }
            return Err(last_error);
        }
        tokio::select! {
            biased;
            result = pending.next() => match result {
                Some(Ok(value)) => return Ok(value),
                Some(Err(err)) => last_error = err,
                None => {}
            },
            _ = tokio::time::sleep(delay), if pending.len() < 4 => {}
        }
        if let Some(next) = addrs.next() { pending.push(connect(next)); }
    }
}

struct DirectTrace<'a> {
    domain: &'a str,
    network: &'static str,
    emit: bool,
    target: Option<SocketAddr>,
    stage: &'static str,
    stage_start: Instant,
    result: String,
    timings_ms: Vec<(&'static str, u128)>,
    candidates: String,
    peer: Option<std::net::SocketAddr>,
}

impl<'a> DirectTrace<'a> {
    fn new(domain: &'a str) -> Self {
        Self {
            domain,
            network: network_label(NETWORK_KIND.load(Ordering::Relaxed)),
            emit: true,
            target: None,
            stage: "DNS",
            stage_start: Instant::now(),
            result: "cancelled".into(),
            timings_ms: Vec::with_capacity(4),
            candidates: "-".into(),
            peer: None,
        }
    }

    fn for_candidate(&self, addr: SocketAddr) -> Self {
        let mut candidate = Self::new(self.domain);
        candidate.network = self.network;
        candidate.target = Some(addr);
        candidate.candidates.clone_from(&self.candidates);
        candidate.timings_ms.clone_from(&self.timings_ms);
        candidate.start("TCP");
        candidate
    }

    fn start(&mut self, stage: &'static str) {
        self.stage = stage;
        self.stage_start = Instant::now();
        self.result = "cancelled".into();
    }

    fn finish<T>(&mut self, result: Result<T, WsError>) -> Result<T, WsError> {
        self.timings_ms.push((self.stage, self.stage_start.elapsed().as_millis()));
        self.result = match &result {
            Ok(_) => "ok".into(),
            Err(err) => diagnostic_reason(err),
        };
        result
    }

    fn line(&self) -> String {
        let timings = self.timings_ms.iter()
            .map(|(stage, ms)| format!("{stage}={ms}ms"))
            .collect::<Vec<_>>().join(" ");
        let duration = if self.result == "cancelled" {
            format!(" elapsed={}ms", self.stage_start.elapsed().as_millis())
        } else {
            String::new()
        };
        let peer = self.peer.map(|addr| addr.to_string()).unwrap_or_else(|| "-".into());
        let family = self.peer.or(self.target).map(|addr| if addr.is_ipv6() { "IPv6" } else { "IPv4" }).unwrap_or("-");
        format!(
            "{DIAG_PREFIX} host={} stage={} result={}{}; network_start={}; {}; candidates={}; peer={}; family={}; target={}",
            self.domain, self.stage, self.result, duration, self.network, timings, self.candidates, peer, family,
            self.target.map(|addr| addr.to_string()).unwrap_or_else(|| "-".into())
        )
    }
}

impl Drop for DirectTrace<'_> {
    fn drop(&mut self) {
        if !self.emit { return; }
        if self.result == "ok" || self.result == "cancelled" {
            crate::linfo!("{}", self.line());
        } else {
            crate::lwarn!("{}", self.line());
        }
    }
}

fn diagnostic_reason(err: &WsError) -> String {
    match err {
        WsError::Timeout => "timeout".into(),
        WsError::Canceled => "cancelled".into(),
        WsError::Handshake(h) => format!("http_{}", h.status_code),
        WsError::Io(e) => {
            if e.get_ref().and_then(|err| err.downcast_ref::<rustls::Error>())
                .is_some_and(|err| matches!(err, rustls::Error::InvalidCertificate(_)))
            {
                return "certificate_rejected".into();
            }
            if e.kind() == std::io::ErrorKind::TimedOut {
                return "timeout".into();
            }
            match e.raw_os_error() {
                Some(code) => format!("{:?}(os={code})", e.kind()),
                None => format!("{:?}", e.kind()),
            }
        }
        // Never put arbitrary strings from the remote endpoint in the report.
        WsError::Other(_) => "rejected".into(),
    }
}

async fn diagnostic_stage<T>(
    timeout: Duration,
    operation: impl std::future::Future<Output = std::io::Result<T>>,
) -> Result<T, WsError> {
    tokio::time::timeout(timeout, operation).await
        .map_err(|_| WsError::Timeout)?
        .map_err(WsError::Io)
}

pub async fn ws_connect_once_full(
    dial_addr: &str,
    domain: &str,
    path: &str,
    timeout: Duration,
    sni: Option<&str>,
    secure: bool,
) -> Result<RawWebSocket, WsError> {
    let path = if path.is_empty() { WS_PATH } else { path };
    if !permitted_route(dial_addr, domain, path, sni, secure) {
        return Err(WsError::Other("Only direct Telegram WSS on port 443 is permitted".into()));
    }

    let token = RELAY_TOKEN.read().clone();
    if !valid_relay_token(&token) {
        return Err(WsError::Other("Cloudflare test key not configured".into()));
    }
    let path = relay_path(domain).ok_or_else(|| WsError::Other("Invalid relay route".into()))?;
    let mut trace = DirectTrace::new(RELAY_HOST);
    let addrs = trace.finish(diagnostic_stage(timeout, tokio::net::lookup_host((RELAY_HOST, 443))).await)?;
    // The pinned TLS origin, not a mutable IP list, authenticates the Worker.
    let approved = interleave_relay_addrs(addrs.filter(|addr| is_public_relay_ip(addr.ip())));
    if approved.is_empty() {
        trace.candidates = "no_public_relay_addresses".into();
        trace.result = "rejected".into();
        return Err(WsError::Other("No public Cloudflare Worker address".into()));
    }
    trace.candidates = approved.iter().take(6).map(|addr| addr.to_string())
        .collect::<Vec<_>>().join(",");
    let connector = TlsConnector::from(TLS_CONFIG.clone());
    let sni_server = ServerName::try_from(RELAY_HOST)
        .map_err(|_| WsError::Other("Invalid Worker TLS hostname".into()))?;
    let handshake_timeout = ws_handshake_timeout(timeout);
    trace.emit = false; // Candidate traces include DNS and the network type from this attempt.
    let budget = timeout.saturating_add(handshake_timeout).saturating_add(CF_DIAL_DELAY * 3);
    let (tls_conn, mut trace) = tokio::time::timeout(budget,
        race_relay_candidates(&approved, CF_DIAL_DELAY, |addr| {
            let connector = connector.clone();
            let sni_server = sni_server.clone();
            let mut candidate = trace.for_candidate(addr);
            async move {
                let (raw_conn, peer) = candidate.finish(diagnostic_stage(timeout, async {
                    let conn = TcpStream::connect(addr).await?;
                    let peer = conn.peer_addr()?;
                    Ok((conn, peer))
                }).await)?;
                candidate.peer = Some(peer);
                set_sock_opts(&raw_conn);
                candidate.start("TLS");
                let tls = candidate.finish(diagnostic_stage(handshake_timeout,
                    connector.connect(sni_server, raw_conn)).await)?;
                Ok((tls, candidate))
            }
        })).await.map_err(|_| WsError::Timeout)??;

    #[cfg(unix)]
    let raw_fd = {
        use std::os::fd::AsRawFd;
        tls_conn.get_ref().0.as_raw_fd()
    };
    #[cfg(not(unix))]
    let raw_fd = -1;

    let (read_half, write_half) = tokio::io::split(tls_conn);
    trace.start("WS");
    let mut ws = trace.finish(handshake_tls(read_half, write_half, RELAY_HOST, &path, timeout, &token).await)?;
    ws.raw_fd = raw_fd;
    if let Some(peer) = trace.peer { crate::linfo!("Cloudflare WSS: {} via {} (TLS verified)", domain, peer); }
    Ok(ws)
}

pub async fn ws_connect(
    ip: &str,
    domain: &str,
    path: &str,
    timeout: f64,
) -> Result<RawWebSocket, WsError> {
    ws_connect_full_opts(ip, domain, path, timeout, None, None).await
}

pub async fn ws_connect_full_opts(
    _ip: &str,
    domain: &str,
    path: &str,
    timeout: f64,
    sni: Option<&str>,
    secure_opt: Option<bool>,
) -> Result<RawWebSocket, WsError> {
    ws_connect_once_full(domain, domain, path, ws_connect_timeout(timeout), sni, secure_opt.unwrap_or(true)).await
}

pub async fn connect_one_ws(ip: &str, domains: &[String]) -> Option<RawWebSocket> {
    connect_one_ws_full(ip, domains, WS_PATH, WS_POOL_CONNECT_TIMEOUT).await
}

pub async fn connect_one_ws_full(
    ip: &str,
    domains: &[String],
    path: &str,
    timeout: f64,
) -> Option<RawWebSocket> {
    for d in domains {
        if let Ok(ws) = ws_connect_full_opts(ip, d, path, timeout, None, Some(true)).await {
            return Some(ws);
        }
    }
    None
}

#[cfg(test)]
mod direct_policy_tests {
    use super::*;
    #[test]
    fn addresses_keep_first_family_and_interleave_without_duplicates() {
        let v6a: SocketAddr = "[::1]:101".parse().unwrap();
        let v6b: SocketAddr = "[::1]:102".parse().unwrap();
        let v4a: SocketAddr = "127.0.0.1:101".parse().unwrap();
        let v4b: SocketAddr = "127.0.0.1:102".parse().unwrap();
        assert_eq!(interleave_relay_addrs([v6a, v6b, v6a, v4a, v4b]), [v6a, v4a, v6b, v4b]);
        assert_eq!(interleave_relay_addrs([v4a, v4b, v6a]), [v4a, v6a, v4b]);
    }

    #[tokio::test]
    async fn pending_ipv6_does_not_block_ipv4() {
        let v6: SocketAddr = "[::1]:101".parse().unwrap();
        let v4: SocketAddr = "127.0.0.1:101".parse().unwrap();
        let winner = tokio::time::timeout(Duration::from_secs(2),
            race_relay_candidates(&[v6, v4], Duration::from_millis(10), |addr| async move {
                if addr.is_ipv6() { std::future::pending::<()>().await; }
                Ok(addr)
            })).await.unwrap().unwrap();
        assert_eq!(winner, v4);
    }

    #[tokio::test]
    async fn fast_failure_advances_before_stagger_delay() {
        let v6: SocketAddr = "[::1]:101".parse().unwrap();
        let v4: SocketAddr = "127.0.0.1:101".parse().unwrap();
        let winner = tokio::time::timeout(Duration::from_secs(2),
            race_relay_candidates(&[v6, v4], Duration::from_secs(15), |addr| async move {
                if addr.is_ipv6() { Err(WsError::Io(std::io::ErrorKind::ConnectionRefused.into())) } else { Ok(addr) }
            })).await.unwrap().unwrap();
        assert_eq!(winner, v4);
    }

    #[tokio::test]
    async fn only_family_and_complete_failure_are_reported() {
        let v6: SocketAddr = "[::1]:101".parse().unwrap();
        let ok = race_relay_candidates(&[v6], Duration::from_secs(1), |addr| async move { Ok(addr) }).await;
        assert_eq!(ok.unwrap(), v6);
        let err = race_relay_candidates(&[v6], Duration::from_secs(1), |_| async { Err::<(),_>(WsError::Io(std::io::ErrorKind::ConnectionRefused.into())) }).await;
        assert!(matches!(err, Err(WsError::Io(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused));
    }

    #[tokio::test]
    async fn alternate_verified_tls_wins_after_first_tcp_connects_but_tls_stalls() {
        use rustls::ServerConfig;
        use rustls_pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
        use tokio::net::TcpListener;
        use tokio_rustls::TlsAcceptor;

        let stalled = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let working = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addresses = [stalled.local_addr().unwrap(), working.local_addr().unwrap()];
        let stalled_saw_tcp = Arc::new(AtomicBool::new(false));
        let saw_tcp = stalled_saw_tcp.clone();
        let stalled_job = tokio::spawn(async move {
            let (_socket, _) = stalled.accept().await.unwrap();
            saw_tcp.store(true, Ordering::SeqCst);
            std::future::pending::<()>().await;
        });

        let host = "test-relay.invalid";
        let cert = rcgen::generate_simple_self_signed(vec![host.to_owned()]).unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert.cert.der().clone()).unwrap();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()));
        let server = ServerConfig::builder().with_no_client_auth()
            .with_single_cert(vec![cert.cert.der().clone()], key).unwrap();
        let working_job = tokio::spawn(async move {
            let (socket, _) = working.accept().await.unwrap();
            TlsAcceptor::from(Arc::new(server)).accept(socket).await.unwrap()
        });

        let cfg = ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
        let connector = TlsConnector::from(Arc::new(cfg));
        let winner = tokio::time::timeout(Duration::from_secs(3),
            race_relay_candidates(&addresses, Duration::from_millis(40), |addr| {
                let connector = connector.clone();
                async move {
                    let socket = TcpStream::connect(addr).await.map_err(WsError::Io)?;
                    let name = ServerName::try_from(host).unwrap();
                    let _tls = connector.connect(name, socket).await.map_err(WsError::Io)?;
                    Ok(addr)
                }
            })).await.unwrap().unwrap();
        assert_eq!(winner, addresses[1]);
        assert!(stalled_saw_tcp.load(Ordering::SeqCst));
        stalled_job.abort();
        let _ = working_job.await.unwrap();
    }

    #[test]
    fn only_fixed_relay_targets_and_safe_credentials() {
        assert_eq!(relay_path("kws2.web.telegram.org").as_deref(), Some("/relay/kws2"));
        assert_eq!(relay_path("kws5-1.web.telegram.org").as_deref(), Some("/relay/kws5-1"));
        assert!(relay_path("kws2.web.telegram.org.evil.test").is_none());
        assert!(!valid_relay_token(&format!("{}\r\n", "a".repeat(62))));
        assert!(valid_relay_token(&"a".repeat(64)));
        assert!(!is_public_relay_ip("127.0.0.1".parse().unwrap()));
        assert!(!is_public_relay_ip("::ffff:127.0.0.1".parse().unwrap()));
    }

    #[test]
    fn only_approved_telegram_wss_routes() {
        let domain = "kws2.web.telegram.org";
        assert!(permitted_route(domain, domain, WS_PATH, None, true));
        assert!(telegram_ws_domain("kws4-1.web.telegram.org"));
        for other in ["kws2.web.telegram.org.example.org", "kws6.web.telegram.org", "web.telegram.org", "127.0.0.1"] {
            assert!(!permitted_route(other, other, WS_PATH, None, true));
        }
        assert!(!permitted_route("127.0.0.1", domain, WS_PATH, None, true));
        assert!(!permitted_route(domain, domain, WS_PATH, None, false));
        assert!(!permitted_route(domain, domain, WS_PATH, Some("example.org"), true));
        assert!(!permitted_route(domain, domain, WS_PATH_TEST, None, true));
    }

    #[tokio::test]
    async fn tls_rejects_untrusted_certificate_even_for_correct_hostname() {
        use rustls::ServerConfig;
        use rustls_pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
        use tokio::net::TcpListener;
        use tokio_rustls::TlsAcceptor;

        let host = "kws2.web.telegram.org";
        let cert = rcgen::generate_simple_self_signed(vec![host.to_owned()]).unwrap();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()));
        let server = ServerConfig::builder().with_no_client_auth()
            .with_single_cert(vec![cert.cert.der().clone()], key).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let serve = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            assert!(TlsAcceptor::from(Arc::new(server)).accept(socket).await.is_err());
        });
        let conn = TcpStream::connect(addr).await.unwrap();
        let res = TlsConnector::from(tls_client_config())
            .connect(ServerName::try_from(host).unwrap(), conn).await;
        let err = res.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("UnknownIssuer"), "{}", err);
        assert_eq!(diagnostic_reason(&WsError::Io(err)), "certificate_rejected");
        serve.await.unwrap();
    }

    #[tokio::test]
    async fn diagnostic_identifies_timeout_stage_without_changing_error() {
        let mut trace = DirectTrace::new("kws2.web.telegram.org");
        trace.finish(Ok(())).unwrap();
        trace.start("TCP");
        let failure = diagnostic_stage::<()>(Duration::from_millis(5), std::future::pending()).await;
        assert!(matches!(trace.finish(failure), Err(WsError::Timeout)));
        let line = trace.line();
        assert!(line.contains("stage=TCP result=timeout"), "{}", line);
        assert!(line.contains("DNS="));
        assert!(line.contains("TCP="));
    }

    #[test]
    fn diagnostic_records_http_status_without_remote_headers() {
        let mut trace = DirectTrace::new("kws2.web.telegram.org");
        trace.start("WS");
        let h = WsHandshakeError {
            status_code: 403,
            status_line: "arbitrary remote text".into(),
            headers: HashMap::new(),
            location: "https://example.org/".into(),
        };
        assert!(trace.finish::<()>(Err(WsError::Handshake(h))).is_err());
        let line = trace.line();
        assert!(line.contains("stage=WS result=http_403"));
        assert!(!line.contains("arbitrary"));
        assert!(!line.contains("example.org"));
    }

    #[test]
    fn only_published_telegram_ranges() {
        for addr in ["149.154.167.220", "91.105.192.100", "91.108.23.255", "2001:b28:f23d::1", "2a0a:f280::1"] {
            assert!(telegram_ip(addr.parse().unwrap()), "{}", addr);
        }
        for addr in ["149.154.159.255", "149.154.176.0", "91.108.24.0", "104.21.37.105", "127.0.0.1", "::1", "2001:b28:f23e::1"] {
            assert!(!telegram_ip(addr.parse().unwrap()), "{}", addr);
        }
    }
}
