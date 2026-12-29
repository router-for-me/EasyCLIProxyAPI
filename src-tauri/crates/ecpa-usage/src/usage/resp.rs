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
// LPOP removes records before we see their sizes. Even a full batch of maximum-sized
// messages must fit in the aggregate decoder budget.
pub(super) const SAFE_POP_COUNT: usize = QUEUE_MAX_TOTAL_BULK_BYTES / MAX_BULK_BYTES;
const READ_CHUNK_BYTES: usize = 16 * 1024;
const COMPACT_THRESHOLD_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy)]
struct RespLimits { max_frame_bytes: usize, max_array_length: usize, max_total_bulk_bytes: usize }

const SUBSCRIPTION_LIMITS: RespLimits = RespLimits {
    max_frame_bytes: MAX_BULK_BYTES + MAX_RESP_LINE_BYTES,
    max_array_length: 16,
    max_total_bulk_bytes: MAX_BULK_BYTES + b"message".len() + USAGE_CHANNEL.len(),
};

fn queue_limits(max_array_length: usize) -> RespLimits {
    let max_array_length = max_array_length.min(QUEUE_MAX_ARRAY_LENGTH);
    RespLimits {
        max_frame_bytes: QUEUE_MAX_TOTAL_BULK_BYTES.saturating_add((max_array_length + 1).saturating_mul(MAX_RESP_LINE_BYTES + 3)),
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

pub(super) struct UsageSubscription {
    stream: TcpStream,
    read_buf: ReadBuf,
    // A batch deadline can interrupt a fragmented frame after some bytes have been consumed.
    parser: StreamParser,
}

impl UsageSubscription {
    #[cfg(test)]
    pub(super) async fn connect(port: u16, management_key: &str) -> Result<Self, String> {
        let mut sub = Self::connect_authenticated(port, management_key).await?;
        sub.subscribe(&tokio_util::sync::CancellationToken::new()).await?;
        Ok(sub)
    }

    // Keep ownership of the parser if cancellation races the acknowledgement.
    pub(super) async fn subscribe(&mut self, token: &tokio_util::sync::CancellationToken) -> Result<bool, String> {
        if token.is_cancelled() { return Ok(false); }
        self.send_command(&["SUBSCRIBE", USAGE_CHANNEL]).await?;
        let frame = tokio::select! {
            _ = token.cancelled() => return Ok(false),
            result = timeout(IO_TIMEOUT, self.read_frame()) => result.map_err(|_| "Subscription acknowledgement timed out")??,
        };
        if !is_subscription_ack(&frame) { return Err("CPA did not confirm the usage subscription".into()); }
        Ok(true)
    }

    pub(super) async fn connect_authenticated(port: u16, management_key: &str) -> Result<Self, String> {
        let address = format!("127.0.0.1:{port}");
        let stream = timeout(CONNECT_TIMEOUT, TcpStream::connect(&address)).await
            .map_err(|_| format!("Timed out connecting to CPA usage subscription: {address}"))?
            .map_err(|e| format!("Failed to connect to CPA usage subscription {address}: {e}"))?;
        let mut sub = Self { stream, read_buf: ReadBuf::default(), parser: StreamParser::new(SUBSCRIPTION_LIMITS) };
        sub.send_command(&["AUTH", management_key]).await?;
        match sub.read_frame().await? {
            RespValue::Simple(v) if v.eq_ignore_ascii_case("OK") => Ok(sub),
            RespValue::Error(e) => Err(format!("CPA usage subscription authentication failed: {e}")),
            v => Err(format!("Invalid CPA usage subscription authentication response: {}", v.kind())),
        }
    }

    pub(super) async fn next_message(&mut self) -> Result<String, String> {
        loop {
            let frame = self.receive_frame(false).await?;
            if let Some(payload) = subscription_payload(&frame) { return Ok(payload); }
            if let RespValue::Error(e) = frame { return Err(format!("CPA usage subscription returned an error: {e}")); }
        }
    }

    async fn send_command(&mut self, parts: &[&str]) -> Result<(), String> {
        let mut cmd = format!("*{}\r\n", parts.len()).into_bytes();
        for p in parts {
            cmd.extend_from_slice(format!("${}\r\n{p}\r\n", p.len()).as_bytes());
        }
        timeout(IO_TIMEOUT, self.stream.write_all(&cmd)).await
            .map_err(|_| "Timed out writing CPA usage subscription command".to_string())?
            .map_err(|e| format!("Failed to write CPA usage subscription command: {e}"))
    }

    async fn read_frame(&mut self) -> Result<RespValue, String> {
        self.receive_frame(true).await
    }

    // Drain complete frames already received before releasing the subscription.
    pub(super) fn buffered_messages(&mut self) -> Vec<String> {
        let mut messages = Vec::new();
        while let Ok(Some(frame)) = self.parser.step(&mut self.read_buf) {
            self.parser = StreamParser::new(SUBSCRIPTION_LIMITS);
            if let Some(payload) = subscription_payload(&frame) { messages.push(payload); }
        }
        messages
    }

    // Keep reading the current parser through the unsubscribe acknowledgement.
    // A frame may span both the receive buffer and the socket when storage fails.
    pub(super) async fn finish(mut self) -> (Vec<String>, bool) {
        let mut messages = self.buffered_messages();
        let mut bytes = messages.iter().map(String::len).sum::<usize>();
        let drain = async {
            let _ = self.send_command(&["UNSUBSCRIBE", USAGE_CHANNEL]).await;
            while bytes < QUEUE_MAX_TOTAL_BULK_BYTES {
                let Ok(frame) = self.receive_frame(false).await else { break };
                if matches!(&frame, RespValue::Array(Some(v)) if v.len() >= 2
                    && v[0].text().is_some_and(|s| s.eq_ignore_ascii_case("unsubscribe"))
                    && v[1].text().as_deref() == Some(USAGE_CHANNEL)) { return true; }
                if let Some(raw) = subscription_payload(&frame) {
                    bytes += raw.len();
                    messages.push(raw);
                }
            }
            false
        };
        let confirmed = timeout(Duration::from_secs(2), drain).await.unwrap_or(false);
        (messages, confirmed)
    }

    async fn receive_frame(&mut self, command: bool) -> Result<RespValue, String> {
        loop {
            if let Some(v) = self.parser.step(&mut self.read_buf)? {
                self.parser = StreamParser::new(SUBSCRIPTION_LIMITS);
                return Ok(v);
            }
            if self.parser.frame_bytes.saturating_add(self.read_buf.available().len()) >= self.parser.limits.max_frame_bytes {
                return Err("CPA usage RESP response exceeds the size limit".to_string());
            }
            self.read_buf.data.reserve(READ_CHUNK_BYTES);
            // Only command responses have an idle timeout. Each read restarts it.
            let read = self.stream.read_buf(&mut self.read_buf.data);
            let read = if command {
                timeout(IO_TIMEOUT, read).await.map_err(|_| "Timed out reading CPA usage command response".to_string())?
            } else { read.await }.map_err(|e| format!("Failed to read CPA usage subscription response: {e}"))?;
            if read == 0 { return Err("CPA usage subscription connection was closed".to_string()); }
        }
    }
}

#[derive(Debug)]
pub(super) enum PullError {
    Unavailable(String),
    // Once a pop may have executed, a second transport cannot verify its outcome.
    Uncertain(String),
}

impl PullError {
    pub(super) fn message(self) -> String {
        match self {
            Self::Unavailable(e) => e,
            Self::Uncertain(e) => format!("Usage queue pop could not be confirmed: {e}"),
        }
    }
}

pub(super) async fn pull_usage_queue(
    connection: &mut Option<UsageSubscription>, port: u16, management_key: &str, queue_key: &str,
    token: &tokio_util::sync::CancellationToken,
) -> Result<Vec<String>, PullError> {
    let mut conn = match connection.take() {
        Some(conn) => conn,
        None => tokio::select! {
            _ = token.cancelled() => return Err(PullError::Unavailable("Queue pull cancelled".into())),
            result = UsageSubscription::connect_authenticated(port, management_key) => result.map_err(PullError::Unavailable)?,
        },
    };
    if token.is_cancelled() { return Err(PullError::Unavailable("Queue pull cancelled".into())); }
    let messages = timeout(Duration::from_secs(25), pop(&mut conn, queue_key, SAFE_POP_COUNT)).await
        .map_err(|_| PullError::Uncertain("Queue command exceeded its deadline".into()))??;
    if messages.len() == SAFE_POP_COUNT { *connection = Some(conn); }
    Ok(messages)
}

async fn pop(conn: &mut UsageSubscription, queue_key: &str, count: usize) -> Result<Vec<String>, PullError> {
    if count == 0 || count > QUEUE_MAX_ARRAY_LENGTH {
        return Err(PullError::Unavailable(format!("Invalid queue batch size: {count}")));
    }
    conn.send_command(&["LPOP", queue_key, &count.to_string()]).await.map_err(PullError::Uncertain)?;
    conn.parser = StreamParser::new(queue_limits(count));
    match conn.read_frame().await.map_err(PullError::Uncertain)? {
        RespValue::Array(Some(values)) => values.into_iter()
            .map(|v| v.into_text().ok_or_else(|| PullError::Uncertain("Non-text usage message".into())))
            .collect(),
        RespValue::Bulk(Some(v)) => String::from_utf8(v).map(|s| vec![s]).map_err(|_| PullError::Uncertain("Usage message is not UTF-8".into())),
        RespValue::Array(None) | RespValue::Bulk(None) => Ok(Vec::new()),
        RespValue::Error(e) => Err(PullError::Unavailable(format!("CPA usage queue LPOP failed: {e}"))),
        v => Err(PullError::Uncertain(format!("Invalid CPA usage queue LPOP response: {}", v.kind()))),
    }
}

#[derive(Debug)]
enum RespValue { Simple(String), Error(String), Integer(i64), Bulk(Option<Vec<u8>>), Array(Option<Vec<RespValue>>) }

impl RespValue {
    fn kind(&self) -> &'static str {
        match self { Self::Simple(_) => "simple string", Self::Error(_) => "error", Self::Integer(_) => "integer", Self::Bulk(_) => "bulk string", Self::Array(_) => "array" }
    }
    fn text(&self) -> Option<String> {
        match self { Self::Simple(v) | Self::Error(v) => Some(v.clone()), Self::Bulk(Some(v)) => std::str::from_utf8(v).ok().map(str::to_string), Self::Integer(v) => Some(v.to_string()), _ => None }
    }
    fn into_text(self) -> Option<String> {
        match self { Self::Simple(v) | Self::Error(v) => Some(v), Self::Bulk(Some(v)) => String::from_utf8(v).ok(), Self::Integer(v) => Some(v.to_string()), _ => None }
    }
}

struct ArrayFrame { remaining: usize, items: Vec<RespValue> }
enum ParserState { ExpectValue, BulkBody { data: Vec<u8>, remaining: usize } }
struct StreamParser { limits: RespLimits, frame_bytes: usize, remaining_bulk_bytes: usize, stack: Vec<ArrayFrame>, state: ParserState }

impl StreamParser {
    fn new(limits: RespLimits) -> Self {
        Self { limits, frame_bytes: 0, remaining_bulk_bytes: limits.max_total_bulk_bytes, stack: Vec::new(), state: ParserState::ExpectValue }
    }
    fn account_bytes(&mut self, buf: &mut ReadBuf, count: usize) -> Result<(), String> {
        buf.consume(count);
        self.frame_bytes = self.frame_bytes.saturating_add(count);
        (self.frame_bytes <= self.limits.max_frame_bytes).then_some(()).ok_or_else(|| "CPA usage RESP response exceeds the size limit".to_string())
    }
    fn emit(&mut self, mut value: RespValue) -> Option<RespValue> {
        while let Some(top) = self.stack.last_mut() {
            top.items.push(value);
            top.remaining -= 1;
            if top.remaining == 0 { value = RespValue::Array(Some(self.stack.pop().unwrap().items)); } else { return None; }
        }
        Some(value)
    }
    fn step(&mut self, buf: &mut ReadBuf) -> Result<Option<RespValue>, String> {
        loop {
            match &mut self.state {
                ParserState::BulkBody { data, remaining } => {
                    if *remaining > 0 {
                        let avail = buf.available();
                        if avail.is_empty() { return Ok(None); }
                        let n = avail.len().min(*remaining);
                        data.extend_from_slice(&avail[..n]);
                        *remaining -= n;
                        let need_more = *remaining > 0;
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
                    if self.stack.len() > MAX_NESTING_DEPTH { return Err("CPA usage RESP response nesting is too deep".to_string()); }
                    let avail = buf.available();
                    let Some(&prefix) = avail.first() else { return Ok(None); };
                    match prefix {
                        b'+' | b'-' | b':' => {
                            let Some((end, consumed)) = find_resp_line(avail, 1)? else { return Ok(None); };
                            let text = String::from_utf8(avail[1..end].to_vec()).map_err(|_| "CPA usage RESP text response is not UTF-8".to_string())?;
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
    (rel <= MAX_RESP_LINE_BYTES).then_some(Some((start + rel, start + rel + 2)))
        .ok_or_else(|| "CPA usage RESP line exceeds the size limit".to_string())
}

fn parse_resp_length(value: &[u8]) -> Result<i64, String> {
    std::str::from_utf8(value).map_err(|_| "CPA usage RESP length is not UTF-8".to_string())?
        .parse().map_err(|_| "Invalid CPA usage RESP length".to_string())
}

fn is_subscription_ack(value: &RespValue) -> bool {
    matches!(value, RespValue::Array(Some(v)) if v.len() >= 2
        && v[0].text().is_some_and(|s| s.eq_ignore_ascii_case("subscribe")) && v[1].text().as_deref() == Some(USAGE_CHANNEL))
}

fn subscription_payload(value: &RespValue) -> Option<String> {
    let RespValue::Array(Some(v)) = value else { return None; };
    (v.len() >= 3 && v[0].text().is_some_and(|s| s.eq_ignore_ascii_case("message")) && v[1].text().as_deref() == Some(USAGE_CHANNEL))
        .then(|| v[2].text())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    fn parse_slice(input: &[u8], limits: RespLimits) -> Result<Option<(RespValue, usize)>, String> {
        let (mut buf, mut parser) = (ReadBuf { data: input.to_vec(), pos: 0 }, StreamParser::new(limits));
        Ok(parser.step(&mut buf)?.map(|v| (v, parser.frame_bytes)))
    }

    async fn mock_resp_server(expected_cmd: &'static [u8], reply: Vec<u8>) -> (u16, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut auth = [0u8; 26]; s.read_exact(&mut auth).await.unwrap();
            assert_eq!(&auth, b"*2\r\n$4\r\nAUTH\r\n$6\r\nsecret\r\n");
            s.write_all(b"+OK\r\n").await.unwrap();
            let mut cmd = vec![0u8; expected_cmd.len()]; s.read_exact(&mut cmd).await.unwrap();
            assert_eq!(cmd, expected_cmd);
            s.write_all(&reply).await.unwrap();
        });
        (port, h)
    }

    #[test]
    fn subscription_payload_budget_excludes_channel_and_message_headers() {
        let mut frame = format!("*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n${MAX_BULK_BYTES}\r\n").into_bytes();
        frame.resize(frame.len() + MAX_BULK_BYTES, b'a');
        frame.extend_from_slice(b"\r\n");
        let (value, _) = parse_slice(&frame, SUBSCRIPTION_LIMITS).unwrap().unwrap();
        assert_eq!(subscription_payload(&value).unwrap().len(), MAX_BULK_BYTES);
        assert!(parse_slice(format!("${}\r\n", MAX_BULK_BYTES + 1).as_bytes(), SUBSCRIPTION_LIMITS).is_err());
    }

    #[test]
    fn parses_valid_rejects_oversized_and_streams_chunked_arrays() {
        let input = b"*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n$16\r\n{\"request_id\":1}\r\n";
        let (val, consumed) = parse_slice(input, SUBSCRIPTION_LIMITS).unwrap().unwrap();
        assert_eq!((consumed, subscription_payload(&val).as_deref()), (input.len(), Some("{\"request_id\":1}")));
        assert!(parse_slice(b"*17\r\n", SUBSCRIPTION_LIMITS).unwrap_err().contains("RESP array exceeds the size limit"));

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
        assert_eq!((items.len(), parser.frame_bytes), (count, raw.len()));
        assert_eq!(items.first().and_then(RespValue::text).as_deref(), Some("{\"request_id\":0,\"model\":\"gpt-5\"}"));
        assert_eq!(items.last().and_then(RespValue::text).as_deref(), Some("{\"request_id\":1999,\"model\":\"gpt-5\"}"));
    }

    #[tokio::test]
    async fn interrupted_subscription_read_resumes_the_partial_frame() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let mut sub = UsageSubscription {
            stream,
            read_buf: ReadBuf { data: b"*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n$5\r\nhe".to_vec(), pos: 0 },
            parser: StreamParser::new(SUBSCRIPTION_LIMITS),
        };
        assert!(timeout(Duration::from_millis(10), sub.next_message()).await.is_err());
        assert!(sub.read_buf.available().is_empty());
        server.write_all(b"llo\r\n*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n$4\r\nnext\r\n").await.unwrap();
        assert_eq!(sub.next_message().await.unwrap(), "hello");
        assert_eq!(sub.next_message().await.unwrap(), "next");
    }

    #[tokio::test]
    async fn authenticates_subscribes_and_pulls_queue_batch() {
        let (port, s1) = mock_resp_server(
            b"*2\r\n$9\r\nSUBSCRIBE\r\n$5\r\nusage\r\n",
            b"*3\r\n$9\r\nsubscribe\r\n$5\r\nusage\r\n:1\r\n*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n$16\r\n{\"request_id\":1}\r\n".to_vec(),
        ).await;
        assert_eq!(UsageSubscription::connect(port, "secret").await.unwrap().next_message().await.unwrap(), "{\"request_id\":1}");
        s1.await.unwrap();

        let mut resp = "*17\r\n".to_string();
        for i in 0..17 { let m = format!("{{\"request_id\":{i}}}"); resp.push_str(&format!("${}\r\n{m}\r\n", m.len())); }
        let (port, s2) = mock_resp_server(b"*3\r\n$4\r\nLPOP\r\n$5\r\nusage\r\n$2\r\n17\r\n", resp.into_bytes()).await;
        let mut conn = UsageSubscription::connect_authenticated(port, "secret").await.unwrap();
        let msgs = pop(&mut conn, "usage", 17).await.unwrap();
        assert_eq!((msgs.len(), msgs.first().map(String::as_str), msgs.last().map(String::as_str)), (17, Some("{\"request_id\":0}"), Some("{\"request_id\":16}")));
        s2.await.unwrap();
    }
}
