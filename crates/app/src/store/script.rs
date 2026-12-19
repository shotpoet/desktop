//! 存储的「script」部分：剧本的保存、确认、历史版本与分集管理，写成 `impl AppStore` 的方法；
//! 云端接口见 `shotpoet_core::agent` 的 `script`，数据形状与站点 `internal/agent/script.go` 一致

use std::sync::{
    LazyLock,
    atomic::{AtomicI64, Ordering},
};

use shotpoet_core::agent::{Episode, EpisodeSettings, ScriptPatch, ScriptSaved, ScriptVersionDetail, ScriptVersionSummary};

#[allow(unused_imports)]
use super::*;
use crate::i18n::{t, translate_server};

/// 编辑器所在页面的标识：同一页面较早发出、较晚到达的保存由服务端按序号忽略
static CLIENT: LazyLock<String> = LazyLock::new(|| {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos());

    format!("desktop-{}-{nanos:x}", std::process::id())
});

static SEQ: AtomicI64 = AtomicI64::new(0);

/// 接口失败时给用户看的文字：站点给出了原因就用它（英文提示按语言包翻译），否则用 `fallback` 键对应的文案
pub fn failure_text(error: &Error, fallback: &str) -> String {
    match error {
        Error::Server(message)
        | Error::Status { message, .. }
        | Error::RateLimited { message, .. }
        | Error::PaymentRequired { message }
            if !message.trim().is_empty() =>
        {
            translate_server(message)
        }
        _ => t(fallback),
    }
}

/// 确认剧本与分集管理的动作：确认剧本在对话的确认卡上触发，分集的增删改与排序供故事板阶段使用
#[allow(dead_code)]
impl AppStore {
    /// 保存用户对剧本的改动并写回本地的工作台；`patch` 里的 `client` 与 `clientSeq` 由这里填
    pub fn save_script(&mut self, mut patch: ScriptPatch, cx: &mut Context<Self>) -> Task<Result<ScriptSaved, Error>> {
        let Some(project) = self.project.clone() else { return Task::ready(Err(Error::Server(String::new()))) };
        let client = self.client.clone();
        let epoch = self.epoch;

        patch.client = Some(CLIENT.clone());
        patch.client_seq = Some(SEQ.fetch_add(1, Ordering::SeqCst) + 1);

        let applied = patch.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.save_script(&project, &patch).await }).await;
            let result = result.unwrap_or_else(|_| Err(Error::Server(String::new())));

            if let Ok(saved) = &result {
                let version = saved.version;
                let _ = this.update(cx, |this, cx| {
                    if this.epoch != epoch {
                        return;
                    }

                    if let Some(board) = this.board.as_mut() {
                        let script = board.script.get_or_insert_with(Default::default);

                        if let Some(body) = &applied.body {
                            script.body = body.clone();
                        }
                        if let Some(worldview) = &applied.worldview {
                            script.worldview = worldview.clone();
                        }

                        board.project.script_version = version;
                    }

                    cx.notify();
                });
            }

            result
        })
    }

    /// 确认当前剧本版本
    pub fn confirm_script(&mut self, cx: &mut Context<Self>) -> Task<Result<i64, Error>> {
        let Some(project) = self.project.clone() else { return Task::ready(Err(Error::Server(String::new()))) };
        let client = self.client.clone();
        let epoch = self.epoch;

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.confirm_script(&project).await }).await;
            let result = result.unwrap_or_else(|_| Err(Error::Server(String::new())));

            if let Ok(version) = &result {
                let version = *version;
                let _ = this.update(cx, |this, cx| {
                    if this.epoch == epoch {
                        if let Some(board) = this.board.as_mut() {
                            board.project.script_confirmed_version = version;
                        }
                        cx.notify();
                    }
                });
            }

            result
        })
    }

    /// 剧本的历史版本，新的在前
    pub fn script_versions(&mut self, cx: &mut Context<Self>) -> Task<Result<Vec<ScriptVersionSummary>, Error>> {
        let Some(project) = self.project.clone() else { return Task::ready(Ok(Vec::new())) };
        let client = self.client.clone();

        cx.background_spawn(async move {
            shotpoet_core::spawn(async move { client.script_versions(&project).await })
                .await
                .unwrap_or_else(|_| Err(Error::Server(String::new())))
        })
    }

    pub fn script_version(&mut self, number: i64, cx: &mut Context<Self>) -> Task<Result<ScriptVersionDetail, Error>> {
        let Some(project) = self.project.clone() else { return Task::ready(Err(Error::Server(String::new()))) };
        let client = self.client.clone();

        cx.background_spawn(async move {
            shotpoet_core::spawn(async move { client.script_version(&project, number).await })
                .await
                .unwrap_or_else(|_| Err(Error::Server(String::new())))
        })
    }

    /// 把历史版本恢复为新版本，成功后重新读取工作台
    pub fn restore_script(&mut self, number: i64, cx: &mut Context<Self>) -> Task<Result<i64, Error>> {
        let Some(project) = self.project.clone() else { return Task::ready(Err(Error::Server(String::new()))) };
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.restore_script(&project, number).await }).await;
            let result = result.unwrap_or_else(|_| Err(Error::Server(String::new())));

            if result.is_ok() {
                let _ = this.update(cx, |this, cx| this.reload_board(cx));
            }

            result
        })
    }

    /// 强制重新读取当前项目的工作台
    pub fn reload_board(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        let epoch = self.epoch;
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.workspace(&project).await }).await;

            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                if let Ok(Ok(board)) = result {
                    this.board = Some(board);
                    this.rebuild_sources();
                    this.prefetch(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 分集的增删改与排序：成功后重新读取工作台
    fn episode_action<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        run: impl FnOnce(std::sync::Arc<Client>, String) -> std::pin::Pin<Box<dyn Future<Output = Result<T, Error>> + Send>> + Send + 'static,
    ) -> Task<Result<T, Error>> {
        let Some(project) = self.project.clone() else { return Task::ready(Err(Error::Server(String::new()))) };
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(run(client, project)).await;
            let result = result.unwrap_or_else(|_| Err(Error::Server(String::new())));

            if result.is_ok() {
                let _ = this.update(cx, |this, cx| this.reload_board(cx));
            }

            result
        })
    }

    /// 在项目末尾新增一集
    pub fn add_episode(&mut self, title: String, cx: &mut Context<Self>) -> Task<Result<Episode, Error>> {
        self.episode_action(cx, move |client, project| Box::pin(async move { client.add_episode(&project, &title).await }))
    }

    /// 在第 `index` 个位置插入一集
    pub fn insert_episode(&mut self, index: usize, title: String, cx: &mut Context<Self>) -> Task<Result<Episode, Error>> {
        self.episode_action(cx, move |client, project| Box::pin(async move { client.insert_episode(&project, index, &title).await }))
    }

    /// 按给出的集标识顺序重排各集
    pub fn reorder_episodes(&mut self, keys: Vec<String>, cx: &mut Context<Self>) -> Task<Result<(), Error>> {
        self.episode_action(cx, move |client, project| Box::pin(async move { client.reorder_episodes(&project, &keys).await }))
    }

    pub fn update_episode(&mut self, key: String, settings: EpisodeSettings, cx: &mut Context<Self>) -> Task<Result<(), Error>> {
        self.episode_action(cx, move |client, _| Box::pin(async move { client.update_episode(&key, &settings).await }))
    }

    pub fn delete_episode(&mut self, key: String, cx: &mut Context<Self>) -> Task<Result<(), Error>> {
        self.episode_action(cx, move |client, _| Box::pin(async move { client.delete_episode(&key).await }))
    }

    /// Agent 是否正在写剧本
    pub fn writing_script(&self) -> bool {
        self.session.as_ref().is_some_and(|session| session.step == "writing_script")
    }
}
