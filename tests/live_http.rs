#![cfg(feature = "dashboard")]
mod common;

use serde_json::Value;
use std::{sync::Arc, time::Duration};
use switchboard::{
    feed,
    model::{events::Focus, live::LiveView},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
};

async fn get_live(address: std::net::SocketAddr) -> Vec<u8> {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let request = format!("GET /api/live HTTP/1.1\r\nHost: {address}\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    assert!(
        response.starts_with(b"HTTP/1.1 200 OK"),
        "{}",
        String::from_utf8_lossy(&response)
    );
    let body = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    response[body..].to_vec()
}

// The only publisher in this binary: the served bytes are per process.
#[tokio::test]
async fn should_serve_live_json_byte_for_byte_when_api_live_is_requested() {
    let path = common::scratch_dir(format!("switchboard-live-http-{}", std::process::id()))
        .join("live.json");
    let (views, receiver) = watch::channel(Arc::new(LiveView {
        version: 3,
        ..Default::default()
    }));
    let (_focus, focused) = watch::channel(Focus::None);
    let publisher = tokio::spawn(feed::publish(receiver, focused, path.clone()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (queries, _queries) = tokio::sync::mpsc::channel(1);
    let server = tokio::spawn(switchboard::web::serve(listener, queries));
    for version in [3, 4] {
        views.send_replace(Arc::new(LiveView {
            version,
            ..Default::default()
        }));
        let body = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let body = get_live(address).await;
                let json = serde_json::from_slice::<Value>(&body).unwrap_or_default();
                if json["version"] == version {
                    break body;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(body, std::fs::read(&path).unwrap());
        assert!(serde_json::from_slice::<Value>(&body).unwrap()["publisher_pid"].is_u64());
    }
    publisher.abort();
    server.abort();
}
