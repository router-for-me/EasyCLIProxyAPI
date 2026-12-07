use std::time::Duration;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream, time::timeout};

const USAGE_CHANNEL: &str = "usage";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BULK_BYTES: usize = 4 * 1024 * 1024;
const MAX_RESP_LINE_BYTES: usize = 4096;
const MAX_NESTING_DEPTH: usize = 4;
const QUEUE_MAX_ARRAY_LENGTH: usize = 10_000;
const QUEUE_MAX_TOTAL_BULK_BYTES: usize = 16 * 1024 * 1024;
const READ_CHUNK_BYTES: usize = 16 * 1024;
const COMPACT_THRESHOLD_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy)]
struct RespLimits { max_frame_bytes: usize, max_array_length: usize, max_total_bulk_bytes: usize }

const SUBSCRIPTION_LIMITS: RespLimits = RespLimits {
    max_frame_bytes: MAX_BULK_BYTES + MAX_RESP_LINE_BYTES,
    max_array_length: 16,
    max_total_bulk_bytes: MAX_BULK_BYTES,
};

fn queue_limits(max_array_length: usize) -> RespLimits {
    let max_array_length = max_array_length.min(QUEUE_MAX_ARRAY_LENGTH);
    RespLimits {
        max_frame_bytes: QUEUE_MAX_TOTAL_BULK_BYTES
            .saturating_add((max_array_length + 1).saturating_mul(MAX_RESP_LINE_BYTES + 3)),
        max_array_length,
        max_total_bulk_bytes: QUEUE_MAX_TOTAL_BULK_BYTES,
    }
}

#[derive(Default)]
struct ReadBuf { data: Vec<u8>, pos: usize }

impl ReadBuf {
    fn available(&self) -> &[u8] { &self.data[self.pos..] }
    fn consume(&mut self, n: usize) {
        self.pos += n;
        if self.pos >= self.data.len() {
            self.data.clear();
            self.pos = 0;
        } else if self.pos >= COMPACT_THRESHOLD_BYTES && self.pos * 2 >= self.data.len() {
            self.data.drain(..self.pos);
            self.pos = 0;
        }
    }
}

pub(super) struct UsageSubscription { stream: TcpStream, read_buf: ReadBuf }

impl UsageSubscription {
    pub(super) async fn connect(port: u16, management_key: &str) -> Result<Self, String> {
        let mut sub = Self::connect_authenticated(port, management_key).await?;
        sub.send_command(&["SUBSCRIBE", USAGE_CHANNEL]).await?;
        if !is_subscription_ack(&sub.read_frame().await?) {
            return Err("CPA did not confirm the usage subscription".to_string());
        }
        Ok(sub)
    }

    async fn connect_authenticated(port: u16, management_key: &str) -> Result<Self, String> {
        let address = format!("127.0.0.1:{port}");
        let stream = timeout(CONNECT_TIMEOUT, TcpStream::connect(&address)).await
            .map_err(|_| format!("Timed out connecting to CPA usage subscription: {address}"))?
            .map_err(|e| format!("Failed to connect to CPA usage subscription {address}: {e}"))?;
        let mut sub = Self { stream, read_buf: ReadBuf::default() };
        sub.send_command(&["AUTH", management_key]).await?;
        match sub.read_frame().await? {
            RespValue::Simple(v) if v.eq_ignore_ascii_case("OK") => Ok(sub),
            RespValue::Error(e) => Err(format!("CPA usage subscription authentication failed: {e}")),
            v => Err(format!("Invalid CPA usage subscription authentication response: {}", v.kind())),
        }
    }

    pub(super) async fn next_message(&mut self) -> Result<String, String> {
        loop {
            let frame = self.read_frame().await?;
            if let Some(payload) = subscription_payload(&frame) { return Ok(payload); }
            if let RespValue::Error(e) = frame {
                return Err(format!("CPA usage subscription returned an error: {e}"));
            }
        }
    }

    async fn send_command(&mut self, parts: &[&str]) -> Result<(), String> {
        let mut cmd = format!("*{}\r\n", parts.len()).into_bytes();
        for part in parts {
            cmd.extend_from_slice(format!("${}\r\n", part.len()).as_bytes());
            cmd.extend_from_slice(part.as_bytes());
            cmd.extend_from_slice(b"\r\n");
        }
        timeout(IO_TIMEOUT, self.stream.write_all(&cmd)).await
            .map_err(|_| "Timed out writing CPA usage subscription command".to_string())?
            .map_err(|e| format!("Failed to write CPA usage subscription command: {e}"))
    }

    async fn read_frame(&mut self) -> Result<RespValue, String> {
        self.read_frame_with_limits(SUBSCRIPTION_LIMITS).await
    }

    async fn read_frame_with_limits(&mut self, limits: RespLimits) -> Result<RespValue, String> {
        let mut parser = StreamParser::new(limits);
        loop {
            if let Some(value) = parser.step(&mut self.read_buf)? { return Ok(value); }
            if parser.frame_bytes.saturating_add(self.read_buf.available().len()) >= limits.max_frame_bytes {
                return Err("CPA usage RESP response exceeds the size limit".to_string());
            }
            self.read_buf.data.reserve(READ_CHUNK_BYTES);
            let read = timeout(IO_TIMEOUT, self.stream.read_buf(&mut self.read_buf.data)).await
                .map_err(|_| "Timed out reading CPA usage subscription response".to_string())?
                .map_err(|e| format!("Failed to read CPA usage subscription response: {e}"))?;
            if read == 0 {
                return Err("CPA usage subscription connection was closed".to_string());
            }
        }
    }
}

pub(super) async fn pull_usage_queue(
    port: u16, management_key: &str, queue_key: &str, count: usize,
) -> Result<Vec<String>, String> {
    if count == 0 || count > QUEUE_MAX_ARRAY_LENGTH {
        return Err(format!("CPA usage queue batch size must be between 1..={QUEUE_MAX_ARRAY_LENGTH}"));
    }
    let mut conn = UsageSubscription::connect_authenticated(port, management_key).await?;
    let count_arg = count.to_string();
    conn.send_command(&["LPOP", queue_key, &count_arg]).await?;
    match conn.read_frame_with_limits(queue_limits(count)).await? {
        RespValue::Array(Some(values)) => values.into_iter()
            .map(|v| v.into_text().ok_or_else(|| "CPA usage queue contains a non-text message".to_string()))
            .collect(),
        RespValue::Bulk(Some(v)) => String::from_utf8(v)
            .map(|s| vec![s]).map_err(|_| "CPA usage queue message is not UTF-8".to_string()),
        RespValue::Array(None) | RespValue::Bulk(None) => Ok(Vec::new()),
        RespValue::Error(e) => Err(format!("CPA usage queue LPOP failed: {e}")),
        v => Err(format!("Invalid CPA usage queue LPOP response: {}", v.kind())),
    }
}

#[derive(Debug)]
enum RespValue { Simple(String), Error(String), Integer(i64), Bulk(Option<Vec<u8>>), Array(Option<Vec<RespValue>>) }

impl RespValue {
    fn kind(&self) -> &'static str {
        match self {
            Self::Simple(_) => "simple string",
            Self::Error(_) => "error",
            Self::Integer(_) => "integer",
            Self::Bulk(_) => "bulk string",
            Self::Array(_) => "array",
        }
    }
    fn text(&self) -> Option<String> {
        match self {
            Self::Simple(v) | Self::Error(v) => Some(v.clone()),
            Self::Bulk(Some(v)) => String::from_utf8(v.clone()).ok(),
            Self::Integer(v) => Some(v.to_string()),
            Self::Bulk(None) | Self::Array(_) => None,
        }
    }
    fn into_text(self) -> Option<String> {
        match self {
            Self::Simple(v) | Self::Error(v) => Some(v),
            Self::Bulk(Some(v)) => String::from_utf8(v).ok(),
            Self::Integer(v) => Some(v.to_string()),
            Self::Bulk(None) | Self::Array(_) => None,
        }
    }
}

struct ArrayFrame { remaining: usize, items: Vec<RespValue> }
enum ParserState { ExpectValue, BulkBody { data: Vec<u8>, remaining: usize } }

struct StreamParser {
    limits: RespLimits,
    frame_bytes: usize,
    remaining_bulk_bytes: usize,
    stack: Vec<ArrayFrame>,
    state: ParserState,
}

impl StreamParser {
    fn new(limits: RespLimits) -> Self {
        Self { limits, frame_bytes: 0, remaining_bulk_bytes: limits.max_total_bulk_bytes, stack: Vec::new(), state: ParserState::ExpectValue }
    }

    fn account_bytes(&mut self, buf: &mut ReadBuf, count: usize) -> Result<(), String> {
        buf.consume(count);
        self.frame_bytes = self.frame_bytes.saturating_add(count);
        if self.frame_bytes > self.limits.max_frame_bytes {
            return Err("CPA usage RESP response exceeds the size limit".to_string());
        }
        Ok(())
    }

    fn emit(&mut self, mut value: RespValue) -> Option<RespValue> {
        while let Some(top) = self.stack.last_mut() {
            top.items.push(value);
            top.remaining -= 1;
            if top.remaining == 0 {
                value = RespValue::Array(Some(self.stack.pop().unwrap().items));
            } else {
                return None;
            }
        }
        Some(value)
    }

    fn step(&mut self, buf: &mut ReadBuf) -> Result<Option<RespValue>, String> {
        loop {
            match &mut self.state {
                ParserState::BulkBody { data, remaining } => {
                    let take = if *remaining > 0 {
                        let avail = buf.available();
                        if avail.is_empty() { return Ok(None); }
                        let n = avail.len().min(*remaining);
                        data.extend_from_slice(&avail[..n]);
                        *remaining -= n;
                        Some((n, *remaining > 0))
                    } else { None };
                    if let Some((n, need_more)) = take {
                        self.account_bytes(buf, n)?;
                        if need_more { return Ok(None); }
                    }
                    let avail = buf.available();
                    if avail.len() < 2 { return Ok(None); }
                    if &avail[..2] != b"\r\n" { return Err("Invalid CPA usage RESP string terminator".to_string()); }
                    self.account_bytes(buf, 2)?;
                    let ParserState::BulkBody { data, .. } = std::mem::replace(&mut self.state, ParserState::ExpectValue) else { unreachable!() };
                    if let Some(frame) = self.emit(RespValue::Bulk(Some(data))) { return Ok(Some(frame)); }
                }
                ParserState::ExpectValue => {
                    if self.stack.len() > MAX_NESTING_DEPTH {
                        return Err("CPA usage RESP response nesting is too deep".to_string());
                    }
                    let avail = buf.available();
                    let Some(&prefix) = avail.first() else { return Ok(None); };
                    match prefix {
                        b'+' | b'-' | b':' => {
                            let Some((end, consumed)) = find_resp_line(avail, 1)? else { return Ok(None); };
                            let text = String::from_utf8(avail[1..end].to_vec())
                                .map_err(|_| "CPA usage RESP text response is not UTF-8".to_string())?;
                            self.account_bytes(buf, consumed)?;
                            let val = match prefix {
                                b'+' => RespValue::Simple(text),
                                b'-' => RespValue::Error(text),
                                _ => RespValue::Integer(text.parse().map_err(|_| "Invalid CPA usage RESP integer response".to_string())?),
                            };
                            if let Some(frame) = self.emit(val) { return Ok(Some(frame)); }
                        }
                        b'$' => {
                            let Some((end, hdr)) = find_resp_line(avail, 1)? else { return Ok(None); };
                            let len = parse_resp_length(&avail[1..end])?;
                            self.account_bytes(buf, hdr)?;
                            if len < 0 {
                                if let Some(frame) = self.emit(RespValue::Bulk(None)) { return Ok(Some(frame)); }
                                continue;
                            }
                            let len = usize::try_from(len).map_err(|_| "Invalid CPA usage RESP string length".to_string())?;
                            if len > MAX_BULK_BYTES { return Err("CPA usage RESP string exceeds the size limit".to_string()); }
                            if len > self.remaining_bulk_bytes { return Err("CPA usage RESP response exceeds the total string size limit".to_string()); }
                            self.remaining_bulk_bytes -= len;
                            if self.frame_bytes.saturating_add(len).saturating_add(2) > self.limits.max_frame_bytes {
                                return Err("CPA usage RESP response exceeds the size limit".to_string());
                            }
                            let avail = buf.available();
                            if avail.len() >= len + 2 {
                                if &avail[len..len + 2] != b"\r\n" { return Err("Invalid CPA usage RESP string terminator".to_string()); }
                                let data = avail[..len].to_vec();
                                self.account_bytes(buf, len + 2)?;
                                if let Some(frame) = self.emit(RespValue::Bulk(Some(data))) { return Ok(Some(frame)); }
                            } else {
                                let take = avail.len().min(len);
                                let mut data = Vec::with_capacity(len);
                                data.extend_from_slice(&avail[..take]);
                                self.account_bytes(buf, take)?;
                                self.state = ParserState::BulkBody { data, remaining: len - take };
                            }
                        }
                        b'*' => {
                            let Some((end, consumed)) = find_resp_line(avail, 1)? else { return Ok(None); };
                            let len = parse_resp_length(&avail[1..end])?;
                            self.account_bytes(buf, consumed)?;
                            if len < 0 {
                                if let Some(frame) = self.emit(RespValue::Array(None)) { return Ok(Some(frame)); }
                                continue;
                            }
                            let len = usize::try_from(len).map_err(|_| "Invalid CPA usage RESP array length".to_string())?;
                            if len > self.limits.max_array_length { return Err("CPA usage RESP array exceeds the size limit".to_string()); }
                            if len == 0 {
                                if let Some(frame) = self.emit(RespValue::Array(Some(Vec::new()))) { return Ok(Some(frame)); }
                            } else {
                                self.stack.push(ArrayFrame { remaining: len, items: Vec::with_capacity(len.min(1024)) });
                            }
                        }
                        _ => return Err("Invalid CPA usage RESP response type".to_string()),
                    }
                }
            }
        }
    }
}

fn find_resp_line(input: &[u8], start: usize) -> Result<Option<(usize, usize)>, String> {
    let Some(rem) = input.get(start..) else { return Ok(None); };
    let scan = rem.len().min(MAX_RESP_LINE_BYTES + 2);
    let Some(rel) = rem[..scan].windows(2).position(|p| p == b"\r\n") else {
        if rem.len() > MAX_RESP_LINE_BYTES + 1 { return Err("CPA usage RESP line exceeds the size limit".to_string()); }
        return Ok(None);
    };
    if rel > MAX_RESP_LINE_BYTES { return Err("CPA usage RESP line exceeds the size limit".to_string()); }
    Ok(Some((start + rel, start + rel + 2)))
}

fn parse_resp_length(value: &[u8]) -> Result<i64, String> {
    std::str::from_utf8(value).map_err(|_| "CPA usage RESP length is not UTF-8".to_string())?
        .parse::<i64>().map_err(|_| "Invalid CPA usage RESP length".to_string())
}

fn is_subscription_ack(value: &RespValue) -> bool {
    matches!(value, RespValue::Array(Some(v)) if v.len() >= 2
        && v[0].text().is_some_and(|s| s.eq_ignore_ascii_case("subscribe"))
        && v[1].text().as_deref() == Some(USAGE_CHANNEL))
}

fn subscription_payload(value: &RespValue) -> Option<String> {
    let RespValue::Array(Some(v)) = value else { return None; };
    (v.len() >= 3 && v[0].text().is_some_and(|s| s.eq_ignore_ascii_case("message"))
        && v[1].text().as_deref() == Some(USAGE_CHANNEL))
        .then(|| v[2].text())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    fn parse_slice(input: &[u8], limits: RespLimits) -> Result<Option<(RespValue, usize)>, String> {
        let mut buf = ReadBuf { data: input.to_vec(), pos: 0 };
        let mut parser = StreamParser::new(limits);
        Ok(parser.step(&mut buf)?.map(|v| (v, parser.frame_bytes)))
    }

    #[test]
    fn parses_usage_subscription_message() {
        let input = b"*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n$16\r\n{\"request_id\":1}\r\n";
        let (val, consumed) = parse_slice(input, SUBSCRIPTION_LIMITS).unwrap().unwrap();
        assert_eq!(consumed, input.len());
        assert_eq!(subscription_payload(&val).as_deref(), Some("{\"request_id\":1}"));
    }

    #[test]
    fn rejects_oversized_arrays() {
        assert!(parse_slice(b"*17\r\n", SUBSCRIPTION_LIMITS).unwrap_err().contains("RESP array exceeds the size limit"));
    }

    #[test]
    fn streams_large_chunked_array_in_linear_time() {
        let count = 2_000;
        let mut raw = format!("*{count}\r\n").into_bytes();
        for i in 0..count {
            let msg = format!("{{\"request_id\":{i},\"model\":\"gpt-5\"}}");
            raw.extend_from_slice(format!("${}\r\n{msg}\r\n", msg.len()).as_bytes());
        }
        let (mut buf, mut parser, mut result) = (ReadBuf::default(), StreamParser::new(queue_limits(count)), None);
        for chunk in raw.chunks(17) {
            buf.data.extend_from_slice(chunk);
            if let Some(frame) = parser.step(&mut buf).unwrap() { result = Some(frame); }
        }
        let RespValue::Array(Some(items)) = result.expect("complete streamed frame") else { panic!() };
        assert_eq!(items.len(), count);
        assert_eq!(items.first().and_then(RespValue::text).as_deref(), Some("{\"request_id\":0,\"model\":\"gpt-5\"}"));
        assert_eq!(items.last().and_then(RespValue::text).as_deref(), Some("{\"request_id\":1999,\"model\":\"gpt-5\"}"));
        assert_eq!(parser.frame_bytes, raw.len());
    }

    #[tokio::test]
    async fn authenticates_subscribes_and_receives_usage_payload() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut auth = [0u8; 26]; s.read_exact(&mut auth).await.unwrap();
            assert_eq!(&auth, b"*2\r\n$4\r\nAUTH\r\n$6\r\nsecret\r\n");
            s.write_all(b"+OK\r\n").await.unwrap();
            let mut sub = [0u8; 30]; s.read_exact(&mut sub).await.unwrap();
            assert_eq!(&sub, b"*2\r\n$9\r\nSUBSCRIBE\r\n$5\r\nusage\r\n");
            s.write_all(b"*3\r\n$9\r\nsubscribe\r\n$5\r\nusage\r\n:1\r\n*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n$16\r\n{\"request_id\":1}\r\n").await.unwrap();
        });
        let mut sub = UsageSubscription::connect(port, "secret").await.unwrap();
        assert_eq!(sub.next_message().await.unwrap(), "{\"request_id\":1}");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn authenticates_and_pulls_usage_queue_batch() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut auth = [0u8; 26]; s.read_exact(&mut auth).await.unwrap();
            assert_eq!(&auth, b"*2\r\n$4\r\nAUTH\r\n$6\r\nsecret\r\n");
            s.write_all(b"+OK\r\n").await.unwrap();
            let mut pop = [0u8; 33]; s.read_exact(&mut pop).await.unwrap();
            assert_eq!(&pop, b"*3\r\n$4\r\nLPOP\r\n$5\r\nusage\r\n$2\r\n17\r\n");
            let mut resp = "*17\r\n".to_string();
            for i in 0..17 {
                let m = format!("{{\"request_id\":{i}}}");
                resp.push_str(&format!("${}\r\n{m}\r\n", m.len()));
            }
            s.write_all(resp.as_bytes()).await.unwrap();
        });
        let msgs = pull_usage_queue(port, "secret", "usage", 17).await.unwrap();
        assert_eq!(msgs.len(), 17);
        assert_eq!(msgs.first().map(String::as_str), Some("{\"request_id\":0}"));
        assert_eq!(msgs.last().map(String::as_str), Some("{\"request_id\":16}"));
        server.await.unwrap();
    }
}
