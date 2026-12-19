//! Minimal RFC 6455 loopback WebSocket client for Chrome DevTools Protocol.
//!
//! Uses only `tokio::net::TcpStream` and `base64` so no extra crates are added.

use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::types::AdapterError;

const OPCODE_CONTINUATION: u8 = 0x0;
const OPCODE_TEXT: u8 = 0x1;
const OPCODE_CLOSE: u8 = 0x8;
const OPCODE_PING: u8 = 0x9;
const OPCODE_PONG: u8 = 0xA;
const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;

static MASK_COUNTER: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);

/// Parsed components of a `ws://host:port/path` URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsEndpoint {
    /// Hostname or IP literal (without brackets for IPv6).
    pub host: String,
    /// TCP port.
    pub port: u16,
    /// Request path starting with `/`.
    pub path: String,
}

impl WsEndpoint {
    /// Returns the TCP socket address string suitable for `TcpStream::connect`.
    pub fn socket_addr(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// Parses a plain `ws://` WebSocket URL into host, port, and path.
pub fn parse_ws_url(url: &str) -> Result<WsEndpoint, AdapterError> {
    let rest = url
        .strip_prefix("ws://")
        .ok_or_else(|| AdapterError::Protocol(format!("expected ws:// URL, got '{url}'")))?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port_str) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let end = after_bracket
            .find(']')
            .ok_or_else(|| AdapterError::Protocol(format!("unclosed IPv6 host in '{url}'")))?;
        let host = &after_bracket[..end];
        let port_part = after_bracket[end + 1..]
            .strip_prefix(':')
            .ok_or_else(|| AdapterError::Protocol(format!("missing port in '{url}'")))?;
        (host, port_part)
    } else {
        authority
            .rsplit_once(':')
            .ok_or_else(|| AdapterError::Protocol(format!("missing port in '{url}'")))?
    };
    let port = port_str
        .parse::<u16>()
        .map_err(|_| AdapterError::Protocol(format!("invalid port '{port_str}' in '{url}'")))?;
    if host.is_empty() {
        return Err(AdapterError::Protocol(format!("empty host in '{url}'")));
    }
    Ok(WsEndpoint {
        host: host.to_owned(),
        port,
        path: path.to_owned(),
    })
}

/// Encodes a masked RFC 6455 client frame for `opcode` and `payload`.
pub fn encode_client_frame(opcode: u8, payload: &[u8], mask_key: [u8; 4]) -> Vec<u8> {
    let len = payload.len();
    let header_len = if len <= 125 {
        6
    } else if len <= 65_535 {
        8
    } else {
        14
    };
    let mut frame = Vec::with_capacity(header_len + len);
    frame.push(0x80 | (opcode & 0x0F));
    if len <= 125 {
        frame.push(0x80 | (len as u8));
    } else if len <= 65_535 {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask_key);
    for (idx, byte) in payload.iter().enumerate() {
        frame.push(byte ^ mask_key[idx & 3]);
    }
    frame
}

/// XOR-unmasks or masks a payload buffer in place using `mask_key`.
pub fn apply_mask(payload: &mut [u8], mask_key: [u8; 4]) {
    for (idx, byte) in payload.iter_mut().enumerate() {
        *byte ^= mask_key[idx & 3];
    }
}

/// Generates a non-zero 4-byte masking key without external RNG crates.
fn next_mask_key() -> [u8; 4] {
    let mut z = MASK_COUNTER.fetch_add(0xbf58_476d_1ce4_e5b9, Ordering::Relaxed);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    let bytes = z.to_le_bytes();
    let key = [bytes[0], bytes[1], bytes[2], bytes[3]];
    if key == [0; 4] {
        [0x9e, 0x37, 0x79, 0xb9]
    } else {
        key
    }
}

fn next_ws_key() -> String {
    let mut raw = [0u8; 16];
    let a = next_mask_key();
    let b = next_mask_key();
    let c = next_mask_key();
    let d = next_mask_key();
    raw[0..4].copy_from_slice(&a);
    raw[4..8].copy_from_slice(&b);
    raw[8..12].copy_from_slice(&c);
    raw[12..16].copy_from_slice(&d);
    BASE64_STANDARD.encode(raw)
}

/// Plain loopback WebSocket client tracking wire byte counts.
pub struct WsClient {
    stream: TcpStream,
    read_buf: Vec<u8>,
}

impl WsClient {
    /// Connects to `url` and performs the HTTP/1.1 WebSocket Upgrade handshake.
    ///
    /// Returns `(client, bytes_sent, bytes_received)` for the handshake.
    pub async fn connect(url: &str) -> Result<(Self, u64, u64), AdapterError> {
        let endpoint = parse_ws_url(url)?;
        let mut stream = TcpStream::connect(endpoint.socket_addr()).await?;
        let _ = stream.set_nodelay(true);

        let key = next_ws_key();
        let req = format!(
            "GET {} HTTP/1.1\r\n\
             Host: {}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {}\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n",
            endpoint.path,
            endpoint.socket_addr(),
            key
        );
        let req_bytes = req.as_bytes();
        stream.write_all(req_bytes).await?;
        stream.flush().await?;
        let sent = req_bytes.len() as u64;

        let mut header_buf = Vec::with_capacity(1024);
        let mut tmp = [0u8; 1024];
        let header_end = loop {
            if let Some(pos) = find_header_end(&header_buf) {
                break pos;
            }
            if header_buf.len() >= MAX_HTTP_HEADER_BYTES {
                return Err(AdapterError::Protocol(
                    "HTTP upgrade response header exceeded limit".to_owned(),
                ));
            }
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Err(AdapterError::Protocol(
                    "EOF during WebSocket upgrade handshake".to_owned(),
                ));
            }
            header_buf.extend_from_slice(&tmp[..n]);
        };

        let received = header_end as u64;
        let header_str = std::str::from_utf8(&header_buf[..header_end])
            .map_err(|e| AdapterError::Protocol(format!("invalid UTF-8 in upgrade header: {e}")))?;
        let status_line = header_str.lines().next().unwrap_or("");
        if !status_line.contains(" 101 ") {
            return Err(AdapterError::Protocol(format!(
                "WebSocket upgrade rejected: {status_line}"
            )));
        }

        let leftover = header_buf[header_end..].to_vec();
        Ok((
            Self {
                stream,
                read_buf: leftover,
            },
            sent,
            received,
        ))
    }

    /// Sends a single UTF-8 text message and returns wire bytes written.
    pub async fn send_text(&mut self, payload: &str) -> Result<u64, AdapterError> {
        let frame = encode_client_frame(OPCODE_TEXT, payload.as_bytes(), next_mask_key());
        self.stream.write_all(&frame).await?;
        self.stream.flush().await?;
        Ok(frame.len() as u64)
    }

    /// Receives the next complete UTF-8 text message, automatically replying to pings.
    ///
    /// Returns `(text, extra_bytes_sent, bytes_received)`.
    pub async fn recv_text(&mut self) -> Result<(String, u64, u64), AdapterError> {
        let mut total_sent = 0u64;
        let mut total_received = 0u64;
        let mut assembled: Vec<u8> = Vec::new();
        let mut assembling = false;

        loop {
            let (fin, opcode, payload, wire_bytes) = self.read_frame().await?;
            total_received = total_received.saturating_add(wire_bytes);

            match opcode {
                OPCODE_TEXT => {
                    if assembling {
                        return Err(AdapterError::Protocol(
                            "unexpected WebSocket text frame during fragmentation".to_owned(),
                        ));
                    }
                    assembled = payload;
                    if fin {
                        let text = String::from_utf8(assembled).map_err(|e| {
                            AdapterError::Protocol(format!("invalid UTF-8 in WS text frame: {e}"))
                        })?;
                        return Ok((text, total_sent, total_received));
                    }
                    assembling = true;
                }
                OPCODE_CONTINUATION => {
                    if !assembling {
                        return Err(AdapterError::Protocol(
                            "unexpected WebSocket continuation frame".to_owned(),
                        ));
                    }
                    if assembled.len().saturating_add(payload.len()) > MAX_FRAME_BYTES {
                        return Err(AdapterError::Protocol(
                            "assembled WebSocket message exceeded limit".to_owned(),
                        ));
                    }
                    assembled.extend_from_slice(&payload);
                    if fin {
                        let text = String::from_utf8(assembled).map_err(|e| {
                            AdapterError::Protocol(format!("invalid UTF-8 in WS text frame: {e}"))
                        })?;
                        return Ok((text, total_sent, total_received));
                    }
                }
                OPCODE_PING => {
                    let pong = encode_client_frame(OPCODE_PONG, &payload, next_mask_key());
                    self.stream.write_all(&pong).await?;
                    self.stream.flush().await?;
                    total_sent = total_sent.saturating_add(pong.len() as u64);
                }
                OPCODE_PONG => {}
                OPCODE_CLOSE => {
                    return Err(AdapterError::Protocol(
                        "WebSocket closed by remote peer".to_owned(),
                    ));
                }
                other => {
                    return Err(AdapterError::Protocol(format!(
                        "unsupported WebSocket opcode {other:#x}"
                    )));
                }
            }
        }
    }

    async fn read_exact_buffered(&mut self, count: usize) -> Result<Vec<u8>, AdapterError> {
        let mut out = Vec::with_capacity(count);
        if !self.read_buf.is_empty() {
            let take = count.min(self.read_buf.len());
            out.extend_from_slice(&self.read_buf[..take]);
            self.read_buf.drain(..take);
        }
        if out.len() < count {
            let remaining = count - out.len();
            let start = out.len();
            out.resize(count, 0);
            self.stream
                .read_exact(&mut out[start..start + remaining])
                .await?;
        }
        Ok(out)
    }

    async fn read_frame(&mut self) -> Result<(bool, u8, Vec<u8>, u64), AdapterError> {
        let hdr = self.read_exact_buffered(2).await?;
        let mut wire_bytes = 2u64;
        let fin = (hdr[0] & 0x80) != 0;
        let opcode = hdr[0] & 0x0F;
        let masked = (hdr[1] & 0x80) != 0;
        let len_code = hdr[1] & 0x7F;

        let payload_len = match len_code {
            0..=125 => usize::from(len_code),
            126 => {
                let ext = self.read_exact_buffered(2).await?;
                wire_bytes += 2;
                usize::from(u16::from_be_bytes([ext[0], ext[1]]))
            }
            _ => {
                let ext = self.read_exact_buffered(8).await?;
                wire_bytes += 8;
                let len64 = u64::from_be_bytes([
                    ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
                ]);
                usize::try_from(len64).map_err(|_| {
                    AdapterError::Protocol("WebSocket frame length overflows usize".to_owned())
                })?
            }
        };

        if opcode >= 0x8 && (!fin || payload_len > 125) {
            return Err(AdapterError::Protocol(format!(
                "invalid WebSocket control frame (opcode {opcode:#x}, fin={fin}, len={payload_len})"
            )));
        }

        if payload_len > MAX_FRAME_BYTES {
            return Err(AdapterError::Protocol(format!(
                "WebSocket frame too large ({payload_len} bytes)"
            )));
        }

        let mask_key = if masked {
            let m = self.read_exact_buffered(4).await?;
            wire_bytes += 4;
            Some([m[0], m[1], m[2], m[3]])
        } else {
            None
        };

        let mut payload = self.read_exact_buffered(payload_len).await?;
        wire_bytes = wire_bytes.saturating_add(payload_len as u64);
        if let Some(key) = mask_key {
            apply_mask(&mut payload, key);
        }
        Ok((fin, opcode, payload, wire_bytes))
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ws_url_handles_ipv4_and_ipv6() {
        let ep = parse_ws_url("ws://127.0.0.1:9222/devtools/browser/abc").unwrap();
        assert_eq!(ep.host, "127.0.0.1");
        assert_eq!(ep.port, 9222);
        assert_eq!(ep.path, "/devtools/browser/abc");
        assert_eq!(ep.socket_addr(), "127.0.0.1:9222");

        let v6 = parse_ws_url("ws://[::1]:9333/page").unwrap();
        assert_eq!(v6.host, "::1");
        assert_eq!(v6.port, 9333);
        assert_eq!(v6.socket_addr(), "[::1]:9333");

        assert!(parse_ws_url("http://127.0.0.1:9222/foo").is_err());
        assert!(parse_ws_url("ws://127.0.0.1/no-port").is_err());
    }

    #[test]
    fn encode_client_frame_masks_short_and_extended_lengths() {
        let mask = [0x11, 0x22, 0x33, 0x44];
        let short = encode_client_frame(OPCODE_TEXT, b"hello", mask);
        assert_eq!(short[0], 0x81);
        assert_eq!(short[1], 0x80 | 5);
        assert_eq!(&short[2..6], &mask);
        let mut decoded = short[6..].to_vec();
        apply_mask(&mut decoded, mask);
        assert_eq!(decoded, b"hello");

        let med_payload = vec![b'a'; 300];
        let med = encode_client_frame(OPCODE_TEXT, &med_payload, mask);
        assert_eq!(med[0], 0x81);
        assert_eq!(med[1], 0x80 | 126);
        assert_eq!(u16::from_be_bytes([med[2], med[3]]), 300);
        assert_eq!(med.len(), 8 + 300);
    }
}
