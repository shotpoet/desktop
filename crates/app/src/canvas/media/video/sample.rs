//! 样片按原生成记录的输入方式报价，提交后把正式视频放在原节点下游

use super::*;
use crate::ui::{dialog, number::integer};
use chrono::{DateTime, Local, Utc};
use shotpoet_core::api::{
    account::Profile,
    models::{InputCounts, InputMode, Kind, Model, pricing_key},
};

const RESOLUTION: &str = "1080p";

#[derive(Clone, PartialEq)]
struct Sample {
    node: String,
    frame: String,
    version: String,
    output: String,
    index: usize,
    expires: DateTime<Utc>,
}

#[derive(Clone, PartialEq)]
struct Price {
    unit: i64,
    seconds: i64,
    total: i64,
    extra: bool,
    categories: Vec<String>,
}

impl Price {
    fn quote(node: &Value, model: &Model) -> Option<Self> {
        let g = &node["generation"];
        if model.kind != Kind::Video || g["model"] != model.id {
            return None;
        }
        let refs = array(&g["refs"]);
        let marked = array(&g["prompt"])
            .iter()
            .filter(|part| part["mark"].is_number() && !refs.contains(&part["image"]))
            .filter_map(|part| part["image"].as_str())
            .collect::<HashSet<_>>();
        let counts = InputCounts {
            references: (refs.len() + marked.len()) as u32,
            end_frame: g["endFrame"].as_str().is_some_and(|s| !s.is_empty()),
            videos: array(&g["videos"]).len() as u32,
            audios: array(&g["audios"]).len() as u32,
        };
        let mut mode = InputMode::of(Kind::Video, counts);
        if mode == InputMode::Image && g["singleSubject"] == true {
            mode = InputMode::Reference;
        }
        let tier = pricing_key(RESOLUTION, g["quality"].as_str().unwrap_or_default());
        let seconds = g["duration"].as_i64().filter(|n| *n > 0)?;
        let unit = model.timed_unit_price(&tier, mode, seconds).filter(|unit| *unit >= 0)?;
        let categories = model.free_categories_of(&tier).into_iter().map(str::to_owned).collect();
        Some(Self {
            seconds,
            unit,
            total: seconds.checked_mul(unit)?,
            extra: counts.videos > 0 && model.capabilities_of(Some(mode)).video_seconds,
            categories,
        })
    }

    fn check(&self, profile: &Profile) -> Result<(), Error> {
        let team = profile.workspace.as_ref();
        let balance = team.map_or(profile.credits, |team| team.credits);
        if self.total > balance {
            return Err(Error::Server(t("composer.notEnoughCredits")));
        }
        if let Some(left) = team.and_then(|team| team.cap.map(|cap| cap.saturating_sub(team.used).max(0)))
            && self.total > left
        {
            return Err(Error::Server(t_with("errors.team.memberCap", &[("count", integer(left))])));
        }
        let reserved = profile.free_credits_by_category.iter().fold(0i64, |sum, (category, credits)| {
            let idle = if self.categories.contains(category) { credits.saturating_sub(self.total).max(0) } else { *credits };
            sum.saturating_add(idle)
        });
        if self.total > balance.saturating_sub(reserved).max(0) {
            return Err(Error::Server(t("canvas.run.freeShort")));
        }
        Ok(())
    }
}

impl Sample {
    fn from(node: &Value) -> Option<Self> {
        let out = output(node);
        if node["kind"] != "generation" || media(node) != "video" || !layout::output_ready(out) {
            return None;
        }
        Some(Self {
            node: key(node).to_owned(),
            frame: node["frame"].as_str().unwrap_or_default().to_owned(),
            version: node["generation"]["key"].as_str().filter(|v| !v.is_empty())?.to_owned(),
            output: out["id"].as_str().filter(|v| !v.is_empty())?.to_owned(),
            index: layout::output_index(node),
            expires: DateTime::parse_from_rfc3339(out["draftExpiresAt"].as_str()?).ok()?.to_utc(),
        })
    }

    fn current(&self, canvas: &Canvas) -> bool {
        canvas.owner() && canvas.node(&self.node).is_some_and(|node| !canvas.locked(node) && Self::from(node).as_ref() == Some(self))
    }

    fn selected(&self, canvas: &Canvas) -> bool {
        !canvas.busy
            && !canvas.closing
            && !canvas.failed
            && canvas.selected.as_slice() == std::slice::from_ref(&self.node)
            && self.current(canvas)
    }

    fn matches(&self, snapshot: &Snapshot) -> bool {
        let content = &snapshot.content;
        content.nodes.iter().find(|n| key(n) == self.node).is_some_and(|node| {
            Self::from(node).as_ref() == Some(self)
                && !content.frames.iter().any(|f| f["key"] == node["frame"] && (f["locked"] == true || f["collapsed"] == true))
        })
    }
}

impl Canvas {
    pub(in crate::canvas::media) fn sample_button(&self, node: &Value, cx: &Context<Self>) -> Option<AnyElement> {
        let sample = Sample::from(node)?;
        if !self.owner() || self.locked(node) || sample.expires <= Utc::now() {
            return None;
        }
        let price = self.store.read(cx).model(node["generation"]["model"].as_str()?).and_then(|m| Price::quote(node, m));
        let title = t("create.finalize");
        let tip = t_with("canvasSample.expires", &[("time", sample.expires.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())]);
        let target = cx.weak_entity();
        let name = edit::title(node);
        Some(
            div()
                .px(px(16.))
                .pb(px(6.))
                .flex_none()
                .child(
                    button::outline("finalize-sample", title.clone())
                        .icon("finalize")
                        .small()
                        .disabled(self.busy || self.fetching || self.loading || self.closing)
                        .on_click(move |_, _, cx| {
                            let Some(price) = price.clone() else {
                                let _ = target.update(cx, |canvas, cx| canvas.store.update(cx, |s, cx| s.load_models(cx)));
                                return toast::error(cx, t("errors.generation.finalizeUnavailable"));
                            };
                            let mut text = t_with(
                                "canvasSample.confirm",
                                &[("name", name.clone()), ("seconds", price.seconds.to_string()), ("credits", integer(price.total))],
                            );
                            if price.extra {
                                text.push('\n');
                                text.push_str(&t_with("canvasSample.extra", &[("unit", integer(price.unit))]));
                            }
                            text.push('\n');
                            text.push_str(&tip);
                            let target = target.clone();
                            let sample = sample.clone();
                            dialog::confirm(
                                cx,
                                dialog::Confirm {
                                    title: title.clone().into(),
                                    text: text.into(),
                                    ok: t("common.finalize").into(),
                                    danger: false,
                                    on_ok: Rc::new(move |_, cx| {
                                        let _ = target.update(cx, |this, cx| this.start_sample(sample.clone(), price.clone(), cx));
                                    }),
                                },
                            );
                        }),
                )
                .into_any_element(),
        )
    }

    fn start_sample(&mut self, sample: Sample, price: Price, cx: &mut Context<Self>) {
        if self.fetching || self.loading || !sample.selected(self) {
            return toast::error(cx, t("canvas.history.changed"));
        }
        let scope = Scope::new(self, cx);
        let epoch = self.access_epoch;
        self.fetching = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let review = scope.clone();
            let checked = shotpoet_core::spawn(async move {
                let profile = review.profile().await?;
                let models = review.client.models().await?;
                Ok::<_, Error>((profile, models, review.snapshot().await))
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(t("create.generateFailed"))));
            let Ok(Some(body)) = this.update(cx, |this, cx| {
                if epoch != this.access_epoch {
                    return None;
                }
                let result = checked.and_then(|(profile, models, snapshot)| {
                    let snapshot = this.check_media_access(snapshot, cx)?;
                    if !scope.current(this, cx) || !sample.selected(this) || !sample.matches(&snapshot) {
                        return Err(Error::Server(t("canvas.history.changed")));
                    }
                    this.prepare_sample(&sample, &price, &profile, &models, cx)
                });
                match result {
                    Ok(body) => Some(body),
                    Err(error) => {
                        this.sample_failed(error, cx);
                        None
                    }
                }
            }) else {
                return;
            };
            let send = scope.clone();
            let submitted = shotpoet_core::spawn(async move {
                let (_, reply) = send.client.canvas_write(&send.key, Method::POST, "/api/generations", &body).await?;
                Ok::<_, Error>((reply, send.snapshot().await))
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(t("canvasSample.retry"))));
            let _ = this.update(cx, |this, cx| {
                if epoch != this.access_epoch {
                    return;
                }
                this.fetching = false;
                cx.notify();
                if !scope.current(this, cx) {
                    return this.sample_failed(Error::WorkspaceGone, cx);
                }
                match submitted {
                    Ok((reply, snapshot)) => this.finish_sample(&sample, &reply, snapshot, cx),
                    Err(error) => this.sample_failed(error, cx),
                }
            });
        })
        .detach();
    }

    fn prepare_sample(
        &mut self,
        sample: &Sample,
        price: &Price,
        profile: &Profile,
        models: &[Model],
        cx: &mut Context<Self>,
    ) -> Result<Value, Error> {
        if sample.expires <= Utc::now() {
            return Err(Error::Server(t("errors.generation.draftExpired")));
        }
        let node = self.node(&sample.node).ok_or_else(|| Error::Server(t("canvas.history.changed")))?;
        if models.iter().find_map(|m| Price::quote(node, m)).as_ref() != Some(price) {
            self.store.update(cx, |store, cx| store.load_models(cx));
            return Err(Error::Server(t("canvasSample.changed")));
        }
        price.check(profile)?;
        // 只有在画布已确认放入正式视频后，才为同一样片分配下一次请求编号
        let previous = self
            .samples
            .get(&sample.output)
            .filter(|(_, result)| result.is_empty() || !self.nodes.iter().any(|n| n["generation"]["key"] == *result));
        let request = previous.map(|(id, _)| id.clone()).unwrap_or_else(|| format!("{}-{}", self.client_key, new_key()));
        let g = &node["generation"];
        let body = json!({
            "kind":"video", "model":g["model"], "resolution":RESOLUTION, "quality":g["quality"].as_str().unwrap_or_default(),
            "ratio":g["ratio"], "duration":price.seconds, "sound":g["sound"] == true, "outputs":1,
            "source":sample.output, "finalize":sample.output, "maxUnitCredits":price.unit,
            "prompt":[layout::prompt(node)], "refs":[], "requestId":request
        });
        self.samples.insert(sample.output.clone(), (request, String::new()));
        Ok(body)
    }

    fn finish_sample(&mut self, sample: &Sample, reply: &Value, snapshot: Result<Snapshot, Error>, cx: &mut Context<Self>) {
        let verified = self.check_media_access(snapshot, cx);
        if (!self.owner() || self.denied)
            && let Err(error) = verified
        {
            return self.sample_failed(error, cx);
        }
        if !self.record_media_result(reply, cx) {
            return self.sample_failed(Error::Server(t("canvasSample.retry")), cx);
        }
        let generation = &reply["generation"];
        let id = key(generation);
        if let Some((_, result)) = self.samples.get_mut(&sample.output) {
            *result = id.to_owned();
        }
        if verified.as_ref().is_ok_and(|s| s.content.nodes.iter().any(|n| n["generation"]["key"] == id)) {
            self.refresh(cx);
        } else if !sample.current(self) || !verified.as_ref().is_ok_and(|s| sample.matches(s)) {
            toast::error(cx, t("canvasSample.detached"));
            self.load(true, cx);
        } else if !self.nodes.iter().any(|n| n["generation"]["key"] == id) {
            self.place_refinement(generation, &sample.node, cx);
        }
        if self.closing {
            self.close(cx);
        }
    }

    fn sample_failed(&mut self, error: Error, cx: &mut Context<Self>) {
        self.fetching = false;
        self.cancel_close();
        match error {
            Error::Unauthorized => self.store.update(cx, |_, cx| cx.emit(SessionExpired)),
            Error::WorkspaceGone if !self.denied => self.deny_access(cx),
            _ if self.denied || self.read_only => {}
            error => {
                self.store.update(cx, |s, cx| s.load_profile(cx));
                let message = match error {
                    Error::Network(_) | Error::Decode(_) | Error::Status { status: 408 | 500.., .. } => t("canvasSample.retry"),
                    _ => crate::store::chat::failure_text(&error, &t("create.generateFailed")),
                };
                toast::error(cx, message);
                self.load(true, cx);
            }
        }
        cx.notify();
    }
}
