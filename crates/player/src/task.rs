//! 不依赖异步运行时的一次性结果通道：`Pending<T>` 既可阻塞等待（`wait`），也实现了 `Future`，放进任何执行器里 `.await`；
//! 丢弃 `Pending` 即取消，后台线程可用 `Completer::cancelled` 跳过尚未开始的工作

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Condvar, Mutex},
    task::{Context, Poll, Waker},
};

use crate::error::{Error, Result};

struct State<T> {
    value: Option<Result<T>>,
    waker: Option<Waker>,
    /// 接收方已丢弃
    cancelled: bool,
}

struct Inner<T> {
    state: Mutex<State<T>>,
    ready: Condvar,
}

pub struct Pending<T> {
    inner: Arc<Inner<T>>,
}

pub struct Completer<T> {
    inner: Arc<Inner<T>>,
    done: bool,
}

pub(crate) fn channel<T>() -> (Completer<T>, Pending<T>) {
    let inner = Arc::new(Inner { state: Mutex::new(State { value: None, waker: None, cancelled: false }), ready: Condvar::new() });

    (Completer { inner: inner.clone(), done: false }, Pending { inner })
}

impl<T> Completer<T> {
    /// 接收方是否已丢弃（已取消）
    pub fn cancelled(&self) -> bool {
        self.inner.state.lock().unwrap().cancelled
    }

    pub fn complete(mut self, value: Result<T>) {
        self.done = true;
        self.set(value);
    }

    fn set(&self, value: Result<T>) {
        let mut state = self.inner.state.lock().unwrap();

        state.value = Some(value);

        if let Some(waker) = state.waker.take() {
            waker.wake();
        }

        self.inner.ready.notify_all();
    }
}

/// 后台线程在没有给出结果时退出（含 panic），接收方得到 `Error::Closed`
impl<T> Drop for Completer<T> {
    fn drop(&mut self) {
        if !self.done {
            self.set(Err(Error::Closed));
        }
    }
}

impl<T> Pending<T> {
    /// 阻塞等待结果
    pub fn wait(self) -> Result<T> {
        let mut state = self.inner.state.lock().unwrap();

        loop {
            if let Some(value) = state.value.take() {
                return value;
            }

            state = self.inner.ready.wait(state).unwrap();
        }
    }

    /// 不阻塞地取结果：未完成时返回 `None`
    pub fn try_take(&mut self) -> Option<Result<T>> {
        self.inner.state.lock().unwrap().value.take()
    }
}

impl<T> Drop for Pending<T> {
    fn drop(&mut self) {
        self.inner.state.lock().unwrap().cancelled = true;
    }
}

impl<T> Future for Pending<T> {
    type Output = Result<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = self.inner.state.lock().unwrap();

        match state.value.take() {
            Some(value) => Poll::Ready(value),
            None => {
                state.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

/// 在新线程里执行耗时的阻塞工作（探测、波形、缩略图条、打开播放器），返回可 `.await` 或 `wait` 的句柄
pub fn spawn<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Pending<T> {
    let (completer, pending) = channel();

    std::thread::Builder::new()
        .name("shotpoet-player-task".into())
        .spawn(move || completer.complete(work()))
        .expect("spawn thread");

    pending
}
