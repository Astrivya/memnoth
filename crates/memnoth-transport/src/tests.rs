use super::*;

#[tokio::test]
async fn bind_and_connect() {
    let path = std::env::temp_dir().join(format!(
        "memnoth-transport-test-{}-{}.sock",
        std::process::id(),
        memnoth_now_ms()
    ));
    let listener = Listener::bind(&path).await.expect("bind");
    let connect_path = path.clone();
    let client = tokio::spawn(async move { Stream::connect(&connect_path).await });
    let (_stream, _peer) = listener.accept().await.expect("accept");
    client
        .await
        .expect("join")
        .expect("a client must reach the endpoint its path names");
}

fn memnoth_now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}
