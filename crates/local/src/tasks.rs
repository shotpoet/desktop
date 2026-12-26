//! 本地任务：客户端每隔几秒向云端认领用自带渠道的生成，交给执行器用本机凭证直连上游，产物写入根目录，
//! 再把元数据、预览图与抽帧回报云端。认领同时表示客户端在线，云端只在客户端在线时把生成交给自带渠道
//!
//! 只有选定了根目录、能保存凭证时才认领；未登录或账户没有 Agent 时放慢认领

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::Deserialize;
use serde_json::{Value, json};
use shotpoet_runner::{
    localrun::{self, LOCAL_PREFIX, PROTOCOL},
    runner::{BoundChannel, CANCELED, Event, ExecuteError, ExecuteParams, ExecuteResult, KEY_NOT_SAVED, KEY_UNREADABLE, Runner},
};
use tokio::{
    fs,
    io::AsyncWriteExt as _,
    sync::{Notify, OnceCell, watch},
};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::{
    cloud::{Cloud, CloudError, Credentials, FormParts},
    device,
    fsutil::{publish_file, random_hex},
    workspace::{Workspace, kind_folder, valid_asset},
};

/// 认领与回报的时间参数
#[derive(Clone, Debug)]
pub struct TaskTiming {
    /// 正常的认领间隔
    pub claim: Duration,
    /// 没有选定根目录、凭证不可用、未登录或账户没有 Agent 时的认领间隔
    pub idle: Duration,
    /// 云端以 400 拒绝（客户端过旧）时的认领间隔
    pub outdated: Duration,
    /// 执行中的任务续租的间隔
    pub renew: Duration,
    /// 回报结果与登记上游任务失败后的重试间隔，用完后按最后一个间隔继续
    pub report_delays: Vec<Duration>,
    /// 同时执行的任务数
    pub max_running: usize,
}

impl Default for TaskTiming {
    fn default() -> Self {
        Self {
            claim: Duration::from_secs(5),
            idle: Duration::from_secs(30),
            outdated: Duration::from_secs(5 * 60),
            renew: Duration::from_secs(30),
            report_delays: [2, 5, 15, 30, 60].map(Duration::from_secs).to_vec(),
            max_running: 2,
        }
    }
}

/// 认领时报给云端的渠道标识数上限（可执行的与凭证失效的各自计算），与云端一致
const MAX_CHANNELS: usize = 100;

/// 任务已不由本设备持有或产物已结束时云端拒绝回报的原因，这时不再改按失败回报
const TASK_GONE: &str = "Task not found";

/// 认领暂停的原因
#[derive(Clone, Debug, PartialEq)]
pub enum Waiting {
    /// 没有选定根目录
    NoRoot,
    /// 钥匙串不可用，无法保存与读取凭证
    CredentialsUnavailable,
    /// 云端以 400 拒绝，客户端版本过旧
    Outdated,
    /// 云端拒绝认领：未登录、账户没有 Agent 等
    Cloud { status: u16, message: String },
    /// 读不了设置、凭证列表或没有拿到云端的响应
    Failed(String),
}

/// 界面读取的状态：正在执行的任务与认领暂停的原因
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskStatus {
    /// 正在执行的任务标识，按字典序
    pub running: Vec<String>,
    /// 最近一次认领没有成功时的原因
    pub waiting: Option<Waiting>,
}

/// 正在执行的任务：上游任务是否已登记到云端。已登记的任务在执行器超时或退出时不回报失败，租约到期后由云端重新派发、按上游任务接着等待
struct Running {
    registered: AtomicBool,
}

/// 与泛型无关的共享部分，`TaskLoop` 句柄只持有它
struct Control {
    notify: Notify,
    cancel: CancellationToken,
    running: Mutex<HashMap<String, Arc<Running>>>,
    status: watch::Sender<TaskStatus>,
}

impl Control {
    fn publish(&self, waiting: Option<Option<Waiting>>) {
        let mut keys: Vec<String> = self.running.lock().unwrap().keys().cloned().collect();
        keys.sort();

        self.status.send_if_modified(|status| {
            let mut changed = status.running != keys;
            status.running = keys;

            if let Some(waiting) = waiting
                && status.waiting != waiting
            {
                status.waiting = waiting;
                changed = true;
            }

            changed
        });
    }
}

/// 任务执行结束时（含取消与出错）从执行表里去掉，并停止续租
struct Finish {
    control: Arc<Control>,
    key: String,
    renewal: tokio::task::JoinHandle<()>,
}

impl Drop for Finish {
    fn drop(&mut self) {
        self.renewal.abort();
        self.control.running.lock().unwrap().remove(&self.key);
        self.control.publish(None);
    }
}

/// 认领到的任务里的本机参考文件找不到
struct MissingReference(String);

/// 本地任务的认领循环的句柄，可以随意克隆
#[derive(Clone)]
pub struct TaskLoop {
    control: Arc<Control>,
}

impl TaskLoop {
    /// 团队会话不认领本地任务
    pub fn inactive() -> Self {
        let control = Arc::new(Control {
            notify: Notify::new(),
            cancel: CancellationToken::new(),
            running: Mutex::new(HashMap::new()),
            status: watch::channel(TaskStatus::default()).0,
        });

        Self { control }
    }

    /// 开始认领任务，执行器的受理通知转给云端；`version` 为客户端版本，认领时报给云端
    pub fn start<C: Cloud, S: Credentials>(
        cloud: Arc<C>,
        store: Arc<S>,
        runner: Arc<Runner>,
        workspace: Arc<Workspace>,
        version: impl Into<String>,
    ) -> Self {
        Self::start_with(cloud, store, runner, workspace, version, TaskTiming::default())
    }

    pub fn start_with<C: Cloud, S: Credentials>(
        cloud: Arc<C>,
        store: Arc<S>,
        runner: Arc<Runner>,
        workspace: Arc<Workspace>,
        version: impl Into<String>,
        timing: TaskTiming,
    ) -> Self {
        let tasks = Self::inactive();
        let engine = Arc::new(Engine {
            cloud,
            store,
            runner,
            workspace,
            version: version.into(),
            timing,
            control: tasks.control.clone(),
            device: OnceCell::new(),
            credentials_ok: AtomicBool::new(false),
        });

        crate::spawn(engine.run_loop());

        tasks
    }

    /// 立即认领一次：登录、选定根目录或保存凭证后不等下一次定时认领，客户端随即登记在线，之后发起的生成才会交给本机
    pub fn claim_now(&self) {
        self.control.notify.notify_one();
    }

    /// 是否有本地任务正在执行：执行期间不能更换根目录
    pub fn busy(&self) -> bool {
        !self.control.running.lock().unwrap().is_empty()
    }

    pub fn status(&self) -> TaskStatus {
        self.control.status.borrow().clone()
    }

    /// 订阅状态变化，界面据此显示有任务执行中与认领暂停的原因
    pub fn subscribe(&self) -> watch::Receiver<TaskStatus> {
        self.control.status.subscribe()
    }

    /// 在应用退出时停止认领、续租与重试，进行中的任务交给执行器取消、不回报；已登记上游任务的在下次启动后按它接着等待
    pub fn stop(&self) {
        self.control.cancel.cancel();
    }
}

struct Engine<C, S> {
    cloud: Arc<C>,
    store: Arc<S>,
    runner: Arc<Runner>,
    workspace: Arc<Workspace>,
    version: String,
    timing: TaskTiming,
    control: Arc<Control>,
    device: OnceCell<String>,
    /// 钥匙串已探测为可用；不可用时每次认领重新探测
    credentials_ok: AtomicBool,
}

#[derive(Deserialize)]
struct Claimed {
    #[serde(default)]
    tasks: Option<Vec<localrun::Task>>,
}

#[derive(Deserialize)]
struct Renewed {
    #[serde(default)]
    canceled: bool,
}

/// 云端接口的路径
fn local_tasks(suffix: &str) -> String {
    format!("/api/agent/local-tasks/{suffix}")
}

fn failed(error: impl Into<String>) -> ExecuteResult {
    ExecuteResult { result: localrun::Result { error: error.into(), ..Default::default() }, ..Default::default() }
}

/// 产物旁的记录文件，与执行器一致：回报被云端接受后删除
fn record_file(output: &Path, asset: &str) -> PathBuf {
    output.parent().unwrap_or(Path::new(".")).join(format!(".{asset}.json"))
}

/// 执行器调用的错误换成回报给云端的失败原因
fn failure_reason(error: &ExecuteError) -> String {
    match error {
        ExecuteError::TimedOut => "The upstream didn't return a result within the time limit".to_owned(),
        ExecuteError::WriteFailed(message) => format!("Can't save the result to the output folder on this device: {message}"),
        ExecuteError::Canceled => CANCELED.to_owned(),
    }
}

/// 回报一次的结果
enum Sent {
    Accepted,
    /// 云端以 4xx 拒绝
    Rejected(CloudError),
    /// 认领循环已停止，不再重试
    Stopped,
}

impl<C: Cloud, S: Credentials> Engine<C, S> {
    async fn run_loop(self: Arc<Self>) {
        let mut delay = self.timing.claim;

        loop {
            tokio::select! {
                _ = self.control.cancel.cancelled() => return,
                _ = self.control.notify.notified() => {}
                _ = tokio::time::sleep(delay) => {}
            }

            let (next, waiting) = self.claim().await;

            self.control.publish(Some(waiting));
            delay = next;
        }
    }

    async fn device(&self) -> crate::Result<&String> {
        self.device.get_or_try_init(|| device::id(self.workspace.data_dir())).await
    }

    /// 凭证能否保存与读取：探测通过后不再重复探测，读取失败时由执行任务时的错误提示
    async fn credentials_available(&self) -> bool {
        if self.credentials_ok.load(Ordering::Relaxed) {
            return true;
        }

        let store = self.store.clone();
        let available = tokio::task::spawn_blocking(move || store.available()).await.unwrap_or(false);

        self.credentials_ok.store(available, Ordering::Relaxed);

        available
    }

    /// 认领一次，返回下一次认领前的等待时间与暂停的原因
    async fn claim(self: &Arc<Self>) -> (Duration, Option<Waiting>) {
        let timing = &self.timing;
        let failed = |error: String| (timing.claim, Some(Waiting::Failed(error)));

        let root = match self.workspace.root().await {
            Ok(Some(root)) => root,
            Ok(None) => return (timing.idle, Some(Waiting::NoRoot)),
            Err(error) => return failed(error.to_string()),
        };

        if !self.credentials_available().await {
            return (timing.idle, Some(Waiting::CredentialsUnavailable));
        }

        // 只认领本机保存了凭证、凭证没有失效的自带渠道与自定义模型的任务，空列表表示一项都不能执行；
        // 凭证失效的渠道另经 rejected 报给云端，没有其他在线设备能执行时云端按失败结束这些渠道上还没认领的任务
        let saved = match self.store.list() {
            Ok(saved) => saved,
            Err(error) => return failed(error.to_string()),
        };
        let channels: Vec<&String> =
            saved.iter().filter(|(_, entry)| !entry.rejected).map(|(channel, _)| channel).take(MAX_CHANNELS).collect();
        let rejected: Vec<&String> =
            saved.iter().filter(|(_, entry)| entry.rejected).map(|(channel, _)| channel).take(MAX_CHANNELS).collect();

        // 共用资源库的设备上报同一个标识，挂载点断开或换盘时暂停认领
        let workspace_id = match self.workspace.verify(&root).await {
            Ok(id) => id,
            Err(error) => return failed(error.to_string()),
        };
        let device = match self.device().await {
            Ok(device) => device,
            Err(error) => return failed(error.to_string()),
        };
        let limit = self.timing.max_running.saturating_sub(self.control.running.lock().unwrap().len());

        let mut body = json!({
            "device": device, "version": self.version, "protocol": PROTOCOL,
            "limit": limit, "channels": channels, "workspace": workspace_id,
        });

        if !rejected.is_empty() {
            body["rejected"] = json!(rejected);
        }

        let claimed = match self.cloud.post(&local_tasks("claim"), &body).await {
            Ok(claimed) => claimed,
            // 未登录、账户没有 Agent 或客户端过旧时放慢认领
            Err(CloudError::Status { status: 400, .. }) => return (timing.outdated, Some(Waiting::Outdated)),
            Err(CloudError::Status { status, message }) => return (timing.idle, Some(Waiting::Cloud { status, message })),
            Err(error) => return failed(error.to_string()),
        };

        let tasks = match serde_json::from_value::<Claimed>(claimed) {
            Ok(claimed) => claimed.tasks.unwrap_or_default(),
            Err(error) => return failed(error.to_string()),
        };

        // 续租中断后，本机正在执行的任务可能被本机重新认领，不再启动第二次执行；任务按认领时的根目录执行，与报给云端的工作区一致
        for task in tasks {
            let entry = Arc::new(Running { registered: AtomicBool::new(task.upstream.is_some()) });

            {
                let mut running = self.control.running.lock().unwrap();

                if running.contains_key(&task.key) {
                    continue;
                }

                running.insert(task.key.clone(), entry.clone());
            }

            self.control.publish(None);
            crate::spawn(self.clone().execute(task, root.clone(), workspace_id.clone(), entry));
        }

        (timing.claim, None)
    }

    /// 等待 `delay`，认领循环停止时提前结束并返回 `false`
    async fn pause(&self, delay: Duration) -> bool {
        tokio::select! {
            _ = self.control.cancel.cancelled() => false,
            _ = tokio::time::sleep(delay) => true,
        }
    }

    fn retry_delay(&self, attempt: usize) -> Duration {
        let delays = &self.timing.report_delays;

        delays.get(attempt).or(delays.last()).copied().unwrap_or(Duration::from_secs(1))
    }

    /// 执行一项任务：取出本机凭证与保存时的渠道地址，定时续租，执行器比对地址后执行，完成后登记产物并回报结果；用户在云端取消后停止执行，不再回报；
    /// 执行器超时、写盘失败时，上游任务已登记到云端的不回报失败，停止续租，租约到期后云端重新派发，按上游任务接着取结果。
    /// `root` 为认领时的根目录，产物写入与登记都用它；参考文件先在它里面找，再依次找之前用过的根目录
    async fn execute(self: Arc<Self>, task: localrun::Task, root: PathBuf, workspace_id: String, entry: Arc<Running>) {
        let cancel = self.control.cancel.child_token();
        let _finish = Finish {
            control: self.control.clone(),
            key: task.key.clone(),
            renewal: crate::spawn(self.clone().renew_loop(task.key.clone(), cancel.clone())),
        };

        if cancel.is_cancelled() || self.verify_library(&root, &workspace_id).await.is_err() {
            return;
        }
        if !valid_asset(&task.asset) {
            return self.finish(&task, failed("Invalid asset id")).await;
        }

        let channel = task.payload.channel.key.clone();
        let saved = {
            let store = self.store.clone();
            let channel = channel.clone();

            tokio::task::spawn_blocking(move || store.read(&channel)).await.expect("the credential task panicked")
        };

        let saved = match saved {
            Ok(Some(saved)) => saved,
            Ok(None) => return self.finish(&task, failed(KEY_NOT_SAVED)).await,
            Err(_) => return self.finish(&task, failed(KEY_UNREADABLE)).await,
        };

        // 生成先写入本机，同一资源库重新认领时可直接复用未转存的产物
        let pending = self.workspace.data_dir().join("pending").join(&workspace_id).join(kind_folder(&task.payload.kind));

        // 查找参考文件与复用已写好的产物时依次查找的根目录：认领时的根目录在前，其后为之前用过的根目录
        let mut roots = vec![root.clone()];
        roots.extend(self.workspace.recent_roots().await.unwrap_or_default().into_iter().filter(|item| *item != root));

        let files = match local_files(&self.workspace, &task.files, &roots).await {
            Ok(files) => files,
            Err(MissingReference(message)) => {
                if self.verify_library(&root, &workspace_id).await.is_err() {
                    return;
                }
                let mut result = failed(message);
                result.result.missing = true;

                return self.finish(&task, result).await;
            }
        };

        if cancel.is_cancelled() {
            return;
        }
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel::<Event>();
        let forwarder = {
            let engine = self.clone();
            let entry = entry.clone();

            crate::spawn(async move {
                while let Some(event) = received.recv().await {
                    if event.event == "submitted" {
                        crate::spawn(engine.clone().submitted(event, entry.clone()));
                    }
                }
            })
        };

        let key = task.key.clone();
        let asset = task.asset.clone();
        let kind = task.payload.kind.clone();
        let params = ExecuteParams {
            task: localrun::Task { files, ..task.clone() },
            api_key: saved.api_key.clone(),
            workflow: saved.workflow.unwrap_or_default(),
            bound: BoundChannel { provider: saved.provider, base_url: saved.base_url },
            directory: pending.clone(),
            roots,
        };

        let mut call = Box::pin(self.runner.execute(params, Some(events)));
        let outcome = tokio::select! {
            outcome = &mut call => outcome,
            _ = cancel.cancelled() => {
                self.runner.cancel(&key);
                call.await
            }
        };
        forwarder.abort();

        let mut result = match outcome {
            Ok(result) => result,
            Err(error) => {
                if matches!(error, ExecuteError::Canceled) || entry.registered.load(Ordering::Relaxed) {
                    return;
                }

                failed(failure_reason(&error))
            }
        };

        // 上游拒绝了凭证或渠道地址与保存凭证时不一致：渠道在本机标为凭证失效，重新保存 API Key 之前不再认领它的任务
        if result.rejected {
            let store = self.store.clone();
            let api_key = saved.api_key.clone();

            let _ = tokio::task::spawn_blocking(move || store.reject(&channel, &api_key)).await;
        }

        // 资源库断线时保留本机产物并续租，只重试转存与登记
        if let Some(source) = &result.file
            && (result.result.succeeded || kind == "video")
        {
            let staged = source.parent() == Some(pending.as_path());
            let mut attempt = 0;
            loop {
                if cancel.is_cancelled() {
                    return;
                }
                match self.save_output(&task, &root, &workspace_id, source, staged).await {
                    Ok(file) => {
                        if staged {
                            let _ = fs::remove_file(source).await;
                            let _ = fs::remove_file(record_file(source, &asset)).await;
                        }
                        result.file = Some(file);
                        break;
                    }
                    Err(error) => self.control.publish(Some(Some(Waiting::Failed(error.to_string())))),
                }
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = tokio::time::sleep(self.retry_delay(attempt)) => {}
                }
                attempt += 1;
            }
        }

        let accepted = !cancel.is_cancelled() && self.report(&key, &result).await;

        if accepted
            && let Some(output) = result.file
            && self.verify_library(&root, &workspace_id).await.is_ok()
        {
            let _ = fs::remove_file(record_file(&output, &asset)).await;
        }
    }

    /// 任务绑定认领时的资源库
    async fn verify_library(&self, root: &Path, id: &str) -> crate::Result<()> {
        if self.workspace.verify(root).await? != id {
            return Err(crate::Error::Unavailable);
        }
        Ok(())
    }

    /// 已在库内的产物只登记，本机暂存的产物和记录文件按项目及类型归档
    async fn save_output(&self, task: &localrun::Task, root: &Path, id: &str, source: &Path, staged: bool) -> crate::Result<PathBuf> {
        self.verify_library(root, id).await?;
        let target = if staged {
            let folder = self.workspace.output_dir(root, &task.project, &task.payload.kind).await?;
            let file = folder.join(source.file_name().ok_or(crate::Error::Outside)?);
            let record = record_file(source, &task.asset);
            if fs::try_exists(&record).await? {
                self.copy_output(root, id, &record, &record_file(&file, &task.asset)).await?;
            }
            self.copy_output(root, id, source, &file).await?;
            file
        } else {
            source.to_owned()
        };
        self.workspace.register(&task.asset, &target, Some(root)).await?;
        Ok(target)
    }

    /// 每次转存独占一个临时文件，传输结束再次核对资源库
    async fn copy_output(&self, root: &Path, id: &str, source: &Path, target: &Path) -> crate::Result<()> {
        let temporary = target.with_file_name(format!(".{}.part", random_hex(12)));
        let mut input = fs::File::open(source).await?;
        let mut output = fs::File::create_new(&temporary).await?;
        let copied = async {
            tokio::io::copy(&mut input, &mut output).await?;
            output.flush().await?;
            output.sync_all().await?;
            drop(output);
            self.verify_library(root, id).await?;
            publish_file(&temporary, target).await?;
            Ok(())
        }
        .await;
        if copied.is_err() {
            let _ = fs::remove_file(&temporary).await;
        }
        copied
    }

    async fn finish(&self, task: &localrun::Task, result: ExecuteResult) {
        self.report(&task.key, &result).await;
    }

    /// 续租：每隔 `renew` 向云端续一次租约，用户已在云端取消时让执行器停止；失败时等下一次，租约过期前网络恢复即可
    async fn renew_loop(self: Arc<Self>, key: String, cancel: CancellationToken) {
        let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + self.timing.renew, self.timing.renew);

        loop {
            tokio::select! {
                _ = self.control.cancel.cancelled() => return,
                _ = ticker.tick() => {}
            }

            let Ok(device) = self.device().await else { continue };

            if let Ok(value) = self.cloud.post(&local_tasks(&format!("{key}/renew")), &json!({ "device": device })).await
                && serde_json::from_value::<Renewed>(value).is_ok_and(|renewed| renewed.canceled)
            {
                cancel.cancel();
                return;
            }
        }
    }

    /// 把上游受理的任务登记到云端，之后重新认领的一方按它接着等待结果、不重复提交；
    /// 失败时按间隔重试，直到成功、任务结束或云端拒绝（任务已取消或不归本机）
    async fn submitted(self: Arc<Self>, event: Event, entry: Arc<Running>) {
        let Ok(device) = self.device().await else { return };
        let mut body = json!({ "device": device });

        if let Some(task) = &event.task {
            body["task"] = serde_json::to_value(task).unwrap_or(Value::Null);
        }

        for attempt in 0.. {
            if !self.control.running.lock().unwrap().contains_key(&event.key) {
                return;
            }

            match self.cloud.post(&local_tasks(&format!("{}/submitted", event.key)), &body).await {
                Ok(_) => {
                    entry.registered.store(true, Ordering::Relaxed);
                    return;
                }
                Err(error) if !error.retryable() => return,
                Err(_) => {}
            }

            if !self.pause(self.retry_delay(attempt)).await {
                return;
            }
        }
    }

    /// 回报结果，返回云端是否接受了回报（任务就此结束）；成功的结果被云端以 4xx 拒绝（如存储已满、元数据校验不通过）时改按失败回报一次，原因为云端给出的错误，
    /// 让云端结束这项任务，不必等租约到期后再执行一次；任务已不由本设备持有时不再回报，失败的回报再被拒绝时也不再回报
    async fn report(&self, key: &str, result: &ExecuteResult) -> bool {
        let rejected = match self.send(key, result).await {
            Sent::Accepted => return true,
            Sent::Stopped => return false,
            Sent::Rejected(error) => error,
        };

        let CloudError::Status { message, .. } = &rejected else { return false };

        if !result.result.succeeded || message == TASK_GONE {
            return false;
        }

        matches!(self.send(key, &failed(message.clone())).await, Sent::Accepted)
    }

    /// 回报一次结果：结果字段为 JSON，预览图与抽帧为 JPEG 文件；网络出错或云端 5xx 时按间隔一直重试（期间照常续租，任务不会转交），云端以 4xx 拒绝时返回这个错误
    async fn send(&self, key: &str, result: &ExecuteResult) -> Sent {
        let Ok(device) = self.device().await else { return Sent::Stopped };
        let parts = FormParts {
            result: json!({ "device": device, "result": result.result }).to_string(),
            preview: (!result.preview.is_empty()).then(|| result.preview.clone()),
            frames: result.frames.clone(),
        };
        let path = local_tasks(&format!("{key}/result"));

        for attempt in 0.. {
            if self.control.cancel.is_cancelled() {
                return Sent::Stopped;
            }

            match self.cloud.post_form(&path, &parts).await {
                Ok(_) => return Sent::Accepted,
                Err(error) if !error.retryable() => return Sent::Rejected(error),
                Err(_) => {}
            }

            if !self.pause(self.retry_delay(attempt)).await {
                return Sent::Stopped;
            }
        }

        unreachable!("the retry loop never ends")
    }
}

/// 把本机参考文件换成 `file://` 地址交给执行器，云端文件的签名地址原样保留；本机参考文件按 `roots` 的顺序查找，都找不到时返回 `MissingReference`
async fn local_files(workspace: &Workspace, files: &localrun::Files, roots: &[PathBuf]) -> Result<localrun::Files, MissingReference> {
    async fn resolve(workspace: &Workspace, roots: &[PathBuf], address: &str) -> Result<String, MissingReference> {
        let Some(asset) = address.strip_prefix(LOCAL_PREFIX) else { return Ok(address.to_owned()) };

        for directory in roots {
            if let Ok(Some(file)) = workspace.locate(asset, Some(directory)).await
                && let Ok(url) = Url::from_file_path(&file)
            {
                return Ok(url.to_string());
            }
        }

        Err(MissingReference(format!("The reference file {asset} isn't on this device. Locate it in the desktop app and try again")))
    }

    async fn resolve_all(workspace: &Workspace, roots: &[PathBuf], addresses: &[String]) -> Result<Vec<String>, MissingReference> {
        let mut resolved = Vec::with_capacity(addresses.len());

        for address in addresses {
            resolved.push(resolve(workspace, roots, address).await?);
        }

        Ok(resolved)
    }

    Ok(localrun::Files {
        references: resolve_all(workspace, roots, &files.references).await?,
        end_frame: if files.end_frame.is_empty() { String::new() } else { resolve(workspace, roots, &files.end_frame).await? },
        videos: resolve_all(workspace, roots, &files.videos).await?,
        audios: resolve_all(workspace, roots, &files.audios).await?,
    })
}

#[cfg(test)]
mod tests;
