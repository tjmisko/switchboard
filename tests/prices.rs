#![cfg(feature = "dashboard")]

mod common;

use std::time::Duration;
use switchboard::web::Prices;

#[tokio::test]
async fn should_use_the_configured_price_file_without_fetching() {
    let root = common::scratch_dir(format!("switchboard-prices-source-{}", std::process::id()));
    let file = root.join("prices.json");
    let body = r#"{"data": [{"id": "anthropic/claude-opus-5.5", "pricing": {"prompt": "0.000004", "completion": "0"}}]}"#;
    std::fs::write(&file, body).unwrap();
    let config = root.join("config");
    std::fs::write(&config, format!("prices {}\n", file.display())).unwrap();
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut env = common::env::lock();
    // SAFETY: this binary reads the environment only through std.
    unsafe {
        env.set("SWITCHBOARD_CONFIG", &config);
        env.set("SWITCHBOARD_STATE_DIR", root.join("state"));
        env.remove("SWITCHBOARD_PRICES_URL");
    }
    let prices = Prices::default();
    let loaded = async {
        loop {
            if let Some(catalog) = prices.current() {
                break catalog;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let catalog = tokio::time::timeout(Duration::from_secs(10), loaded)
        .await
        .expect("the file is read");
    assert_eq!(
        catalog.cost_micros("claude-opus-5-5", [1_000_000, 0, 0, 0]),
        Some(4_000_000)
    );
    assert!(
        tokio::time::timeout(Duration::ZERO, upstream.accept())
            .await
            .is_err()
    );
    assert!(!root.join("state").exists());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), body);
    // With a URL on the line the listener is asked, so the check above can fail.
    std::fs::write(
        &config,
        format!("prices http://{}/\n", upstream.local_addr().unwrap()),
    )
    .unwrap();
    assert!(Prices::default().current().is_none());
    assert!(
        tokio::time::timeout(Duration::from_secs(10), upstream.accept())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn should_not_fetch_when_prices_are_off() {
    let root = common::scratch_dir(format!("switchboard-prices-off-{}", std::process::id()));
    let config = root.join("config");
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    std::fs::write(&config, "prices off\n").unwrap();
    let mut env = common::env::lock();
    // SAFETY: this binary reads the environment only through std.
    unsafe {
        env.set("SWITCHBOARD_CONFIG", &config);
        env.set("SWITCHBOARD_STATE_DIR", root.join("state"));
        env.remove("SWITCHBOARD_PRICES_URL");
    }
    assert!(Prices::default().current().is_none());
    assert!(
        tokio::time::timeout(Duration::from_millis(500), upstream.accept())
            .await
            .is_err()
    );
    // The environment wins over the line, and the same listener is asked.
    // SAFETY: as above.
    unsafe {
        env.set(
            "SWITCHBOARD_PRICES_URL",
            format!("http://{}/", upstream.local_addr().unwrap()),
        )
    };
    assert!(Prices::default().current().is_none());
    assert!(
        tokio::time::timeout(Duration::from_secs(10), upstream.accept())
            .await
            .is_ok()
    );
}
