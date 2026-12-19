//! 带请求头的 URL 素材：用本机回环上的最小 HTTP 服务（要求 `Cookie: sp_session=…`、支持 Range）验证

mod common;

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
};

use common::*;
use shotpoet_player::{Decoder, Source, probe, waveform};

struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    /// 缺少或错误 Cookie 的请求数
    rejected: Arc<AtomicUsize>,
    /// 带正确 Cookie 的请求数
    served: Arc<AtomicUsize>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);

        // 唤醒阻塞的 accept
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn handle(mut stream: TcpStream, body: &[u8], cookie: &str, rejected: &AtomicUsize, served: &AtomicUsize) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();

    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }

    let (mut range, mut authorized) = (None, false);

    loop {
        let mut line = String::new();

        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }

        let lower = line.to_ascii_lowercase();

        if let Some(value) = lower.strip_prefix("range: bytes=") {
            let (from, to) = value.trim().split_once('-').unwrap();

            range = Some((from.parse::<usize>().unwrap_or(0), to.parse::<usize>().ok()));
        }

        if lower.starts_with("cookie:") && line[7..].trim() == cookie {
            authorized = true;
        }
    }

    if !authorized {
        rejected.fetch_add(1, Ordering::Relaxed);
        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");

        return;
    }

    served.fetch_add(1, Ordering::Relaxed);

    let total = body.len();
    let head = request_line.starts_with("HEAD");
    let header = match range {
        Some((from, to)) if from < total => {
            let to = to.map_or(total - 1, |to| to.min(total - 1));

            (
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{to}/{total}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nContent-Type: video/mp4\r\nConnection: close\r\n\r\n",
                    to - from + 1
                ),
                from..to + 1,
            )
        }
        _ => (
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nAccept-Ranges: bytes\r\nContent-Type: video/mp4\r\nConnection: close\r\n\r\n"
            ),
            0..total,
        ),
    };

    let _ = stream.write_all(header.0.as_bytes());

    if !head {
        let _ = stream.write_all(&body[header.1]);
    }
}

fn serve(path: PathBuf, cookie: &'static str) -> Server {
    let body = Arc::new({
        let mut data = Vec::new();

        std::fs::File::open(path).unwrap().read_to_end(&mut data).unwrap();

        data
    });
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, rejected, served) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (thread_stop, thread_rejected, thread_served) = (stop.clone(), rejected.clone(), served.clone());

    thread::spawn(move || {
        for stream in listener.incoming() {
            if thread_stop.load(Ordering::Relaxed) {
                break;
            }

            if let Ok(stream) = stream {
                let (body, rejected, served) = (body.clone(), thread_rejected.clone(), thread_served.clone());

                thread::spawn(move || handle(stream, &body, cookie, &rejected, &served));
            }
        }
    });

    Server { port, stop, rejected, served }
}

#[test]
fn url_with_headers() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = make_av(&tmp);
    let server = serve(path.clone(), "sp_session=test-token");
    let url = format!("http://127.0.0.1:{}/files/av.mp4", server.port);

    // 没有请求头：被拒绝
    assert!(probe(&Source::url(url.clone(), [])).is_err());
    assert!(server.rejected.load(Ordering::Relaxed) > 0);

    // 带 Cookie：探测、取帧（含向后定位）、波形都可用
    let source = Source::url(url.clone(), [("Cookie".to_owned(), "sp_session=test-token".to_owned())]);
    let info = probe(&source).unwrap();

    assert!((info.duration - 4.0).abs() < 0.05);
    assert_eq!((info.width, info.height), (640, 360));
    assert!(info.has_audio);

    let decoder = Decoder::open(source.clone()).unwrap();

    for time in [2.0, 0.48, 3.52] {
        let frame = decoder.frame_at(time, 640).unwrap();

        let diff = frame.mean_diff(&cli_frame(&path, time, 640, 360)).unwrap();

        assert!(diff < 3.0, "远程取帧 t={time} 差 {diff} 画面时间 {}", frame.time);
    }

    assert_eq!(waveform(&source, 8).unwrap().len(), 8);
    assert!(server.served.load(Ordering::Relaxed) > 0);

    // `&str` 与站内绝对 URL 的转换
    assert!(matches!(Source::from(url.as_str()), Source::Url { .. }));
    assert!(matches!(Source::from("/tmp/a.mp4"), Source::Path(_)));
}
