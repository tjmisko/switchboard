use crate::{
    model::ingest::Query,
    model::live::LiveView,
    pricing::Catalog,
    view::{self, Window},
};
use std::{
    hash::{Hash, Hasher},
    io::{self, Write},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, watch},
};

pub async fn serve(
    listener: TcpListener,
    queries: mpsc::Sender<Query>,
    views: watch::Receiver<Arc<LiveView>>,
) -> io::Result<()> {
    let limit = Arc::new(tokio::sync::Semaphore::new(16));
    let prices = Prices::default();
    loop {
        let permit = limit
            .clone()
            .acquire_owned()
            .await
            .map_err(io::Error::other)?;
        let (stream, _) = listener.accept().await?;
        let queries = queries.clone();
        let views = views.clone();
        let prices = prices.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ = tokio::time::timeout(
                Duration::from_secs(10),
                connection(stream, queries, views, prices),
            )
            .await;
        });
    }
}

async fn connection(
    mut stream: TcpStream,
    queries: mpsc::Sender<Query>,
    views: watch::Receiver<Arc<LiveView>>,
    prices: Prices,
) -> io::Result<()> {
    let mut request = Vec::new();
    loop {
        let mut buf = [0; 1024];
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        request.extend(&buf[..n]);
        if request.len() > 8192 {
            return Ok(());
        }
        if request.windows(4).any(|b| b == b"\r\n\r\n") {
            break;
        }
    }
    let request = std::str::from_utf8(&request).map_err(io::Error::other)?;
    let mut lines = request.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split_whitespace();
    if first.next() != Some("GET") {
        return respond(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"GET only",
            "",
        )
        .await;
    }
    let path = first.next().unwrap_or_default();
    let headers: Vec<_> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim()))
        .collect();
    let header = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| *v)
            .unwrap_or_default()
    };
    if !local_host(header("host")) {
        return respond(&mut stream, "403 Forbidden", "text/plain", b"unknown host", "").await;
    }
    let bytes = if let Some((kind, bytes)) = asset(path) {
        return respond(&mut stream, "200 OK", kind, bytes, "").await;
    } else if path == "/api/live" {
        let view = views.borrow().clone();
        view.json().to_string().into_bytes()
    } else if path == "/api/settings" {
        let settings = tokio::task::spawn_blocking(crate::config::dashboard_settings)
            .await
            .map_err(io::Error::other)?;
        match settings {
            Ok(settings) => settings.to_string().into_bytes(),
            Err(error) => {
                return respond(
                    &mut stream,
                    "500 Internal Server Error",
                    "text/plain",
                    error.to_string().as_bytes(),
                    "",
                )
                .await;
            }
        }
    } else if path == "/api/summaries" {
        tokio::task::spawn_blocking(|| crate::summary::served(&crate::summary::dir()))
            .await
            .map_err(io::Error::other)?
            .to_string()
            .into_bytes()
    } else if let Some(query) = path.strip_prefix("/api/waits?") {
        let window = match Window::from_query_within(
            query,
            view::MAX_WAITS_WINDOW_MS,
            "window must be positive and at most 31 days",
        ) {
            Ok(window) => window,
            Err(message) => {
                return respond(
                    &mut stream,
                    "400 Bad Request",
                    "text/plain",
                    message.as_bytes(),
                    "",
                )
                .await;
            }
        };
        tokio::task::spawn_blocking(move || {
            let inputs = crate::history::read_wait_inputs_file(
                &crate::config::history_path(),
                window.start,
                window.end,
            );
            crate::waits::summarize(&window, &inputs).to_string().into_bytes()
        })
        .await
        .map_err(io::Error::other)?
    } else if let Some(query) = path.strip_prefix("/api/timeline?") {
        let window = match Window::from_query(query) {
            Ok(window) => window,
            Err(message) => {
                return respond(
                    &mut stream,
                    "400 Bad Request",
                    "text/plain",
                    message.as_bytes(),
                    "",
                )
                .await;
            }
        };
        let (reply, response) = oneshot::channel();
        queries
            .send(Query {
                window: window.clone(),
                reply,
            })
            .await
            .map_err(io::Error::other)?;
        let mut history = response.await.map_err(io::Error::other)?;
        let prices = prices.current();
        tokio::task::spawn_blocking(move || {
            history.usage = crate::history::read_usage_file(
                &crate::config::history_path(),
                window.start,
                window.end,
            );
            let stored = crate::history::read_stored_file(
                &crate::config::history_path(),
                window.start,
                window.end,
            );
            let plan = crate::history::read_plan_file(
                &crate::config::history_path(),
                window.start - PLAN_LOOKBACK_MS,
                window.end,
            );
            view::envelope_priced(history, &window, &stored, prices.as_deref(), &plan)
                .to_string()
                .into_bytes()
        })
        .await
        .map_err(io::Error::other)?
    } else {
        return respond(&mut stream, "404 Not Found", "text/plain", b"not found", "").await;
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    let etag = format!("\"{:016x}\"", hasher.finish());
    if header("if-none-match") == etag {
        return respond(
            &mut stream,
            "304 Not Modified",
            "application/json",
            b"",
            &format!("ETag: {etag}\r\n"),
        )
        .await;
    }
    let gzip = header("accept-encoding")
        .split(',')
        .any(|s| s.trim() == "gzip");
    let extra = format!(
        "ETag: {etag}\r\nVary: Accept-Encoding\r\n{}",
        if gzip {
            "Content-Encoding: gzip\r\n"
        } else {
            ""
        }
    );
    let bytes = if gzip {
        tokio::task::spawn_blocking(move || -> io::Result<Vec<u8>> {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(&bytes)?;
            encoder.finish()
        })
        .await
        .map_err(io::Error::other)??
    } else {
        bytes
    };
    respond(&mut stream, "200 OK", "application/json", &bytes, &extra).await
}

const PLAN_LOOKBACK_MS: i64 = 24 * 60 * 60 * 1000;
const PRICES_STALE_MS: i64 = 6 * 60 * 60 * 1000;
const PRICES_RETRY_MS: i64 = 10 * 60 * 1000;

#[derive(Default)]
struct PriceState {
    catalog: Option<Arc<Catalog>>,
    attempted_at: i64,
    fetching: bool,
}

#[derive(Clone, Default)]
struct Prices(Arc<std::sync::Mutex<PriceState>>);

impl Prices {
    fn current(&self) -> Option<Arc<Catalog>> {
        let now = chrono::Utc::now().timestamp_millis();
        let mut state = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let stale = state
            .catalog
            .as_ref()
            .is_none_or(|catalog| now - catalog.fetched_at > PRICES_STALE_MS);
        if stale && !state.fetching && now - state.attempted_at > PRICES_RETRY_MS {
            state.fetching = true;
            state.attempted_at = now;
            tokio::spawn(self.clone().refresh(state.catalog.is_none()));
        }
        state.catalog.clone()
    }

    fn publish(&self, catalog: Option<Catalog>, done: bool) {
        let mut state = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(catalog) = catalog {
            state.catalog = Some(Arc::new(catalog));
        }
        if done {
            state.fetching = false;
        }
    }

    async fn refresh(self, cold: bool) {
        let path = crate::config::state_dir().join("openrouter-models.json");
        if cold {
            let cached = path.clone();
            let catalog = tokio::task::spawn_blocking(move || {
                let modified = std::fs::metadata(&cached).ok()?.modified().ok()?;
                let at = chrono::DateTime::<chrono::Utc>::from(modified).timestamp_millis();
                let body = serde_json::from_slice(&std::fs::read(&cached).ok()?).ok()?;
                Catalog::parse(&body, at)
            })
            .await
            .ok()
            .flatten();
            let fresh = catalog.as_ref().is_some_and(|catalog| {
                chrono::Utc::now().timestamp_millis() - catalog.fetched_at <= PRICES_STALE_MS
            });
            self.publish(catalog, fresh);
            if fresh {
                return;
            }
        }
        let url = std::env::var("SWITCHBOARD_PRICES_URL")
            .unwrap_or_else(|_| crate::pricing::OPENROUTER_MODELS.into());
        if url.is_empty() {
            return self.publish(None, true);
        }
        let output = tokio::process::Command::new("curl")
            .args(["-sSfL", "--compressed", "--max-time", "30", "--max-filesize", "33554432", &url])
            .kill_on_drop(true)
            .output()
            .await;
        let body = match output {
            Ok(output) if output.status.success() => output.stdout,
            Ok(output) => {
                eprintln!("switchboard: price fetch failed: {}", String::from_utf8_lossy(&output.stderr).trim());
                return self.publish(None, true);
            }
            Err(error) => {
                eprintln!("switchboard: price fetch failed: curl: {error}");
                return self.publish(None, true);
            }
        };
        let now = chrono::Utc::now().timestamp_millis();
        let catalog = serde_json::from_slice(&body)
            .ok()
            .and_then(|value| Catalog::parse(&value, now));
        if catalog.is_none() {
            eprintln!("switchboard: price fetch returned no usable prices");
            return self.publish(None, true);
        }
        let _ = tokio::task::spawn_blocking(move || {
            let _ = std::fs::create_dir_all(path.parent()?);
            crate::config::atomic(&path, &body).ok()
        })
        .await;
        self.publish(catalog, true);
    }
}

/// A page on another site can point its own name at 127.0.0.1 and read this server from a
/// browser. Its requests carry that name in `Host`, so only loopback names are answered.
pub fn local_host(host: &str) -> bool {
    let port = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    let name = match host.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((name, tail)) if tail.is_empty() || tail.strip_prefix(':').is_some_and(port) => name,
            _ => "",
        },
        None => match host.rsplit_once(':') {
            Some((name, tail)) if port(tail) => name,
            _ => host,
        },
    };
    name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    Some(match path.split('?').next()? {
        "/" | "/index.html" => (
            "text/html; charset=utf-8",
            include_bytes!("../web/index.html"),
        ),
        "/states.html" => (
            "text/html; charset=utf-8",
            include_bytes!("../web/states.html"),
        ),
        "/style.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../web/style.css"),
        ),
        "/states.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../web/states.css"),
        ),
        "/app.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/app.js"),
        ),
        "/model.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/model.js"),
        ),
        "/backend.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/backend.js"),
        ),
        "/states.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/states.js"),
        ),
        "/states-model.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/states-model.js"),
        ),
        "/favicon.svg" => ("image/svg+xml", include_bytes!("../web/favicon.svg")),
        _ => return None,
    })
}

async fn respond(
    stream: &mut TcpStream,
    status: &str,
    kind: &str,
    bytes: &[u8],
    extra: &str,
) -> io::Result<()> {
    stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\n{extra}\r\n", bytes.len()).as_bytes()).await?;
    stream.write_all(bytes).await
}
