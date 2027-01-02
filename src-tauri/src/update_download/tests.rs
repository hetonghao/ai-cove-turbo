use std::time::Duration;

use tauri_plugin_updater::RemoteRelease;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

use super::download_verified;

// 仅保留一次性测试公钥和 Tauri CLI 对下面 20 字节的签名。
const PACKAGE: &[u8] = b"0123456789ABCDEFGHIJ";
const KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDUzRTE2NjhDQzNDQTI1QzYKUldUR0pjckRqR2JoVTR4dlM0dlZYdHdsUGxUWUZSdTYxSk9JZXk2Y1BxR2pWN1R3NkVsR1RXZ3YK";
const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUR0pjckRqR2JoVStyKzZNQ1NFaDg0MW1YdG5BMG4yQlY3QjM2NWMzSHMzSnE0QW5hcFNWMk16UUM3amdDUm41cEdFd1dPdXVzYmNwQk9iSS91VExDa2E2N3RGem8xMWdvPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4ODc3ODI4CWZpbGU6c2FtcGxlLmV4ZQpKekltZ29IVEFTVXArSGt5eVZZcS92amp2VHVzb1dYbDZ0b1BBT3JEcWVzdEZiZWlDNzYzTTVoMm11MjJoS1FZcTI5dEJCNTkvekppRE1xV0VVZmhCZz09Cg==";

const FULL: &str = "200 OK\r\nContent-Length: 20\r\nETag: \"v1\"\r\n\r\n0123456789ABCDEFGHIJ";
const CUT: &str = "200 OK\r\nContent-Length: 20\r\nETag: \"v1\"\r\n\r\n0123456789";
const RESUME: &str = "206 Partial Content\r\nContent-Range: bytes 10-19/20\r\nContent-Length: 10\r\nETag: \"v1\"\r\n\r\nABCDEFGHIJ";

struct Run {
    result: Result<Vec<u8>, String>,
    requests: Vec<String>,
    progress: Vec<u8>,
}

async fn download(responses: &[&str]) -> Run {
    download_with_signature(responses, SIGNATURE).await
}

async fn download_with_signature(responses: &[&str], signature: &str) -> Run {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let _ = rustls::crypto::ring::default_provider().install_default();
    let manifest: RemoteRelease = serde_json::from_value(serde_json::json!({
        "version":"3.0.5",
        "platforms":{"windows-x86_64":{"url":format!("{origin}/update.exe"),"signature":signature}}
    }))
    .unwrap();
    let replies: Vec<_> = responses.iter().map(ToString::to_string).collect();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        for reply in replies {
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut headers = String::new();
            while reader.read_line(&mut headers).await.unwrap() > 0 {
                if headers.ends_with("\r\n\r\n") {
                    break;
                }
            }
            tx.send(headers.to_ascii_lowercase()).unwrap();
            let wire = format!("HTTP/1.1 {reply}");
            let mut socket = reader.into_inner();
            socket.write_all(wire.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        }
    });
    let mut progress = Vec::new();
    let result = tokio::time::timeout(
        Duration::from_secs(15),
        download_verified(
            manifest.download_url("windows-x86_64").unwrap(),
            manifest.signature("windows-x86_64").unwrap(),
            KEY,
            |percent, _| progress.push(percent),
        ),
    )
    .await
    .unwrap();
    server.abort();
    let mut requests = Vec::new();
    while let Ok(request) = rx.try_recv() {
        requests.push(request);
    }
    Run {
        result,
        requests,
        progress,
    }
}

#[tokio::test]
async fn intact_windows_update_verifies_without_a_second_request() {
    let run = download(&[FULL]).await;
    assert_eq!(run.result.unwrap(), PACKAGE);
    assert_eq!(run.requests.len(), 1);
    assert_eq!(run.progress.last(), Some(&99));
}

#[tokio::test]
async fn interrupted_windows_update_resumes_and_verifies_the_whole_package() {
    let run = download(&[CUT, RESUME]).await;
    assert_eq!(run.result.unwrap(), PACKAGE);
    let [first, second] = run.requests.as_slice() else {
        panic!("expected exactly two package requests");
    };
    assert!(!first.contains("range:"));
    assert!(second.contains("\r\nrange: bytes=10-\r\n"));
    assert!(second.contains("\r\nif-range: \"v1\"\r\n"));
    assert!(run.progress.contains(&50));
    assert!(run.progress.is_sorted());
    assert_eq!(run.progress.last(), Some(&99));
}

#[tokio::test]
async fn more_disconnects_and_a_temporary_server_error_keep_the_latest_offset() {
    let cut_again = RESUME.trim_end_matches("FGHIJ");
    let last = "206 Partial Content\r\nContent-Range: bytes 15-19/20\r\nContent-Length: 5\r\nETag: \"v1\"\r\n\r\nFGHIJ";
    let run = download(&[
        CUT,
        cut_again,
        "503 Busy\r\nContent-Length: 0\r\n\r\n",
        last,
    ])
    .await;
    assert_eq!(run.result.unwrap(), PACKAGE);
    assert_eq!(run.requests.len(), 4);
    for request in run.requests.iter().skip(2) {
        assert!(request.contains("\r\nrange: bytes=15-\r\n"));
    }
    assert!(run.progress.contains(&75));
    assert!(run.progress.is_sorted());
}

#[tokio::test]
async fn a_server_ignoring_range_replaces_the_prefix() {
    let run = download(&[CUT, FULL]).await;
    assert_eq!(run.result.unwrap(), PACKAGE);
    assert_eq!(run.requests.len(), 2);
}

#[tokio::test]
async fn a_weak_or_missing_validator_forces_a_fresh_download() {
    for replacement in ["ETag: W/\"v1\"\r\n", ""] {
        let first = CUT.replace("ETag: \"v1\"\r\n", replacement);
        let run = download(&[&first, FULL]).await;
        assert_eq!(run.result.unwrap(), PACKAGE);
        assert!(!run.requests.last().unwrap().contains("range:"));
    }
}

#[tokio::test]
async fn a_changed_validator_or_invalid_range_is_never_appended() {
    for invalid in [
        RESUME.replace("\"v1\"", "\"v2\""),
        RESUME.replace("10-19/20", "9-18/20"),
        RESUME.replace("10-19/20", "10-19/21"),
        "416 Range Not Satisfiable\r\nContent-Range: bytes */20\r\n\r\n".to_owned(),
    ] {
        let run = download(&[CUT, &invalid, FULL]).await;
        assert_eq!(run.result.unwrap(), PACKAGE);
        assert_eq!(run.requests.len(), 3);
        assert!(!run.requests.last().unwrap().contains("range:"));
    }
}

#[tokio::test]
async fn tampered_full_or_resumed_packages_fail_verification_without_network_retries() {
    let bad_full = FULL.replace("ABCDEFGHIJ", "ABCDEFGHI!");
    let bad_tail = RESUME.replace("ABCDEFGHIJ", "ABCDEFGHI!");
    for responses in [vec![bad_full.as_str()], vec![CUT, bad_tail.as_str()]] {
        let run = download(&responses).await;
        assert!(run.result.unwrap_err().contains("签名验证失败"));
        assert_eq!(run.requests.len(), responses.len());
        assert!(!run.progress.contains(&100));
    }
}

#[tokio::test]
async fn invalid_manifest_signature_stops_before_downloading() {
    let run = download_with_signature(&[FULL], "invalid").await;
    assert!(run.result.unwrap_err().contains("签名"));
    assert_eq!(run.requests.len(), 0);
    assert_eq!(run.progress.len(), 0);
}

#[tokio::test]
async fn permanent_rejections_and_oversize_responses_do_not_retry() {
    for invalid in [
        "404 Not Found\r\nContent-Length: 0\r\n\r\n",
        "200 OK\r\nContent-Length: 900000000\r\n\r\n",
        "200 OK\r\nContent-Encoding: gzip\r\n\r\n",
        RESUME,
    ] {
        let run = download(&[invalid, FULL]).await;
        assert!(run.result.is_err());
        assert_eq!(run.requests.len(), 1);
    }
}

#[tokio::test]
async fn repeated_truncation_stops_after_four_retries() {
    let interrupted = RESUME.trim_end_matches("ABCDEFGHIJ");
    let run = download(&[
        CUT,
        interrupted,
        interrupted,
        interrupted,
        interrupted,
        FULL,
    ])
    .await;
    let message = run.result.unwrap_err();
    assert!(
        message.contains("连接") && message.contains("50%"),
        "{message}"
    );
    assert!(!message.contains("http"));
    assert_eq!(run.requests.len(), 5);
    assert_eq!(run.progress.last(), Some(&50));
}
