use crate::{api::Incoming, error::Reply, schedule::Agent};
use serde_json::json;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

const HEADER_LIMIT: usize = 64 * 1024;
const BODY_LIMIT: usize = 2 * 1024 * 1024;
const RESPONSE_LIMIT: usize = 64 * 1024 * 1024;
const INPUT_DEADLINE: Duration = Duration::from_secs(15);

pub fn serve(agent: &Agent, stream: TcpStream, token: &str) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    while !agent.stopped() {
        let (req, keep) = match read(&mut reader, token, INPUT_DEADLINE, &|| agent.stopped()) {
            Ok(Some(req)) => req,
            Ok(None) => break,
            Err(_) if agent.stopped() => break,
            Err(error) => return write(reader.get_mut(), error, false),
        };
        let shutdown = req.method == "POST" && req.path == "/v1/shutdown";
        let reply = agent.dispatch(req);
        let keep = keep && !shutdown && !agent.stopped();
        let result = write(reader.get_mut(), reply, keep);
        // An authenticated shutdown is committed even if its client disconnects.
        if shutdown {
            agent.shutdown();
        }
        result?;
        if !keep {
            break;
        }
    }
    Ok(())
}

fn bad(message: &str) -> Reply {
    Reply::error(400, message)
}
fn timeout() -> Reply {
    Reply::error(408, "request timed out")
}

fn read(
    reader: &mut BufReader<TcpStream>,
    token: &str,
    budget: Duration,
    stopped: &dyn Fn() -> bool,
) -> Result<Option<(Incoming, bool)>, Reply> {
    let deadline = Instant::now() + budget;
    let mut raw = Vec::with_capacity(1024);
    loop {
        set_deadline(reader, deadline, stopped)?;
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(_) if raw.is_empty() => return Ok(None),
            Err(_) => return Err(timeout()),
        };
        if chunk.is_empty() {
            if raw.is_empty() {
                return Ok(None);
            }
            return Err(bad("incomplete request"));
        }
        let old = raw.len();
        raw.extend_from_slice(chunk);
        if let Some(index) = raw[old.saturating_sub(3)..]
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
        {
            let end = old.saturating_sub(3) + index + 4;
            if end > HEADER_LIMIT {
                return Err(bad("headers too large"));
            }
            reader.consume(end - old);
            raw.truncate(end);
            break;
        }
        if raw.len() >= HEADER_LIMIT {
            return Err(bad("headers too large"));
        }
        let size = chunk.len();
        reader.consume(size);
    }
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut parsed = httparse::Request::new(&mut headers);
    if !matches!(parsed.parse(&raw),Ok(httparse::Status::Complete(n)) if n==raw.len()) {
        return Err(bad("invalid HTTP request"));
    }
    let h = parsed.headers;
    if header(h, "Origin")?.is_some() {
        return Err(Reply::error(403, "browser origins are not accepted"));
    }
    let host = header(h, "Host")?.unwrap_or_default();
    let (name, valid_port) = match host.split_once(':') {
        Some((name, port)) => (
            name,
            port.bytes().all(|c| c.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p != 0),
        ),
        None => (host, true),
    };
    if !matches!(name, "127.0.0.1" | "localhost") || !valid_port {
        return Err(bad("invalid host"));
    }
    let auth = header(h, "Authorization")?.unwrap_or_default();
    if !bool::from(auth.as_bytes().ct_eq(format!("Bearer {token}").as_bytes())) {
        return Err(Reply::error(401, "unauthorized"));
    }
    if header(h, "Transfer-Encoding")?.is_some() {
        return Err(bad("streaming request bodies are not accepted"));
    }
    if header(h, "Expect")?.is_some() {
        return Err(Reply::error(417, "unsupported expectation"));
    }
    let length = header(h, "Content-Length")?.unwrap_or("0");
    if !length.bytes().all(|c| c.is_ascii_digit()) {
        return Err(bad("invalid Content-Length"));
    }
    let length = length
        .parse::<usize>()
        .map_err(|_| bad("invalid Content-Length"))?;
    if length > BODY_LIMIT {
        return Err(bad("request body is too large"));
    }
    let method = parsed.method.unwrap_or_default();
    if !matches!(method, "GET" | "POST") {
        return Err(Reply::error(405, "method not allowed"));
    }
    if method == "GET" && length > 0 {
        return Err(bad("unexpected GET body"));
    }
    let target = parsed.path.unwrap_or_default();
    if !target.starts_with('/') || target.starts_with("//") || target.contains('#') {
        return Err(bad("invalid request target"));
    }
    let (path, params) = target.split_once('?').unwrap_or((target, ""));
    let mut req = Incoming {
        method: method.into(),
        path: path.into(),
        query: Default::default(),
        body: json!({}),
    };
    for (key, value) in url::form_urlencoded::parse(params.as_bytes()) {
        req.query
            .entry(key.into_owned())
            .or_default()
            .push(value.into_owned());
    }
    if length > 0 {
        let mut body = vec![0; length];
        let mut filled = 0;
        while filled < length {
            set_deadline(reader, deadline, stopped)?;
            let n = reader.read(&mut body[filled..]).map_err(|_| timeout())?;
            if n == 0 {
                return Err(bad("incomplete body"));
            }
            filled += n;
        }
        req.body = serde_json::from_slice(&body).map_err(|_| bad("invalid JSON"))?;
        if !req.body.is_object() {
            return Err(bad("request body must be a JSON object"));
        }
    }
    let keep = parsed.version == Some(1)
        && !header(h, "Connection")?
            .unwrap_or_default()
            .split(',')
            .any(|v| v.trim().eq_ignore_ascii_case("close"));
    Ok(Some((req, keep)))
}

#[cfg(windows)]
fn readable(
    socket: &TcpStream,
    deadline: Instant,
    stopped: &dyn Fn() -> bool,
) -> Result<(), Reply> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{POLLRDNORM, WSAPOLLFD, WSAPoll};
    let mut fd = WSAPOLLFD {
        fd: socket.as_raw_socket() as _,
        events: POLLRDNORM,
        revents: 0,
    };
    // shutdown(SD_RECEIVE) on the supervisor's duplicate socket doesn't
    // reliably wake a pending blocking recv. Wait for data before entering
    // recv, keeping the original deadline across all headers and body bytes.
    while !stopped() {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(timeout)?;
        let ms = remaining.as_millis().clamp(1, 200) as i32;
        // SAFETY: one writable entry; socket stays open for the entire call.
        match unsafe { WSAPoll(&mut fd, 1, ms) } {
            1 => return Ok(()),
            0 => continue,
            _ => break,
        }
    }
    Err(timeout())
}

fn set_deadline(
    reader: &BufReader<TcpStream>,
    deadline: Instant,
    _stopped: &dyn Fn() -> bool,
) -> Result<(), Reply> {
    #[cfg(windows)]
    if reader.buffer().is_empty() {
        readable(reader.get_ref(), deadline, _stopped)?;
    }
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(timeout)?;
    reader
        .get_ref()
        .set_read_timeout(Some(remaining))
        .map_err(|_| timeout())
}

fn header<'a>(headers: &'a [httparse::Header<'a>], key: &str) -> Result<Option<&'a str>, Reply> {
    let mut matches = headers.iter().filter(|h| h.name.eq_ignore_ascii_case(key));
    let Some(first) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err(bad("duplicate header"));
    }
    Ok(Some(
        std::str::from_utf8(first.value).map_err(|_| bad("invalid header"))?,
    ))
}

// Bound serialization itself, not only the eventual write.
struct Body(Vec<u8>);
impl Write for Body {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > RESPONSE_LIMIT - self.0.len() {
            return Err(io::Error::other("response too large"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn write(stream: &mut TcpStream, Reply(mut status, value): Reply, keep: bool) -> io::Result<()> {
    let mut data = Body(Vec::new());
    if serde_json::to_writer(&mut data, &value).is_err() {
        status = 500;
        data.0 = br#"{"error":"response too large"}"#.to_vec();
    }
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        417 => "Expectation Failed",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    let connection = if keep { "keep-alive" } else { "close" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\n\
        Content-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
        Connection: {connection}\r\n\r\n",
        data.0.len()
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    for mut bytes in [head.as_bytes(), data.0.as_slice()] {
        while !bytes.is_empty() {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or(io::ErrorKind::TimedOut)?;
            stream.set_write_timeout(Some(remaining))?;
            match stream.write(bytes) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => bytes = &bytes[n..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_headers_and_short_bodies_have_a_deadline() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        for bytes in [
            "GET /v1/status HTTP/1.1\r\nHost:",
            "POST /v1/capture HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer test\r\nContent-Length: 2\r\n\r\n{",
        ] {
            let mut sender = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            sender.write_all(bytes.as_bytes()).unwrap();
            let mut reader = BufReader::new(listener.accept().unwrap().0);
            let result = read(&mut reader, "test", Duration::from_millis(40), &|| false);
            assert!(matches!(result, Err(Reply(408, _))));
        }
    }
}
