//! HTTP server for the dashboard files and JSON API.

use crate::{
    model::ingest::Query,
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
    sync::{mpsc, oneshot},
};

pub async fn serve(listener: TcpListener, queries: mpsc::Sender<Query>) -> io::Result<()> {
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
        let prices = prices.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ =
                tokio::time::timeout(Duration::from_secs(10), connection(stream, queries, prices))
                    .await;
        });
    }
}

async fn connection(
    mut stream: TcpStream,
    queries: mpsc::Sender<Query>,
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
    let method = first.next().unwrap_or_default();
    let path = first.next().unwrap_or_default();
    if method != "GET" && !(method == "POST" && path.starts_with("/api/nav/")) {
        return respond(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"GET only",
            "",
        )
        .await;
    }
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
        return respond(
            &mut stream,
            "403 Forbidden",
            "text/plain",
            b"unknown host",
            "",
        )
        .await;
    }
    if method == "POST" {
        return nav(&mut stream, path, header("origin"), header("host")).await;
    }
    let bytes = if let Some((kind, bytes)) = asset(path) {
        return respond(&mut stream, "200 OK", kind, bytes, "").await;
    } else if path == "/api/live" {
        crate::feed::written().into_bytes()
    } else if path == "/api/board" {
        tokio::task::spawn_blocking(|| board(&crate::feed::written()))
            .await
            .map_err(io::Error::other)?
            .into_bytes()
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
            crate::waits::summarize(&window, &inputs)
                .to_string()
                .into_bytes()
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
        #[cfg(feature = "attention")]
        let (operator, live) = oneshot::channel();
        queries
            .send(Query {
                window: window.clone(),
                reply,
                #[cfg(feature = "attention")]
                operator: Some(operator),
            })
            .await
            .map_err(io::Error::other)?;
        let mut history = response.await.map_err(io::Error::other)?;
        #[cfg(feature = "attention")]
        let live = live.await.unwrap_or_default();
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
            #[cfg(feature = "attention")]
            let stored = stored.with_live(live);
            let plan = crate::history::read_plan_file(
                &crate::config::history_path(),
                window.start - PLAN_LOOKBACK_MS,
                window.end,
            );
            let settings = crate::pricing::settings();
            view::envelope_priced(
                history,
                &window,
                &stored,
                prices.as_deref(),
                &settings,
                &plan,
            )
            .to_string()
            .into_bytes()
        })
        .await
        .map_err(io::Error::other)?
    } else if path.starts_with("/api/query/") {
        let target = path.to_string();
        let (status, body) = tokio::task::spawn_blocking(move || {
            query_response(&crate::config::history_path(), &target)
        })
        .await
        .map_err(io::Error::other)?
        .unwrap_or((404, crate::history::query::error("not found")));
        return respond(
            &mut stream,
            status_line(status),
            "application/json",
            body.to_string().as_bytes(),
            "",
        )
        .await;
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

fn board(written: &str) -> String {
    use crate::{model::status::Tone, present};
    let feed =
        present::Feed::from_json(&serde_json::from_str(written).unwrap_or(serde_json::Value::Null));
    let cells = present::cells(&feed, &present::Projects::load(), now_ms());
    let attention = cells
        .iter()
        .filter(|cell| !cell.suspended && cell.status.tone() == Tone::Attention)
        .count();
    let sessions: Vec<_> = cells
        .iter()
        .map(|cell| {
            serde_json::json!({"selector": cell.selector, "label": cell.label,
                "status": cell.status.name(), "tone": cell.status.tone().class(),
                "focused": cell.focused, "dim": cell.dim, "tooltip": cell.tooltip})
        })
        .collect();
    serde_json::json!({"up": present::live_owner(&feed).is_some(), "attention": attention,
        "sessions": sessions})
    .to_string()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

async fn nav(stream: &mut TcpStream, path: &str, origin: &str, host: &str) -> io::Result<()> {
    if !same_origin(origin, host) {
        return respond(stream, "403 Forbidden", "text/plain", b"cross-origin", "").await;
    }
    let Some(command) = nav_command(path) else {
        return respond(stream, "404 Not Found", "text/plain", b"not found", "").await;
    };
    let (status, reply) =
        match crate::nav::client(&crate::config::commands_socket(), &command).await {
            Ok(reply) if reply.starts_with("error:") => ("409 Conflict", reply),
            Ok(reply) => ("200 OK", reply),
            Err(error) => ("503 Service Unavailable", error.to_string()),
        };
    respond(
        stream,
        status,
        "text/plain",
        reply.trim_end().as_bytes(),
        "",
    )
    .await
}

/// Any page can make a browser post here, and a page on another site names
/// itself in `Origin`. Only the dashboard's own page is let through.
pub fn same_origin(origin: &str, host: &str) -> bool {
    local_host(host) && origin.strip_prefix("http://") == Some(host)
}

pub fn nav_command(path: &str) -> Option<String> {
    let rest = path.split('?').next()?.strip_prefix("/api/nav/")?;
    if matches!(rest, "attention" | "next" | "prev") {
        return Some(rest.into());
    }
    let selector = percent_decode(rest.strip_prefix("focus/")?, false).ok()?;
    if selector.is_empty() || selector.chars().any(char::is_control) {
        return None;
    }
    Some(format!("focus {selector}"))
}

fn status_line(status: u16) -> &'static str {
    match status {
        200 => "200 OK",
        400 => "400 Bad Request",
        404 => "404 Not Found",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

fn percent_decode(text: &str, plus_is_space: bool) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = text.get(i + 1..i + 3).ok_or("bad percent escape")?;
                out.push(u8::from_str_radix(hex, 16).map_err(|_| "bad percent escape")?);
                i += 3;
            }
            b'+' if plus_is_space => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    let decoded = String::from_utf8(out).map_err(|_| "value is not valid utf-8")?;
    if decoded.contains('\0') {
        return Err("value contains a NUL".into());
    }
    Ok(decoded)
}

fn list_query(query: &str) -> Result<crate::history::query::ListQuery, String> {
    let mut list = crate::history::query::ListQuery::default();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = percent_decode(value, true).map_err(|e| format!("{key}: {e}"))?;
        let number = |name: &str| {
            value
                .parse::<i64>()
                .map_err(|_| format!("{name} must be an integer"))
        };
        match key {
            "v" => {}
            "project" => list.project = Some(value),
            "harness" => list.harness = Some(value),
            "provider" => list.provider = Some(value),
            "status" => list.status = Some(value),
            "after" => list.after = Some(value),
            "since" => list.since = Some(number("since")?),
            "until" => list.until = Some(number("until")?),
            "limit" => {
                list.limit = Some(
                    value
                        .parse::<usize>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("limit must be a positive integer")?,
                )
            }
            _ => return Err(format!("unknown parameter {key:?}")),
        }
    }
    Ok(list)
}

fn query_version(qs: &str) -> Result<u32, String> {
    let mut version = crate::history::query::VERSION;
    for pair in qs.split('&') {
        match pair.split_once('=') {
            Some(("v", "1")) => version = crate::history::query::V1,
            Some(("v", "2")) => version = crate::history::query::VERSION,
            Some(("v", _)) => return Err("v must be 1 or 2".into()),
            _ => {}
        }
    }
    Ok(version)
}

pub fn whoami_response(
    qs: &str,
    lookup: &dyn Fn(Option<i32>) -> Result<serde_json::Value, i32>,
) -> (u16, serde_json::Value) {
    use crate::history::query;
    let bad = |message: &str| (400, query::error_as(query::V1, message));
    let mut pid = None;
    for pair in qs.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key != "pid" {
            return bad(&format!("unknown parameter {key:?}"));
        }
        match value.parse::<i32>().ok().filter(|p| *p > 0) {
            Some(p) => pid = Some(p),
            None => return bad("pid must be a positive integer"),
        }
    }
    let Some(pid) = pid else {
        return bad("pid is required");
    };
    match lookup(Some(pid)) {
        Ok(found) => (200, found),
        Err(crate::query_cli::EXIT_NOT_FOUND) => (
            404,
            query::error_as(query::V1, "not inside a known session"),
        ),
        Err(_) => (
            503,
            query::error_as(query::V1, "Switchboard live view unavailable"),
        ),
    }
}

pub fn query_response(db: &std::path::Path, target: &str) -> Option<(u16, serde_json::Value)> {
    use crate::history::query;
    let rest = target.strip_prefix("/api/query/")?;
    let (route, qs) = rest.split_once('?').unwrap_or((rest, ""));
    if route == "whoami" {
        return Some(whoami_response(qs, &crate::query_cli::whoami_lookup));
    }
    let version = match query_version(qs) {
        Ok(version) => version,
        Err(message) => return Some((400, query::error(message))),
    };
    let bad = |message: String| Some((400, query::error_as(version, message)));
    let session = route.strip_prefix("session/");
    if session.is_none() && route != "list" {
        return Some((404, query::error_as(version, "not found")));
    }
    if session.is_some_and(|id| id.contains('/')) {
        return Some((404, query::error_as(version, "not found")));
    }
    let session = match session.map(|id| percent_decode(id, false)) {
        Some(Ok(id)) if id.is_empty() => return bad("missing session id".into()),
        Some(Ok(id)) => Some(id),
        Some(Err(message)) => return bad(format!("session id: {message}")),
        None => None,
    };
    let list = match session {
        Some(_) => None,
        None => match list_query(qs) {
            Ok(list) => Some(list),
            Err(message) => return bad(message),
        },
    };
    let conn = match query::open_read_only(db) {
        Ok(conn) => conn,
        Err(message) => return Some((503, query::error_as(version, message))),
    };
    let body = match (&session, &list) {
        (Some(id), _) => query::session_stats_cached_as(&conn, id, version),
        (_, Some(list)) => query::list_as(&conn, list, version),
        _ => return None,
    };
    let status = match body["error"].as_str() {
        None => 200,
        Some(message) if message.starts_with("history query failed") => 500,
        Some(_) => 400,
    };
    Some((status, body))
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
pub struct Prices(Arc<std::sync::Mutex<PriceState>>);

impl Prices {
    pub fn current(&self) -> Option<Arc<Catalog>> {
        let now = chrono::Utc::now().timestamp_millis();
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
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
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(catalog) = catalog {
            state.catalog = Some(Arc::new(catalog));
        }
        if done {
            state.fetching = false;
        }
    }

    async fn refresh(self, cold: bool) {
        let settings = tokio::task::spawn_blocking(crate::pricing::settings).await;
        if settings.is_ok_and(|settings| settings.off) {
            return self.publish(None, true);
        }
        let path = crate::pricing::cache_path();
        let url = crate::pricing::source();
        let file = crate::pricing::file(&url).is_some();
        if cold || file {
            let cached = path.clone();
            let catalog = tokio::task::spawn_blocking(move || crate::pricing::load_cached(&cached))
                .await
                .ok()
                .flatten();
            let fresh = catalog.as_ref().is_some_and(|catalog| {
                chrono::Utc::now().timestamp_millis() - catalog.fetched_at <= PRICES_STALE_MS
            });
            self.publish(catalog, fresh || file);
            if fresh || file {
                return;
            }
        }
        if matches!(url.as_str(), "" | "off") {
            return self.publish(None, true);
        }
        let output = tokio::process::Command::new("curl")
            .args([
                "-sSfL",
                "--compressed",
                "--max-time",
                "30",
                "--max-filesize",
                "33554432",
                &url,
            ])
            .kill_on_drop(true)
            .output()
            .await;
        let body = match output {
            Ok(output) if output.status.success() => output.stdout,
            Ok(output) => {
                eprintln!(
                    "switchboard: price fetch failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                );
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
            Some((name, tail)) if tail.is_empty() || tail.strip_prefix(':').is_some_and(port) => {
                name
            }
            _ => "",
        },
        None => match host.rsplit_once(':') {
            Some((name, tail)) if port(tail) => name,
            _ => host,
        },
    };
    name.eq_ignore_ascii_case("localhost")
        || name
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    Some(match path.split('?').next()? {
        "/" | "/index.html" => (
            "text/html; charset=utf-8",
            include_bytes!("../web/index.html"),
        ),
        "/style.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../web/style.css"),
        ),
        "/app.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/dist/app.js"),
        ),
        "/model.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/dist/model.js"),
        ),
        "/backend.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/dist/backend.js"),
        ),
        "/providers.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/dist/providers.js"),
        ),
        "/favicon.svg" => ("image/svg+xml", include_bytes!("../web/favicon.svg")),
        // The retrospective chart: a finished run charted from preserved CSVs (docs/design/dashboard.md).
        "/retro.html" => (
            "text/html; charset=utf-8",
            include_bytes!("../web/retro.html"),
        ),
        "/retro.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../web/retro.css"),
        ),
        "/retro.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/dist/retro.js"),
        ),
        "/retro-model.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/dist/retro-model.js"),
        ),
        "/retro/example.json" => (
            "application/json",
            include_bytes!("../web/retro/example.json"),
        ),
        "/retro/example-model.csv" => (
            "text/csv; charset=utf-8",
            include_bytes!("../web/retro/example-model.csv"),
        ),
        "/retro/example-phase.csv" => (
            "text/csv; charset=utf-8",
            include_bytes!("../web/retro/example-phase.csv"),
        ),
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

#[cfg(test)]
mod asset_tests {
    use super::asset;

    #[test]
    fn should_serve_every_retrospective_asset_when_the_page_loads() {
        for path in [
            "/retro.html",
            "/retro.css",
            "/retro.js",
            "/retro-model.js",
            "/retro/example.json",
            "/retro/example-model.csv",
            "/retro/example-phase.csv",
        ] {
            let (_, bytes) = asset(path).unwrap_or_else(|| panic!("{path} is not served"));
            assert!(!bytes.is_empty(), "{path} is empty");
        }
    }

    #[test]
    fn should_serve_the_page_when_the_url_carries_a_query() {
        assert!(asset("/retro.html?run=example&embed=1").is_some());
    }

    #[test]
    fn should_not_serve_test_files_or_unknown_runs() {
        assert!(asset("/retro-model.test.js").is_none());
        assert!(asset("/retro/other-run.json").is_none());
        assert!(asset("/retro/../web.rs").is_none());
    }

    fn quoted_after<'a>(text: &'a str, marker: &str) -> Vec<&'a str> {
        text.match_indices(marker)
            .filter_map(|(at, _)| {
                let rest = &text[at + marker.len()..];
                rest.find('"').map(|end| &rest[..end])
            })
            .collect()
    }

    #[test]
    fn should_serve_every_module_when_a_page_or_script_imports_it() {
        let mut checked = 0;
        for page in ["/index.html", "/retro.html"] {
            let (_, bytes) = asset(page).unwrap();
            let html = std::str::from_utf8(bytes).unwrap();
            let entries = quoted_after(html, "<script type=\"module\" src=\"");
            assert!(!entries.is_empty(), "{page} loads no module");
            let mut pending: Vec<String> = entries.iter().map(|e| format!("/{e}")).collect();
            let mut seen = std::collections::HashSet::new();
            while let Some(path) = pending.pop() {
                if !seen.insert(path.clone()) {
                    continue;
                }
                let (kind, bytes) = asset(&path).unwrap_or_else(|| panic!("{path} is not served"));
                assert!(
                    kind.starts_with("text/javascript"),
                    "{path} is served as {kind}"
                );
                let script = std::str::from_utf8(bytes).unwrap();
                assert!(!script.contains("require("), "{path} is not an ES module");
                for marker in [" from \"./", "import \"./", "import(\"./"] {
                    pending.extend(quoted_after(script, marker).iter().map(|m| format!("/{m}")));
                }
                checked += 1;
            }
        }
        assert!(checked >= 5, "only {checked} scripts reached");
    }

    #[test]
    fn should_not_serve_typescript_sources_when_the_compiled_scripts_are_served() {
        for path in [
            "/app.ts",
            "/model.ts",
            "/types.ts",
            "/types.js",
            "/dist/app.js",
            "/package.json",
        ] {
            assert!(asset(path).is_none(), "{path} is served");
        }
    }
}
