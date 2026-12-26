//! 单实例与链接转交。
//!
//! 第一个实例持有锁文件的独占锁并在本地套接字上监听（Windows 为命名管道，Linux 为抽象套接字，macOS 为临时目录下的套接字文件）；
//! 之后启动的实例把命令行参数发给第一个实例并退出。第一个实例收到后把参数里的 `shotpoet://` 链接交给界面并请求激活窗口。
//! 套接字与锁按数据目录区分，`--user-data-dir` 不同的实例互不干扰。进程退出时锁由系统释放，不会留下过期的占用。
//!
//! 协议：客户端发一行 JSON `{"v":1,"args":[…]}`，服务端处理后回一行 `ok`

use std::{
    fs::{File, OpenOptions, TryLockError},
    io::{BufRead as _, BufReader, Read as _, Write as _},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use interprocess::local_socket::{GenericNamespaced, ListenerOptions, Name, Stream, ToNsName as _, prelude::*};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use shotpoet_core::auth;

/// 界面要处理的事件
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// 深链接
    Link(String),
    /// 另一个实例启动过：激活并前置窗口
    Raise,
}

pub enum Startup {
    /// 本进程是第一个实例，`Guard` 在进程存活期间持有
    Primary(Guard),
    /// 参数已交给运行中的实例，本进程应退出
    Forwarded,
}

/// 第一个实例在释放文件锁前关闭监听
pub struct Guard {
    _lock: File,
    listener: Option<ListenerThread>,
}

struct ListenerThread {
    name: Name<'static>,
    stopping: Arc<AtomicBool>,
    handle: thread::JoinHandle<()>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        let Some(listener) = self.listener.take() else { return };

        listener.stopping.store(true, Ordering::Release);
        // 用本地连接唤醒阻塞在 `accept` 的线程
        if let Ok(_wake) = Stream::connect(listener.name) {
            let _ = listener.handle.join();
        }
    }
}

/// 启动时调用：成为第一个实例（`on_message` 在监听线程里被调用），或把 `arguments` 转交给已运行的实例
pub fn acquire(data_dir: &Path, arguments: &[String], on_message: impl Fn(Message) + Send + Sync + 'static) -> Startup {
    acquire_with_key(&data_dir.to_string_lossy(), arguments, on_message)
}

fn acquire_with_key(key: &str, arguments: &[String], on_message: impl Fn(Message) + Send + Sync + 'static) -> Startup {
    let id = identity(key);
    let lock_path = lock_path(&id);

    let Ok(lock) = OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path) else {
        // 锁文件不可用时不做单实例限制
        return Startup::Primary(Guard { _lock: tempfile_fallback(), listener: None });
    };

    match lock.try_lock() {
        Ok(()) => Startup::Primary(Guard { _lock: lock, listener: listen(&id, Arc::new(on_message)).ok() }),
        Err(TryLockError::WouldBlock) => {
            // 第一个实例可能刚拿到锁、还没开始监听，等一会儿再放弃
            let deadline = Instant::now() + Duration::from_secs(3);

            loop {
                if forward(&id, arguments).is_ok() || Instant::now() >= deadline {
                    return Startup::Forwarded;
                }

                thread::sleep(Duration::from_millis(100));
            }
        }
        Err(TryLockError::Error(_)) => Startup::Primary(Guard { _lock: lock, listener: None }),
    }
}

/// 没有可用的锁文件时占位的文件句柄（指向空设备，不持锁）
fn tempfile_fallback() -> File {
    File::open(if cfg!(windows) { "NUL" } else { "/dev/null" }).expect("the null device opens")
}

fn lock_path(id: &str) -> PathBuf {
    std::env::temp_dir().join(format!("shotpoet-{id}.lock"))
}

fn identity(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());

    digest.iter().take(8).map(|byte| format!("{byte:02x}")).collect()
}

fn endpoint(id: &str) -> std::io::Result<Name<'static>> {
    format!("shotpoet-{id}.sock").to_ns_name::<GenericNamespaced>()
}

fn listen(id: &str, on_message: Arc<dyn Fn(Message) + Send + Sync>) -> std::io::Result<ListenerThread> {
    let name = endpoint(id)?;
    let listener = ListenerOptions::new().name(name.clone()).try_overwrite(true).create_sync()?;
    let stopping = Arc::new(AtomicBool::new(false));
    let stop = stopping.clone();
    let handle = thread::Builder::new().name("shotpoet-instance".into()).spawn(move || {
        for connection in listener.incoming() {
            if stop.load(Ordering::Acquire) {
                break;
            }
            let Ok(connection) = connection else { continue };
            let on_message = on_message.clone();
            let _ = thread::Builder::new().name("shotpoet-instance-client".into()).spawn(move || serve(connection, on_message.as_ref()));
        }
    })?;

    Ok(ListenerThread { name, stopping, handle })
}

fn serve(connection: Stream, on_message: &dyn Fn(Message)) {
    let mut reader = BufReader::new(connection);
    let mut line = String::new();

    // 一行最多 64 KiB
    if reader.by_ref().take(64 * 1024).read_line(&mut line).is_err() {
        return;
    }

    for message in parse(&line) {
        on_message(message);
    }

    let _ = reader.get_mut().write_all(b"ok\n");
}

/// 解析客户端的一行请求：先 `Raise`，再逐个 `Link`；格式不对时没有事件
fn parse(line: &str) -> Vec<Message> {
    let Ok(request) = serde_json::from_str::<Value>(line.trim()) else { return Vec::new() };

    if request.get("v").and_then(Value::as_u64) != Some(1) {
        return Vec::new();
    }

    let links = request
        .get("args")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|argument| auth::is_link(argument))
        .map(|link| Message::Link(link.to_owned()));

    std::iter::once(Message::Raise).chain(links).collect()
}

fn forward(id: &str, arguments: &[String]) -> std::io::Result<()> {
    let mut stream = Stream::connect(endpoint(id)?)?;
    let request = json!({ "v": 1, "args": arguments });

    stream.write_all(format!("{request}\n").as_bytes())?;

    // 等确认，最多 3 秒；超时视为已转交（第一个实例存在但繁忙）
    let (done, wait) = mpsc::channel();
    thread::spawn(move || {
        let mut reply = String::new();
        let _ = BufReader::new(stream).read_line(&mut reply);
        let _ = done.send(reply);
    });

    match wait.recv_timeout(Duration::from_secs(3)) {
        Ok(reply) if reply.trim() != "ok" => Err(std::io::Error::other("no acknowledgement")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// 测试结束时删掉锁文件
    struct Cleanup(String);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(lock_path(&identity(&self.0)));
        }
    }

    fn collector() -> (Arc<Mutex<Vec<Message>>>, impl Fn(Message) + Send + Sync + 'static) {
        let received = Arc::new(Mutex::new(Vec::new()));
        let sink = received.clone();

        (received, move |message| sink.lock().unwrap().push(message))
    }

    fn wait_for(received: &Arc<Mutex<Vec<Message>>>, count: usize) -> Vec<Message> {
        let deadline = Instant::now() + Duration::from_secs(5);

        while received.lock().unwrap().len() < count && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }

        received.lock().unwrap().clone()
    }

    #[test]
    fn parses_links_and_ignores_garbage() {
        let line = r#"{"v":1,"args":["/app/shotpoet","--flag","shotpoet://auth?code=1&state=2","https://example.test"]}"#;

        assert_eq!(parse(line), [Message::Raise, Message::Link("shotpoet://auth?code=1&state=2".into())]);
        assert_eq!(parse(r#"{"v":1,"args":[]}"#), [Message::Raise]);
        assert!(parse("not json").is_empty());
        assert!(parse(r#"{"v":2,"args":[]}"#).is_empty());
    }

    #[test]
    fn second_instance_forwards_its_links_and_exits() {
        let key = format!("test-forward-{}", std::process::id());
        let _cleanup = Cleanup(key.clone());
        let (received, callback) = collector();

        let first = acquire_with_key(&key, &[], callback);
        assert!(matches!(first, Startup::Primary(_)));

        let second = acquire_with_key(&key, &["shotpoet".into(), "shotpoet://auth?code=abc&state=xyz".into()], |_| {
            panic!("the second instance must not receive")
        });
        assert!(matches!(second, Startup::Forwarded));

        assert_eq!(wait_for(&received, 2), [Message::Raise, Message::Link("shotpoet://auth?code=abc&state=xyz".into())]);

        // 再来一个不带链接的实例：只请求前置
        assert!(matches!(acquire_with_key(&key, &["shotpoet".into()], |_| {}), Startup::Forwarded));
        assert_eq!(wait_for(&received, 3).last(), Some(&Message::Raise));
    }

    #[test]
    fn different_data_dirs_are_independent() {
        let base = format!("test-isolated-{}", std::process::id());
        let _cleanup = (Cleanup(format!("{base}-a")), Cleanup(format!("{base}-b")));
        let first = acquire_with_key(&format!("{base}-a"), &[], |_| {});
        let second = acquire_with_key(&format!("{base}-b"), &[], |_| {});

        assert!(matches!(first, Startup::Primary(_)));
        assert!(matches!(second, Startup::Primary(_)));
    }

    #[test]
    fn a_new_primary_can_start_after_the_old_one_exits() {
        let key = format!("test-restart-{}", std::process::id());
        let _cleanup = Cleanup(key.clone());
        let first = acquire_with_key(&key, &[], |_| {});
        assert!(matches!(first, Startup::Primary(_)));
        drop(first);

        let (received, callback) = collector();
        let again = acquire_with_key(&key, &[], callback);
        assert!(matches!(again, Startup::Primary(_)));

        assert!(matches!(acquire_with_key(&key, &["shotpoet://auth?code=1&state=2".into()], |_| {}), Startup::Forwarded));
        assert_eq!(wait_for(&received, 2).len(), 2);
    }
}
