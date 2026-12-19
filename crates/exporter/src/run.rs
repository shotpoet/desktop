//! 运行 ffmpeg：解析 `-progress` 输出，响应取消，保留尾部日志

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::error::ExportError;

/// 保留的日志行数
const TAIL_LINES: usize = 60;

/// 运行 ffmpeg 直到结束；`on_time` 收到已处理的成片时间（秒）；取消时杀掉进程并返回 `Cancelled`；返回全部日志的尾部
pub fn run(ffmpeg: &Path, args: &[OsString], on_time: &mut dyn FnMut(f64), cancel: &CancellationToken) -> Result<String, ExportError> {
    if cancel.is_cancelled() {
        return Err(ExportError::Cancelled);
    }

    let mut child = Command::new(ffmpeg)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| ExportError::Unsupported(format!("cannot run ffmpeg: {error}")))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let (sender, receiver) = mpsc::channel::<f64>();
    let tail = Arc::new(Mutex::new(VecDeque::<String>::new()));

    let progress_reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(micros) = line.strip_prefix("out_time_us=").and_then(|value| value.trim().parse::<i64>().ok()) {
                let _ = sender.send(micros.max(0) as f64 / 1e6);
            }
        }
    });
    let log = Arc::clone(&tail);
    let log_reader = thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut lines = log.lock().unwrap();

            if lines.len() >= TAIL_LINES {
                lines.pop_front();
            }

            lines.push_back(line);
        }
    });

    let status = loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = progress_reader.join();
            let _ = log_reader.join();

            return Err(ExportError::Cancelled);
        }

        while let Ok(time) = receiver.try_recv() {
            on_time(time);
        }

        match child.try_wait()? {
            Some(status) => break status,
            None => thread::sleep(Duration::from_millis(30)),
        }
    };

    let _ = progress_reader.join();
    let _ = log_reader.join();

    while let Ok(time) = receiver.try_recv() {
        on_time(time);
    }

    let log = tail.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n");

    if status.success() {
        return Ok(log);
    }

    // 缺滤镜或编码器是环境问题，与素材问题区分开
    if log.contains("No such filter") || log.contains("Unknown encoder") || log.contains("Encoder not found") {
        return Err(ExportError::Unsupported(log));
    }

    Err(ExportError::Ffmpeg(log))
}
