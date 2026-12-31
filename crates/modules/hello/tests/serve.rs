//! Round-trip test of the module's HTTP-over-Unix-socket server: the same
//! exchange `nastra-web` performs when proxying `/api/v1/modules/hello/...`.

use std::path::PathBuf;

#[tokio::test]
async fn serves_info_over_unix_socket() {
    let dir = tempfile::tempdir().unwrap();
    let sock: PathBuf = dir.path().join("hello.sock");

    let server_sock = sock.clone();
    tokio::spawn(async move {
        nastra_module_hello::serve(server_sock)
            .await
            .expect("server stopped");
    });
    for _ in 0..100 {
        if sock.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(sock.exists(), "socket never appeared");

    // Raw HTTP/1.1 client on the socket, exactly what the core proxy speaks.
    let mut stream = tokio::net::UnixStream::connect(&sock).await.unwrap();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    stream
        .write_all(b"GET /info HTTP/1.1\r\nhost: nastra-module\r\nconnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf).await;
    let text = String::from_utf8_lossy(&buf);
    assert!(text.starts_with("HTTP/1.1 200 OK"), "got: {text}");
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("");
    let json: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(json["id"], "hello");
    assert_eq!(json["api_version"], 1);
}
