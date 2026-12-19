//! 更新下载：进度、断点续传、取消与校验，服务端是支持 `Range` 的本机模拟服务

use std::sync::{Arc, Mutex};

use shotpoet_core::update::Asset;
use shotpoet_core::update_install::{CancelFlag, Downloader, Error, Progress, file_sha256};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

struct Server {
    base: String,
    /// 每次请求的 `Range` 请求头
    ranges: Arc<Mutex<Vec<Option<String>>>>,
}

/// `honor_range` 为 false 时忽略 `Range`，总是返回完整内容
async fn serve(body: Vec<u8>, honor_range: bool) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let ranges = Arc::new(Mutex::new(Vec::new()));
    let seen = ranges.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            let body = body.clone();
            let seen = seen.clone();

            tokio::spawn(async move {
                let mut buffer = vec![0u8; 8192];
                let read = stream.read(&mut buffer).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buffer[..read]).to_ascii_lowercase();
                let range = head
                    .lines()
                    .find_map(|line| line.strip_prefix("range: bytes="))
                    .and_then(|value| value.trim().strip_suffix('-'))
                    .and_then(|value| value.parse::<usize>().ok());

                seen.lock().unwrap().push(range.map(|start| format!("bytes={start}-")));

                let (status, slice) = match range {
                    Some(start) if honor_range && start <= body.len() => ("206 Partial Content", &body[start..]),
                    _ => ("200 OK", &body[..]),
                };

                let response = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", slice.len());
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.write_all(slice).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    Server { base, ranges }
}

fn payload() -> Vec<u8> {
    (0..300_000u32).map(|n| (n % 251) as u8).collect()
}

fn sha(body: &[u8]) -> String {
    let dir = scratch();
    std::fs::write(dir.path().join("f"), body).unwrap();

    file_sha256(&dir.path().join("f")).unwrap()
}

fn scratch() -> TempDir {
    tempfile::tempdir().unwrap()
}

fn asset(server: &Server, size: usize) -> Asset {
    Asset::classify("ShotPoet-Setup-9.9.9.exe", &format!("{}/ShotPoet-Setup-9.9.9.exe", server.base), size as u64)
}

#[tokio::test]
async fn downloads_with_progress_and_checksum() {
    let body = payload();
    let server = serve(body.clone(), true).await;
    let temp = scratch();
    let dir = temp.path().to_path_buf();
    let events = Arc::new(Mutex::new(Vec::<Progress>::new()));
    let sink = events.clone();

    let path = Downloader::new()
        .download(&asset(&server, body.len()), Some(&sha(&body)), &dir, &CancelFlag::new(), move |progress| {
            sink.lock().unwrap().push(progress)
        })
        .await
        .unwrap();

    assert_eq!(std::fs::read(&path).unwrap(), body);
    assert!(!dir.join("ShotPoet-Setup-9.9.9.exe.part").exists());

    {
        let events = events.lock().unwrap();
        assert_eq!(events.last().unwrap().downloaded, body.len() as u64);
        assert_eq!(events.last().unwrap().fraction(), Some(1.0));
        assert!(events.windows(2).all(|pair| pair[0].downloaded <= pair[1].downloaded));
    }

    // 再次下载时直接使用已校验的文件，不再请求
    let before = server.ranges.lock().unwrap().len();
    Downloader::new().download(&asset(&server, body.len()), Some(&sha(&body)), &dir, &CancelFlag::new(), |_| {}).await.unwrap();
    assert_eq!(server.ranges.lock().unwrap().len(), before);
}

#[tokio::test]
async fn resumes_from_a_partial_file() {
    let body = payload();
    let server = serve(body.clone(), true).await;
    let temp = scratch();
    let dir = temp.path().to_path_buf();

    std::fs::write(dir.join("ShotPoet-Setup-9.9.9.exe.part"), &body[..100_000]).unwrap();

    let path = Downloader::new().download(&asset(&server, body.len()), Some(&sha(&body)), &dir, &CancelFlag::new(), |_| {}).await.unwrap();

    assert_eq!(std::fs::read(path).unwrap(), body);
    assert_eq!(server.ranges.lock().unwrap().as_slice(), [Some("bytes=100000-".to_owned())]);
}

#[tokio::test]
async fn restarts_when_the_server_ignores_range() {
    let body = payload();
    let server = serve(body.clone(), false).await;
    let temp = scratch();
    let dir = temp.path().to_path_buf();

    std::fs::write(dir.join("ShotPoet-Setup-9.9.9.exe.part"), &body[..50_000]).unwrap();

    let path = Downloader::new().download(&asset(&server, body.len()), None, &dir, &CancelFlag::new(), |_| {}).await.unwrap();

    assert_eq!(std::fs::read(path).unwrap(), body);
}

#[tokio::test]
async fn rejects_a_wrong_checksum_and_drops_the_partial_file() {
    let body = payload();
    let server = serve(body.clone(), true).await;
    let temp = scratch();
    let dir = temp.path().to_path_buf();

    let error =
        Downloader::new().download(&asset(&server, body.len()), Some(&"0".repeat(64)), &dir, &CancelFlag::new(), |_| {}).await.unwrap_err();

    assert!(matches!(error, Error::ChecksumMismatch));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}

#[tokio::test]
async fn rejects_a_wrong_size() {
    let body = payload();
    let server = serve(body.clone(), true).await;
    let temp = scratch();
    let dir = temp.path().to_path_buf();

    let error = Downloader::new().download(&asset(&server, body.len() + 1), None, &dir, &CancelFlag::new(), |_| {}).await.unwrap_err();

    assert!(matches!(error, Error::SizeMismatch { .. }));
}

#[tokio::test]
async fn cancelling_keeps_the_partial_file() {
    let body = payload();
    let server = serve(body.clone(), true).await;
    let temp = scratch();
    let dir = temp.path().to_path_buf();
    let cancel = CancelFlag::new();
    let flag = cancel.clone();

    let error = Downloader::new()
        .download(&asset(&server, body.len()), None, &dir, &cancel, move |progress| {
            if progress.downloaded == 0 {
                flag.cancel();
            }
        })
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Cancelled));
    assert!(dir.join("ShotPoet-Setup-9.9.9.exe.part").exists());
    assert!(!dir.join("ShotPoet-Setup-9.9.9.exe").exists());
}
