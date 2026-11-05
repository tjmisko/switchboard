use crate::{
    ingest::Query,
    live::LiveView,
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
    loop {
        let permit = limit
            .clone()
            .acquire_owned()
            .await
            .map_err(io::Error::other)?;
        let (stream, _) = listener.accept().await?;
        let queries = queries.clone();
        let views = views.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ =
                tokio::time::timeout(Duration::from_secs(10), connection(stream, queries, views))
                    .await;
        });
    }
}

async fn connection(
    mut stream: TcpStream,
    queries: mpsc::Sender<Query>,
    views: watch::Receiver<Arc<LiveView>>,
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
    let bytes = if path == "/" {
        return respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            include_bytes!("../web/index.html"),
            "",
        )
        .await;
    } else if path == "/api/live" {
        let view = views.borrow().clone();
        view.json().to_string().into_bytes()
    } else if path == "/api/settings" {
        serde_json::json!({"timezone": chrono::Local::now().offset().to_string(), "poll_ms": 3000})
            .to_string()
            .into_bytes()
    } else if path.starts_with("/api/timeline?day=") {
        let Some(window) = Window::local(path.trim_start_matches("/api/timeline?day=")) else {
            return respond(
                &mut stream,
                "400 Bad Request",
                "text/plain",
                b"day must be YYYY-MM-DD",
                "",
            )
            .await;
        };
        let (reply, response) = oneshot::channel();
        queries
            .send(Query {
                window: window.clone(),
                reply,
            })
            .await
            .map_err(io::Error::other)?;
        let history = response.await.map_err(io::Error::other)?;
        tokio::task::spawn_blocking(move || {
            view::envelope(history, &window).to_string().into_bytes()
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
