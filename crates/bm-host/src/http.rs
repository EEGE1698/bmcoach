//! 極簡 HTTP/1.1（只給本機介面用）：解析請求、寫回應、串流上傳。只用標準函式庫。

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;

const MAX_HEADER: usize = 64 * 1024;

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    /// 標頭之後已經讀進來的內容
    pending: Vec<u8>,
    pub content_length: u64,
    /// 有沒有 Content-Length 標頭（沒有時 content_length 是 0）
    pub has_length: bool,
    /// Content-Length 寫了但不是數字
    pub bad_length: bool,
    /// Transfer-Encoding（例：chunked）；不支援，看到就拒絕
    pub chunked: bool,
    /// 內容已經全部讀完（沒讀完就回應時要先讓對方把回應收到，見 `finish`）
    body_done: bool,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

/// 查詢字串（表單格式）的解碼：`%XX` 與 `+`＝空白。
pub fn percent_decode(s: &str) -> String {
    decode(s, true)
}

/// 網址路徑的解碼：只處理 `%XX`；`+` 在路徑裡就是加號（資料夾 `match+1` 不能變成 `match 1`）。
pub fn percent_decode_path(s: &str) -> String {
    decode(s, false)
}

fn decode(s: &str, plus_is_space: bool) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let h = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|x| u8::from_str_radix(x, 16).ok());
                match h {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' if plus_is_space => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query(q: &str) -> BTreeMap<String, String> {
    q.split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

pub fn read_request(stream: &mut TcpStream) -> Result<Request, String> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if buf.len() > MAX_HEADER {
            return Err("標頭太大".into());
        }
        let n = stream.read(&mut tmp).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("連線已關閉".into());
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let pending = buf[end + 4..].to_vec();
    let mut lines = head.split("\r\n");
    let first = lines.next().ok_or("空的請求")?;
    let mut parts = first.split(' ');
    let method = parts.next().ok_or("缺方法")?.to_string();
    let target = parts.next().ok_or("缺路徑")?;
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut headers = BTreeMap::new();
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let raw_len = headers.get("content-length").cloned();
    let parsed = raw_len.as_deref().map(|v| v.trim().parse::<u64>());
    let has_length = matches!(parsed, Some(Ok(_)));
    let bad_length = matches!(parsed, Some(Err(_)));
    let content_length = match parsed {
        Some(Ok(n)) => n,
        _ => 0,
    };
    let chunked = headers.contains_key("transfer-encoding");
    let body_done = content_length == 0;
    Ok(Request { method, path: percent_decode_path(path), query: parse_query(query), headers, pending, content_length, has_length, bad_length, chunked, body_done })
}

/// 讀完整個內容（小請求用）。
pub fn read_body(stream: &mut TcpStream, req: &mut Request, limit: u64) -> Result<Vec<u8>, String> {
    if req.content_length > limit {
        return Err(format!("內容太大（上限 {limit} 位元組）"));
    }
    let mut body = std::mem::take(&mut req.pending);
    let need = req.content_length as usize;
    body.truncate(need);
    let mut tmp = [0u8; 16384];
    while body.len() < need {
        let n = stream.read(&mut tmp).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("內容沒有傳完".into());
        }
        let take = n.min(need - body.len());
        body.extend_from_slice(&tmp[..take]);
    }
    req.body_done = true;
    Ok(body)
}

/// 把內容串流寫到 `w`（大檔上傳用），回傳寫入的位元組數。
/// 把內容串流寫進 `w`。失敗時回傳（已收到的位元組數, 原因）。
pub fn stream_body(stream: &mut TcpStream, req: &mut Request, w: &mut dyn Write) -> Result<u64, (u64, String)> {
    let need = req.content_length;
    let mut done = 0u64;
    let first = std::mem::take(&mut req.pending);
    let take = (first.len() as u64).min(need) as usize;
    w.write_all(&first[..take]).map_err(|e| (0, e.to_string()))?;
    done += take as u64;
    let mut tmp = vec![0u8; 256 * 1024];
    while done < need {
        let n = stream.read(&mut tmp).map_err(|e| (done, format!("上傳中斷（收到 {done}／{need} 位元組）：{e}")))?;
        if n == 0 {
            return Err((done, format!("上傳中斷（收到 {done}／{need} 位元組）")));
        }
        let take = (n as u64).min(need - done) as usize;
        w.write_all(&tmp[..take]).map_err(|e| (done, format!("寫入失敗（磁碟滿了？）：{e}")))?;
        done += take as u64;
    }
    w.flush().map_err(|e| (done, format!("寫入失敗（磁碟滿了？）：{e}")))?;
    req.body_done = true;
    Ok(done)
}

/// 回應之後收尾。請求內容還沒讀完就回應（例：上傳被拒，413／507）時，直接關掉連線會送出 RST，
/// 瀏覽器常常看不到回應、只顯示「連線被重設」。先關掉寫的方向，再把對方還在送的資料讀掉一段時間。
pub fn finish(stream: &mut TcpStream, req: &Request) {
    if req.body_done {
        return;
    }
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
    let start = std::time::Instant::now();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0usize;
    while start.elapsed() < std::time::Duration::from_secs(3) && total < (256 << 20) {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => total += n,
        }
    }
}

/// 資料夾所在磁碟的剩餘空間（位元組）；查不到時回傳 None。
pub fn free_bytes(dir: &std::path::Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let out = std::process::Command::new("df").arg("-Pk").arg(dir).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text.lines().nth(1)?;
        let avail_kb: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
        Some(avail_kb * 1024)
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl Response {
    pub fn json<T: serde::Serialize>(v: &T) -> Response {
        match serde_json::to_vec(v) {
            Ok(body) => Response { status: 200, content_type: "application/json; charset=utf-8", body },
            Err(e) => Response::error(500, &format!("輸出 JSON 失敗：{e}")),
        }
    }

    pub fn bytes(content_type: &'static str, body: Vec<u8>) -> Response {
        Response { status: 200, content_type, body }
    }

    pub fn error(status: u16, msg: &str) -> Response {
        let body = serde_json::to_vec(&serde_json::json!({ "error": msg })).unwrap_or_default();
        Response { status, content_type: "application/json; charset=utf-8", body }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        507 => "Insufficient Storage",
        _ if status >= 500 => "Server Error",
        _ if status >= 400 => "Client Error",
        _ => "OK",
    }
}

pub fn write_response(stream: &mut TcpStream, r: &Response) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        r.status,
        reason(r.status),
        r.content_type,
        r.body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&r.body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 狀態行的說明文字要跟狀態碼一致（以前 411、501、507 都寫成「OK」）。
    #[test]
    fn reason_matches_status() {
        assert_eq!(reason(411), "Length Required");
        assert_eq!(reason(501), "Not Implemented");
        assert_eq!(reason(507), "Insufficient Storage");
        assert_ne!(reason(418), "OK");
    }

    #[test]
    fn decode() {
        assert_eq!(percent_decode("a%20b+c"), "a b c");
        assert_eq!(percent_decode_path("/api/projects/match+1"), "/api/projects/match+1", "路徑裡的 + 是加號");
        assert_eq!(percent_decode_path("a%2Bb%20c"), "a+b c");
        assert_eq!(percent_decode("%E7%BE%BD%E7%90%83"), "羽球");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
        let q = parse_query("path=%2Fhome%2Fme&x=");
        assert_eq!(q["path"], "/home/me");
        assert_eq!(q["x"], "");
    }
}
