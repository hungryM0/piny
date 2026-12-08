use patina_activity::exporter::{ActivityState, MetricsSnapshot};
use std::fmt::Write as _;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;

const CONTENT_TYPE: &str = "Content-Type: text/plain; version=0.0.4; charset=utf-8\r\n";
const MAX_HEADER_BYTES: usize = 8_192;
const MAX_HEADERS: usize = 64;
const MAX_CONNECTIONS: usize = 16;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct MetricsServer<'runtime> {
    runtime: &'runtime Runtime,
    stop: oneshot::Sender<()>,
    task: JoinHandle<io::Result<()>>,
    #[cfg(test)]
    address: SocketAddr,
}

impl<'runtime> MetricsServer<'runtime> {
    pub(super) fn start(
        runtime: &'runtime Runtime,
        address: SocketAddr,
        snapshot: impl Fn() -> MetricsSnapshot + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let listener = runtime.block_on(TcpListener::bind(address))?;
        let (stop, stopping) = oneshot::channel();
        Ok(Self {
            runtime,
            stop,
            #[cfg(test)]
            address: listener.local_addr()?,
            task: runtime.spawn(serve(listener, stopping, Arc::new(snapshot))),
        })
    }

    pub(super) fn shutdown(self) -> io::Result<()> {
        let _ = self.stop.send(());
        self.runtime.block_on(self.task).map_err(io::Error::other)?
    }
}

async fn serve(
    listener: TcpListener,
    mut stopping: oneshot::Receiver<()>,
    snapshot: Arc<impl Fn() -> MetricsSnapshot + Send + Sync + 'static>,
) -> io::Result<()> {
    let mut clients = JoinSet::new();
    let result = loop {
        tokio::select! {
            biased;
            _ = &mut stopping => break Ok(()),
            Some(result) = clients.join_next(), if !clients.is_empty() => {
                if let Err(error) = result {
                    break Err(io::Error::other(error));
                }
            }
            incoming = listener.accept(), if clients.len() < MAX_CONNECTIONS => {
                let stream = match incoming {
                    Ok((stream, _)) => stream,
                    Err(error) if matches!(error.kind(), io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset) => continue,
                    Err(error) => break Err(error),
                };
                let snapshot = Arc::clone(&snapshot);
                clients.spawn(async move {
                    let _ = timeout(REQUEST_TIMEOUT, serve_request(stream, &*snapshot)).await;
                });
            }
        }
    };
    clients.shutdown().await;
    result
}

enum ScrapeRequest {
    Get,
    Head,
    Reject {
        status: &'static str,
        headers: &'static str,
    },
}

const BAD_REQUEST: ScrapeRequest = ScrapeRequest::Reject {
    status: "400 Bad Request",
    headers: "",
};
const HEADERS_TOO_LARGE: ScrapeRequest = ScrapeRequest::Reject {
    status: "431 Request Header Fields Too Large",
    headers: "",
};

async fn read_request(stream: &mut TcpStream) -> io::Result<Option<ScrapeRequest>> {
    let mut buffer = [0; MAX_HEADER_BYTES];
    let mut len = 0;
    while len < buffer.len() {
        let read = stream.read(&mut buffer[len..]).await?;
        if read == 0 {
            return Ok((len > 0).then_some(BAD_REQUEST));
        }
        let previous = len;
        len += read;
        if buffer[previous.saturating_sub(3)..len]
            .windows(4)
            .any(|part| part == b"\r\n\r\n")
        {
            return Ok(Some(parse_request(&buffer[..len])));
        }
    }
    Ok(Some(HEADERS_TOO_LARGE))
}

fn parse_request(buffer: &[u8]) -> ScrapeRequest {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut request = httparse::Request::new(&mut headers);
    match request.parse(buffer) {
        Ok(httparse::Status::Complete(_)) => {}
        Err(httparse::Error::TooManyHeaders) => return HEADERS_TOO_LARGE,
        _ => return BAD_REQUEST,
    }

    if request.version == Some(1) {
        let mut hosts = request
            .headers
            .iter()
            .filter(|header| header.name.eq_ignore_ascii_case("host"));
        if !hosts.next().is_some_and(|header| !header.value.is_empty()) || hosts.next().is_some() {
            return BAD_REQUEST;
        }
    }
    if request.path != Some("/metrics") {
        return ScrapeRequest::Reject {
            status: "404 Not Found",
            headers: "",
        };
    }

    let method = match request.method {
        Some("GET") => ScrapeRequest::Get,
        Some("HEAD") => ScrapeRequest::Head,
        _ => {
            return ScrapeRequest::Reject {
                status: "405 Method Not Allowed",
                headers: "Allow: GET, HEAD\r\n",
            };
        }
    };
    if request.headers.iter().any(|header| {
        header.name.eq_ignore_ascii_case("Transfer-Encoding")
            || (header.name.eq_ignore_ascii_case("Content-Length") && header.value != b"0")
    }) {
        return BAD_REQUEST;
    }
    method
}

async fn serve_request(
    mut stream: TcpStream,
    snapshot: &impl Fn() -> MetricsSnapshot,
) -> io::Result<()> {
    let Some(request) = read_request(&mut stream).await? else {
        return Ok(());
    };
    let (status, headers, body) = match request {
        ScrapeRequest::Get | ScrapeRequest::Head => ("200 OK", CONTENT_TYPE, render(snapshot())),
        ScrapeRequest::Reject { status, headers } => (status, headers, String::new()),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    if matches!(request, ScrapeRequest::Get) {
        stream.write_all(body.as_bytes()).await?;
    }
    stream.shutdown().await
}

fn render(snapshot: MetricsSnapshot) -> String {
    let mut output = String::from(concat!(
        "# HELP patina_app_active_seconds_total 按应用统计的累计有效活动秒数。\n",
        "# TYPE patina_app_active_seconds_total counter\n",
    ));
    for (app, seconds) in snapshot.app_seconds {
        output.push_str("patina_app_active_seconds_total{app=\"");
        for character in app.chars() {
            match character {
                '\\' => output.push_str("\\\\"),
                '"' => output.push_str("\\\""),
                '\n' => output.push_str("\\n"),
                _ => output.push(character),
            }
        }
        writeln!(output, "\"}} {seconds}").unwrap();
    }

    writeln!(
        output,
        concat!(
            "# HELP patina_anonymous_active_seconds_total 匿名应用的累计有效活动秒数。\n",
            "# TYPE patina_anonymous_active_seconds_total counter\n",
            "patina_anonymous_active_seconds_total {}\n",
            "# HELP patina_other_app_active_seconds_total 超出应用序列上限后的累计有效活动秒数。\n",
            "# TYPE patina_other_app_active_seconds_total counter\n",
            "patina_other_app_active_seconds_total {}\n",
            "# HELP patina_activity_state 当前采集状态。当前状态为 1，其余为 0。\n",
            "# TYPE patina_activity_state gauge",
        ),
        snapshot.anonymous_seconds, snapshot.other_seconds
    )
    .unwrap();
    for (state, label) in [
        (ActivityState::Waiting, "waiting"),
        (ActivityState::Active, "active"),
        (ActivityState::Anonymous, "anonymous"),
        (ActivityState::Inactive, "inactive"),
        (ActivityState::Unavailable, "unavailable"),
    ] {
        let present = u8::from(state == snapshot.state);
        writeln!(
            output,
            "patina_activity_state{{state=\"{label}\"}} {present}"
        )
        .unwrap();
    }
    if let Some(timestamp) = snapshot.last_successful_sample_unix_seconds {
        writeln!(
            output,
            concat!(
                "# HELP patina_last_successful_sample_timestamp_seconds 最近一次成功采样的 Unix 时间戳，单位为秒。\n",
                "# TYPE patina_last_successful_sample_timestamp_seconds gauge\n",
                "patina_last_successful_sample_timestamp_seconds {}",
            ),
            timestamp
        )
        .unwrap();
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn scrape(address: SocketAddr, request: &[u8]) -> String {
        let mut client = std::net::TcpStream::connect(address).unwrap();
        client.set_read_timeout(Some(REQUEST_TIMEOUT)).unwrap();
        client.write_all(request).unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn serves_prometheus_scrapes_on_loopback() {
        let runtime = Runtime::new().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let snapshots = Arc::clone(&calls);
        let server = MetricsServer::start(&runtime, "127.0.0.1:0".parse().unwrap(), move || {
            snapshots.fetch_add(1, Ordering::Relaxed);
            MetricsSnapshot {
                app_seconds: BTreeMap::from([(String::from("应用\\\"\n.exe"), 2.5)]),
                anonymous_seconds: 3.0,
                other_seconds: 4.0,
                state: ActivityState::Anonymous,
                last_successful_sample_unix_seconds: Some(1_800_000_000.25),
            }
        })
        .unwrap();

        let response = scrape(
            server.address,
            b"GET /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(headers.contains("\r\nContent-Type: text/plain; version=0.0.4; charset=utf-8\r\n"));
        assert!(headers.ends_with(&format!("\r\nContent-Length: {}", body.len())));
        assert!(body.contains("# TYPE patina_app_active_seconds_total counter\n"));
        assert!(
            body.contains("patina_app_active_seconds_total{app=\"应用\\\\\\\"\\n.exe\"} 2.5\n")
        );
        assert!(body.contains("patina_anonymous_active_seconds_total 3\n"));
        assert!(body.contains("patina_other_app_active_seconds_total 4\n"));
        assert!(body.contains("patina_activity_state{state=\"anonymous\"} 1\n"));
        assert!(body.contains("patina_activity_state{state=\"active\"} 0\n"));
        assert!(body.ends_with("patina_last_successful_sample_timestamp_seconds 1800000000.25\n"));

        let head = scrape(server.address, b"HEAD /metrics HTTP/1.0\r\n\r\n");
        assert_eq!(head, format!("{headers}\r\n\r\n"));
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        server.shutdown().unwrap();
    }

    #[test]
    fn rejects_invalid_requests_without_reading_activity() {
        let runtime = Runtime::new().unwrap();
        let server = MetricsServer::start(&runtime, "127.0.0.1:0".parse().unwrap(), || {
            panic!("rejected requests must not read activity")
        })
        .unwrap();

        let address = server.address;
        let missing = scrape(
            address,
            b"GET /metrics?extra=1 HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        assert!(missing.starts_with("HTTP/1.1 404 Not Found\r\n"));
        let post = scrape(
            address,
            b"POST /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        assert!(post.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"));
        assert!(post.contains("\r\nAllow: GET, HEAD\r\n"));
        let invalid = scrape(
            address,
            b"GET /metrics HTTP/1.1\r\nBroken Header: nope\r\n\r\n",
        );
        assert!(invalid.starts_with("HTTP/1.1 400 Bad Request\r\n"));

        let mut oversized = b"GET /metrics HTTP/1.1\r\nHost: localhost\r\nX-Large: ".to_vec();
        oversized.resize(MAX_HEADER_BYTES, b'x');
        let too_large = scrape(address, &oversized);
        assert!(too_large.starts_with("HTTP/1.1 431 Request Header Fields Too Large\r\n"));
        server.shutdown().unwrap();
    }

    #[test]
    fn waiting_state_has_no_successful_sample_timestamp() {
        let metrics = render(MetricsSnapshot {
            app_seconds: BTreeMap::new(),
            anonymous_seconds: 0.0,
            other_seconds: 0.0,
            state: ActivityState::Waiting,
            last_successful_sample_unix_seconds: None,
        });
        assert!(metrics.contains("patina_activity_state{state=\"waiting\"} 1\n"));
        assert!(!metrics.contains("patina_last_successful_sample_timestamp_seconds"));
    }

    #[test]
    fn closes_partial_requests_during_shutdown() {
        let runtime = Runtime::new().unwrap();
        let server = MetricsServer::start(&runtime, "127.0.0.1:0".parse().unwrap(), || {
            panic!("partial requests must not read activity")
        })
        .unwrap();

        let mut client = std::net::TcpStream::connect(server.address).unwrap();
        client.set_read_timeout(Some(REQUEST_TIMEOUT)).unwrap();
        client.write_all(b"GET /metrics HTTP/1.1\r\n").unwrap();
        server.shutdown().unwrap();

        match client.read(&mut [0]) {
            Ok(0) => {}
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
            result => panic!("expected the connection to close, got {result:?}"),
        }
    }
}
