use openssl::ssl::{SslConnector, SslMethod};
use std::io;
use std::pin::Pin;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_openssl::SslStream;
use url::Url;

pub type HeaderList = Vec<(String, String)>;

#[derive(Clone, Debug)]
pub struct WireHttpRequest {
    pub method: String,
    pub path: String,
    pub minor_version: u8,
    pub headers: HeaderList,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct WireHttpResponse {
    pub status: u16,
    pub reason: String,
    pub headers: HeaderList,
    pub body: Vec<u8>,
}

impl WireHttpResponse {
    pub fn text(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            reason: default_reason(status).to_string(),
            headers: vec![(
                "content-type".to_string(),
                "text/plain; charset=utf-8".to_string(),
            )],
            body: body.into(),
        }
    }
}

pub fn default_reason(code: u16) -> &'static str {
    match code {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

pub async fn read_http_request<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> io::Result<Option<WireHttpRequest>> {
    let mut scratch = Vec::new();
    read_http_request_buffered(stream, &mut scratch).await
}

pub fn wants_keep_alive(req: &WireHttpRequest) -> bool {
    let conn = header_value(&req.headers, "connection");
    match conn {
        Some(value) if header_has_token(value, "close") => false,
        Some(_) if req.minor_version >= 1 => true,
        Some(value) => header_has_token(value, "keep-alive"),
        None => req.minor_version >= 1,
    }
}

fn header_has_token(value: &str, token: &str) -> bool {
    value
        .split(',')
        .any(|part| part.trim().eq_ignore_ascii_case(token))
}

pub async fn read_http_request_buffered<S: AsyncRead + Unpin>(
    stream: &mut S,
    buf: &mut Vec<u8>,
) -> io::Result<Option<WireHttpRequest>> {
    let mut tmp = [0u8; 4096];

    let header_end = loop {
        if let Some(pos) = find_header_end(buf) {
            break pos;
        }
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "EOF while reading HTTP headers",
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP header section too large",
            ));
        }
    };

    let (method, path, minor_version, headers) = {
        let mut parsed_headers = [httparse::EMPTY_HEADER; 64];
        let mut req = httparse::Request::new(&mut parsed_headers);
        match req.parse(&buf[..header_end]) {
            Ok(httparse::Status::Complete(_)) => {}
            Ok(httparse::Status::Partial) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Incomplete request",
                ));
            }
            Err(e) => return Err(io::Error::new(io::ErrorKind::InvalidData, e)),
        }
        let hdrs = req
            .headers
            .iter()
            .map(|h| {
                let val_bytes = h.value.trim_ascii();
                let val = match std::str::from_utf8(val_bytes) {
                    Ok(s) => s.to_owned(),
                    Err(_) => String::from_utf8_lossy(val_bytes).into_owned(),
                };
                (h.name.to_ascii_lowercase(), val)
            })
            .collect::<Vec<_>>();
        (
            req.method.unwrap_or("GET").to_string(),
            req.path.unwrap_or("/").to_string(),
            req.version.unwrap_or(1),
            hdrs,
        )
    };

    buf.drain(..header_end);
    let is_chunked = header_value(&headers, "transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));

    let body = if is_chunked {
        let initial = std::mem::take(buf);
        read_chunked_body(stream, initial).await?
    } else if let Some(len) = content_length(&headers) {
        while buf.len() < len {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let take = len.min(buf.len());
        buf.drain(..take).collect()
    } else {
        Vec::new()
    };

    Ok(Some(WireHttpRequest {
        method,
        path,
        minor_version,
        headers,
        body,
    }))
}

pub async fn write_http_response<S: AsyncWrite + Unpin>(
    stream: &mut S,
    resp: &WireHttpResponse,
) -> io::Result<()> {
    write_http_response_with_keepalive(stream, resp, false).await
}

pub async fn write_http_response_with_keepalive<S: AsyncWrite + Unpin>(
    stream: &mut S,
    resp: &WireHttpResponse,
    keep_alive: bool,
) -> io::Result<()> {
    let mut out = Vec::with_capacity(128 + resp.body.len());
    write_http_response_with_keepalive_buffered(stream, resp, keep_alive, &mut out).await
}

fn push_decimal(out: &mut Vec<u8>, mut n: usize) {
    let mut buf = [0u8; 20];
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[pos..]);
}

/// Writes a response using a caller-owned buffer that can be reused for the
/// next keep-alive response on the same connection.
pub async fn write_http_response_with_keepalive_buffered<S: AsyncWrite + Unpin>(
    stream: &mut S,
    resp: &WireHttpResponse,
    keep_alive: bool,
    out: &mut Vec<u8>,
) -> io::Result<()> {
    let reason = if resp.reason.is_empty() {
        default_reason(resp.status)
    } else {
        resp.reason.as_str()
    };
    out.clear();
    out.reserve(128 + resp.body.len());
    out.extend_from_slice(b"HTTP/1.1 ");
    push_decimal(out, usize::from(resp.status));
    out.push(b' ');
    out.extend_from_slice(reason.as_bytes());
    out.extend_from_slice(b"\r\n");
    let mut has_len = false;
    let mut has_conn = false;
    for (k, v) in &resp.headers {
        if k.eq_ignore_ascii_case("content-length") {
            has_len = true;
        }
        if k.eq_ignore_ascii_case("connection") {
            has_conn = true;
        }
        if k.eq_ignore_ascii_case("transfer-encoding") {
            continue;
        }
        out.extend_from_slice(k.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(v.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    if !has_len {
        out.extend_from_slice(b"content-length: ");
        push_decimal(out, resp.body.len());
        out.extend_from_slice(b"\r\n");
    }
    if !has_conn {
        out.extend_from_slice(if keep_alive {
            b"connection: keep-alive\r\n"
        } else {
            b"connection: close\r\n"
        });
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(&resp.body);
    stream.write_all(out).await?;
    stream.flush().await
}

pub async fn send_http_request(
    url_str: &str,
    method: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<WireHttpResponse, String> {
    let mut current_url = url_str.to_string();
    for _redirect in 0..8 {
        let parsed =
            Url::parse(&current_url).map_err(|e| format!("Invalid URL '{current_url}': {e}"))?;
        let scheme = parsed.scheme();
        if scheme != "http" && scheme != "https" {
            return Err(format!("Unsupported URL scheme '{scheme}'"));
        }
        let host = parsed
            .host_str()
            .ok_or_else(|| "URL has no host".to_string())?;
        let port = parsed
            .port_or_known_default()
            .ok_or_else(|| "URL has no port".to_string())?;
        let addr = format!("{host}:{port}");
        let path = match parsed.query() {
            Some(q) => format!("{}?{q}", parsed.path()),
            None => parsed.path().to_string(),
        };
        let host_header = if parsed.port().is_some() {
            format!("{host}:{port}")
        } else {
            host.to_string()
        };

        let mut req_text = format!("{method} {path} HTTP/1.1\r\n");
        let mut has_host = false;
        let mut has_conn = false;
        let mut has_len = false;
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("host") {
                has_host = true;
            }
            if k.eq_ignore_ascii_case("connection") {
                has_conn = true;
            }
            if k.eq_ignore_ascii_case("content-length") {
                has_len = true;
            }
            req_text.push_str(&format!("{k}: {v}\r\n"));
        }
        if !has_host {
            req_text.push_str(&format!("Host: {host_header}\r\n"));
        }
        if !has_conn {
            req_text.push_str("Connection: close\r\n");
        }
        if !has_len && (!body.is_empty() || matches!(method, "POST" | "PUT" | "PATCH")) {
            req_text.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        req_text.push_str("\r\n");

        let tcp = TcpStream::connect(&addr)
            .await
            .map_err(|e| format!("Failed connecting to {addr}: {e}"))?;

        let resp = if scheme == "https" {
            let connector = SslConnector::builder(SslMethod::tls())
                .map_err(|e| format!("TLS init error: {e}"))?
                .build();
            let config = connector
                .configure()
                .map_err(|e| format!("TLS config error: {e}"))?;
            let ssl = config
                .into_ssl(host)
                .map_err(|e| format!("TLS SNI error: {e}"))?;
            let mut tls_stream =
                SslStream::new(ssl, tcp).map_err(|e| format!("TLS stream error: {e}"))?;
            Pin::new(&mut tls_stream)
                .connect()
                .await
                .map_err(|e| format!("TLS handshake failed for {host}: {e}"))?;
            exchange_client(&mut tls_stream, req_text.as_bytes(), body)
                .await
                .map_err(|e| format!("HTTPS I/O failed: {e}"))?
        } else {
            let mut tcp = tcp;
            exchange_client(&mut tcp, req_text.as_bytes(), body)
                .await
                .map_err(|e| format!("HTTP I/O failed: {e}"))?
        };

        if matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
            if let Some(loc) = header_value(&resp.headers, "location") {
                if let Ok(next_url) = parsed.join(loc) {
                    current_url = next_url.to_string();
                    continue;
                }
            }
        }
        return Ok(resp);
    }
    Err("Too many redirects".to_string())
}

async fn exchange_client<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    head: &[u8],
    req_body: &[u8],
) -> io::Result<WireHttpResponse> {
    stream.write_all(head).await?;
    if !req_body.is_empty() {
        stream.write_all(req_body).await?;
    }
    stream.flush().await?;

    let mut raw = Vec::with_capacity(8192);
    let mut tmp = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = find_header_end(&raw) {
            break pos;
        }
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "EOF before HTTP response headers",
            ));
        }
        raw.extend_from_slice(&tmp[..n]);
    };

    let (status, reason, headers) = {
        let mut parsed_headers = [httparse::EMPTY_HEADER; 64];
        let mut resp = httparse::Response::new(&mut parsed_headers);
        match resp.parse(&raw[..header_end]) {
            Ok(httparse::Status::Complete(_)) => {}
            Ok(httparse::Status::Partial) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Incomplete response",
                ));
            }
            Err(e) => return Err(io::Error::new(io::ErrorKind::InvalidData, e)),
        }
        let hdrs = resp
            .headers
            .iter()
            .map(|h| {
                (
                    h.name.to_ascii_lowercase(),
                    String::from_utf8_lossy(h.value).trim().to_string(),
                )
            })
            .collect::<Vec<_>>();
        (
            resp.code.unwrap_or(200),
            resp.reason.unwrap_or("").to_string(),
            hdrs,
        )
    };

    let mut body = raw[header_end..].to_vec();
    let is_chunked = header_value(&headers, "transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));

    if is_chunked {
        body = read_chunked_body(stream, body).await?;
    } else if let Some(len) = content_length(&headers) {
        while body.len() < len {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
        }
        body.truncate(len);
    } else {
        while {
            let n = stream.read(&mut tmp).await?;
            if n > 0 {
                body.extend_from_slice(&tmp[..n]);
                true
            } else {
                false
            }
        } {}
    }

    Ok(WireHttpResponse {
        status,
        reason,
        headers,
        body,
    })
}

async fn read_chunked_body<S: AsyncRead + Unpin>(
    stream: &mut S,
    mut buf: Vec<u8>,
) -> io::Result<Vec<u8>> {
    let mut decoded = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut pos = 0usize;

    loop {
        while find_crlf(&buf[pos..]).is_none() {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Ok(decoded);
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let line_rel = find_crlf(&buf[pos..]).unwrap();
        let line = String::from_utf8_lossy(&buf[pos..pos + line_rel]);
        let size_hex = line.split(';').next().unwrap_or("").trim();
        let chunk_size = usize::from_str_radix(size_hex, 16).unwrap_or(0);
        pos += line_rel + 2;
        if chunk_size == 0 {
            break;
        }
        while buf.len() < pos + chunk_size + 2 {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                let avail = (buf.len().saturating_sub(pos)).min(chunk_size);
                decoded.extend_from_slice(&buf[pos..pos + avail]);
                return Ok(decoded);
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        decoded.extend_from_slice(&buf[pos..pos + chunk_size]);
        pos += chunk_size + 2;
    }

    Ok(decoded)
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

pub fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn content_length(headers: &[(String, String)]) -> Option<usize> {
    header_value(headers, "content-length").and_then(|v| v.trim().parse::<usize>().ok())
}

#[cfg(test)]
mod tests {
    use super::{wants_keep_alive, WireHttpRequest};

    fn request(minor_version: u8, connection: Option<&str>) -> WireHttpRequest {
        WireHttpRequest {
            method: "GET".into(),
            path: "/".into(),
            minor_version,
            headers: connection
                .map(|value| vec![("Connection".into(), value.into())])
                .unwrap_or_default(),
            body: Vec::new(),
        }
    }

    #[test]
    fn keep_alive_uses_http_version_defaults_and_connection_tokens() {
        assert!(wants_keep_alive(&request(1, None)));
        assert!(!wants_keep_alive(&request(1, Some("keep-alive, CLOSE"))));
        assert!(wants_keep_alive(&request(1, Some("upgrade, keep-alive"))));
        assert!(!wants_keep_alive(&request(0, None)));
        assert!(wants_keep_alive(&request(0, Some("keep-alive"))));
        assert!(!wants_keep_alive(&request(0, Some("xkeep-alive"))));
        assert!(!wants_keep_alive(&request(0, Some("keep-alive, close"))));
    }
}
