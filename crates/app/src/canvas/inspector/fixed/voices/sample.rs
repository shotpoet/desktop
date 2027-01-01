//! 音色试听。样本由站点提供，读过的保存在本机，同一时间只播放一段

use super::*;
use crate::store::error_message;
use crate::ui::wash::Wash as _;
use shotpoet_player::{Player, PlayerState, Source};
use std::path::PathBuf;

pub(super) struct Sample {
    model: String,
    voice: String,
    player: Option<Player>,
    _task: Task<()>,
}

/// 样本在本机的位置，标识只取字母、数字与连字符
fn cached(model: &str, voice: &str, language: &str) -> PathBuf {
    let plain = |text: &str| text.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect::<String>();
    shotpoet_core::paths::data_dir().join("voices").join(format!("{}.{}.{language}.mp3", plain(model), plain(voice)))
}

impl Entry {
    /// 试听使用的型号与音色，角色使用它保存的型号
    fn sample(&self, picker: &Voices) -> (String, String) {
        let model = self.role.as_ref().map_or(&picker.model, |role| &role.model);
        (string(model).to_owned(), self.voice.clone())
    }
}

impl Canvas {
    fn toggle_sample(&mut self, model: String, voice: String, cx: &mut Context<Self>) {
        let client = self.client(cx);
        let Some(picker) = &mut self.inspector.voices else { return };
        let same = picker.sample.take().is_some_and(|sample| sample.model == model && sample.voice == voice);
        cx.notify();
        if same {
            return;
        }
        let ticket = picker.query.entity_id();
        let (id, name) = (model.clone(), voice.clone());
        let task = cx.spawn(async move |this, cx| {
            let language = match crate::i18n::language() {
                Language::ZhCn | Language::ZhTw => "zh",
                _ => "en",
            };
            let loaded = shotpoet_core::spawn(async move {
                let file = cached(&id, &name, language);
                if !tokio::fs::try_exists(&file).await.unwrap_or(false) {
                    let bytes = client.voice_sample(&id, &name, language).await?;
                    let folder = file.parent().unwrap_or(&file).to_owned();
                    let target = file.clone();
                    let saved = tokio::task::spawn_blocking(move || {
                        std::fs::create_dir_all(&folder)?;
                        let mut temp = tempfile::NamedTempFile::new_in(&folder)?;
                        std::io::Write::write_all(&mut temp, &bytes)?;
                        temp.persist(target).map_err(|err| err.error).map(drop)
                    });
                    saved.await.map_err(std::io::Error::other).flatten().map_err(|err| Error::Server(err.to_string()))?;
                }
                Ok::<_, Error>(file)
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let file = match loaded {
                Ok(file) => file,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.end_sample(ticket, cx);
                        match error {
                            Error::Unauthorized => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                            error => {
                                let reason = error_message(&error);
                                toast::error(cx, if reason.is_empty() { t("canvas.audio.sampleFailed") } else { reason });
                            }
                        }
                    });
                    return;
                }
            };
            let opened = cx.background_executor().spawn(async move { Player::open(Source::path(file)) }).await;
            let Ok(player) = opened else {
                let _ = this.update(cx, |this, cx| {
                    this.end_sample(ticket, cx);
                    toast::error(cx, t("canvas.audio.sampleFailed"));
                });
                return;
            };
            let mut states = player.state_changes();
            player.play();
            let started = this.update(cx, |this, cx| {
                this.playback.stop(cx);
                this.pause_cut(cx);
                let picker = this.inspector.voices.as_mut().filter(|picker| picker.query.entity_id() == ticket);
                if let Some(sample) = picker.and_then(|picker| picker.sample.as_mut()) {
                    sample.player = Some(player);
                }
                cx.notify();
            });
            if started.is_err() {
                return;
            }
            while states.changed().await.is_ok() {
                if matches!(*states.borrow_and_update(), PlayerState::Ended | PlayerState::Error(_)) {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| this.end_sample(ticket, cx));
        });
        picker.sample = Some(Sample { model, voice, player: None, _task: task });
    }

    fn end_sample(&mut self, ticket: EntityId, cx: &mut Context<Self>) {
        if let Some(picker) = self.inspector.voices.as_mut().filter(|picker| picker.query.entity_id() == ticket)
            && let Some(sample) = picker.sample.take()
        {
            // 任务在自己的收尾里结束，先分离再释放播放器
            sample._task.detach();
            cx.notify();
        }
    }

    pub(super) fn sample_button(&self, picker: &Voices, entry: &Entry, index: usize, p: Palette, cx: &Context<Self>) -> AnyElement {
        let (model, voice) = entry.sample(picker);
        let current = picker.sample.as_ref().filter(|sample| sample.model == model && sample.voice == voice);
        let playing = current.is_some_and(|sample| sample.player.is_some());
        let label = if current.is_some() { "canvas.run.stop" } else { "canvas.audio.sample" };
        div()
            .id(("voice-sample", index))
            .size(px(26.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .wash(p.alpha2)
            .role(Role::Button)
            .aria_label(t(label))
            .tooltip(tooltip::text(t(label)))
            .child(if current.is_some() && !playing {
                progress_ring(("voice-loading", index), 16., p.accent).into_any_element()
            } else {
                icon(if playing { "pause" } else { "play" }, 16, if playing { p.accent } else { p.secondary }).into_any_element()
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_sample(model.clone(), voice.clone(), cx);
            }))
            .into_any_element()
    }
}
