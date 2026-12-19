//! 「我的模型」：账户接入的自部署或其他云产品的视频模型，不扣积分，只在客户端打开时由本机执行

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::channels::{KeyState, OwnModel, OwnModelInput, OwnModelSpec};

use super::channels::key_label;
use super::mcp::form_card;
use super::parts::*;
use crate::i18n::{t, translate_server};
use crate::store::{AppStore, Load};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::menu::{Entry, Item, MenuEvent, MenuView};
use crate::ui::popup::{Align, BoundsCell, CellMap, Place, Side, popup};
use crate::ui::{button, dialog, field, segmented, switch, toast};

/// 接口类型：默认地址与示例模型；`modes` 是执行器的适配能承接的生成方式；`key_format` 表示凭证不是单个 API Key；`hint` 表示上游模型 ID 下方有填写说明；`workflow` 表示要提供工作流文件
struct Kind {
    value: &'static str,
    base_url: &'static str,
    model: &'static str,
    modes: &'static [&'static str],
    key_format: bool,
    hint: bool,
    workflow: bool,
}

const TEXT_IMAGE: &[&str] = &["text", "image"];

const KINDS: [Kind; 15] = [
    Kind {
        value: "ark",
        base_url: "https://ark.cn-beijing.volces.com/api/v3",
        model: "doubao-seedance-1-0-pro-250528",
        modes: &["text", "image", "reference"],
        key_format: false,
        hint: false,
        workflow: false,
    },
    Kind {
        value: "openai",
        base_url: "https://api.openai.com/v1",
        model: "sora-2",
        modes: TEXT_IMAGE,
        key_format: false,
        hint: false,
        workflow: false,
    },
    Kind {
        value: "gemini",
        base_url: "https://generativelanguage.googleapis.com",
        model: "veo-3.1-generate-preview",
        modes: TEXT_IMAGE,
        key_format: false,
        hint: false,
        workflow: false,
    },
    Kind {
        value: "dashscope",
        base_url: "https://dashscope.aliyuncs.com/api/v1",
        model: "wan2.7-t2v",
        modes: TEXT_IMAGE,
        key_format: false,
        hint: false,
        workflow: false,
    },
    Kind {
        value: "xai",
        base_url: "https://api.x.ai/v1",
        model: "grok-imagine-video",
        modes: TEXT_IMAGE,
        key_format: false,
        hint: false,
        workflow: false,
    },
    Kind {
        value: "minimax",
        base_url: "https://api.minimax.io/v1",
        model: "MiniMax-Hailuo-02",
        modes: TEXT_IMAGE,
        key_format: false,
        hint: false,
        workflow: false,
    },
    Kind {
        value: "kling",
        base_url: "https://api-singapore.klingai.com/v1",
        model: "kling-v2-1-master",
        modes: TEXT_IMAGE,
        key_format: true,
        hint: false,
        workflow: false,
    },
    Kind {
        value: "vidu",
        base_url: "https://api.vidu.com/ent/v2",
        model: "viduq3-pro",
        modes: TEXT_IMAGE,
        key_format: false,
        hint: false,
        workflow: false,
    },
    Kind {
        value: "tencent-vod",
        base_url: "https://vod.tencentcloudapi.com",
        model: "Hunyuan:1.5",
        modes: TEXT_IMAGE,
        key_format: true,
        hint: false,
        workflow: false,
    },
    Kind {
        value: "runway",
        base_url: "https://api.dev.runwayml.com/v1",
        model: "gen4.5",
        modes: TEXT_IMAGE,
        key_format: false,
        hint: false,
        workflow: false,
    },
    Kind {
        value: "luma",
        base_url: "https://agents.lumalabs.ai/v1",
        model: "ray-3.2",
        modes: TEXT_IMAGE,
        key_format: false,
        hint: false,
        workflow: false,
    },
    Kind {
        value: "pika",
        base_url: "https://api.dev.pika.art",
        model: "pika/pika-2.5/text-to-video",
        modes: TEXT_IMAGE,
        key_format: false,
        hint: true,
        workflow: false,
    },
    Kind {
        value: "replicate",
        base_url: "https://api.replicate.com/v1",
        model: "google/veo-3.1",
        modes: TEXT_IMAGE,
        key_format: false,
        hint: true,
        workflow: false,
    },
    Kind {
        value: "fal",
        base_url: "https://queue.fal.run",
        model: "fal-ai/veo3.1/image-to-video",
        modes: TEXT_IMAGE,
        key_format: false,
        hint: true,
        workflow: false,
    },
    Kind {
        value: "comfyui",
        base_url: "http://192.168.1.10:8188",
        model: "wan2.2-i2v",
        modes: TEXT_IMAGE,
        key_format: false,
        hint: false,
        workflow: true,
    },
];

const RATIOS: [&str; 7] = ["auto", "21:9", "16:9", "4:3", "1:1", "3:4", "9:16"];
const RESOLUTIONS: [&str; 8] = ["480p", "540p", "720p", "768p", "1080p", "1440p", "2K", "4K"];

fn kind_of(value: &str) -> &'static Kind {
    KINDS.iter().find(|kind| kind.value == value).unwrap_or(&KINDS[0])
}

/// 选定的 ComfyUI 工作流：文件名、内容与由它决定的生成方式
#[derive(Clone)]
struct Workflow {
    name: String,
    text: String,
    mode: &'static str,
}

/// 读取 ComfyUI 的工作流文件：须是 Export (API) 导出的 JSON（每个节点带 `class_type`）且含 `{{prompt}}`，含 `{{image}}` 时为首帧，否则为文生视频；不符合时返回错误文案的键
fn read_workflow(name: String, text: String) -> Result<Workflow, &'static str> {
    let nodes: serde_json::Value = serde_json::from_str(&text).map_err(|_| "account.ownModels.workflowInvalid")?;
    let valid = nodes.as_object().is_some_and(|nodes| !nodes.is_empty() && nodes.values().all(|node| node.get("class_type").is_some()));

    if !valid {
        return Err("account.ownModels.workflowInvalid");
    }
    if !text.contains("{{prompt}}") {
        return Err("account.ownModels.workflowPrompt");
    }

    let mode = if text.contains("{{image}}") { "image" } else { "text" };

    Ok(Workflow { name, text, mode })
}

#[derive(Clone, PartialEq)]
enum Open {
    Form,
    Kind,
    Delete(String),
}

struct Form {
    existing: Option<OwnModel>,
    provider: String,
    modes: Vec<String>,
    ratios: Vec<String>,
    resolutions: Vec<String>,
    sound: String,
    workflow: Option<Workflow>,
}

pub struct OwnModelsSection {
    store: Entity<AppStore>,
    open: Option<Open>,
    form: Option<Form>,
    menu: Option<(Entity<MenuView>, Subscription)>,
    cells: CellMap,
    kind_cell: BoundsCell,
    name: Entity<InputState>,
    base_url: Entity<InputState>,
    upstream: Entity<InputState>,
    api_key: Entity<InputState>,
    durations: Entity<InputState>,
    max_references: Entity<InputState>,
    busy: bool,
    error: String,
    /// 选定工作流后填入的工作流名称，下次绘制时写入输入框
    pending_name: Option<String>,
    holders: std::cell::RefCell<std::collections::HashMap<EntityId, String>>,
    focus_pending: Option<Entity<InputState>>,
}

impl OwnModelsSection {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        let name = cx.new(|cx| InputState::new(window, cx));
        let base_url = cx.new(|cx| InputState::new(window, cx));
        let upstream = cx.new(|cx| InputState::new(window, cx));
        let api_key = cx.new(|cx| InputState::new(window, cx).masked(true));
        let durations = cx.new(|cx| InputState::new(window, cx).placeholder("5, 10"));
        let max_references = cx.new(|cx| InputState::new(window, cx));

        for input in [name.clone(), base_url.clone(), upstream.clone(), api_key.clone(), durations.clone()] {
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit(cx);
                }
            })
            .detach();
        }
        cx.subscribe_in(&max_references.clone(), window, move |_, input, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                let clean: String = value.chars().filter(char::is_ascii_digit).take(2).collect();
                if clean != value {
                    input.update(cx, |input, cx| input.set_value(clean, window, cx));
                }
            }
        })
        .detach();

        Self {
            store,
            open: None,
            form: None,
            menu: None,
            cells: CellMap::default(),
            kind_cell: BoundsCell::default(),
            name,
            base_url,
            upstream,
            api_key,
            durations,
            max_references,
            busy: false,
            error: String::new(),
            pending_name: None,
            holders: Default::default(),
            focus_pending: None,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.open = None;
            self.menu = None;
            cx.notify();
        }
    }

    fn open_form(&mut self, existing: Option<OwnModel>, window: &mut Window, cx: &mut Context<Self>) {
        let spec = existing.as_ref().map(|model| model.spec.clone());
        let provider = existing.as_ref().map_or("ark".to_owned(), |model| model.provider.clone());
        let chosen = kind_of(&provider);
        let modes: Vec<String> = spec
            .as_ref()
            .map_or_else(|| TEXT_IMAGE.iter().map(|mode| (*mode).to_owned()).collect(), |spec| spec.modes.clone())
            .into_iter()
            .filter(|mode| chosen.modes.contains(&mode.as_str()))
            .collect();
        let ratios = spec
            .as_ref()
            .filter(|spec| !spec.ratios.is_empty())
            .map_or_else(|| vec!["16:9".to_owned(), "9:16".to_owned()], |spec| spec.ratios.clone());
        let resolutions = spec
            .as_ref()
            .filter(|spec| !spec.resolutions.is_empty())
            .map_or_else(|| vec!["720p".to_owned(), "1080p".to_owned()], |spec| spec.resolutions.clone());
        let durations = spec
            .as_ref()
            .filter(|spec| !spec.durations.is_empty())
            .map_or_else(|| "5, 10".to_owned(), |spec| spec.durations.iter().map(i64::to_string).collect::<Vec<_>>().join(", "));
        let references = spec.as_ref().map_or(4, |spec| spec.max_references);
        let sound = spec.as_ref().map(|spec| spec.sound.clone()).filter(|sound| sound == "on" || sound == "off").unwrap_or_default();
        let (name, base_url, upstream) = existing
            .as_ref()
            .map_or_else(Default::default, |model| (model.name.clone(), model.base_url.clone(), model.upstream_model.clone()));

        self.name.update(cx, |input, cx| input.set_value(name, window, cx));
        self.base_url.update(cx, |input, cx| input.set_value(base_url, window, cx));
        self.upstream.update(cx, |input, cx| input.set_value(upstream, window, cx));
        self.api_key.update(cx, |input, cx| input.set_value("", window, cx));
        self.durations.update(cx, |input, cx| input.set_value(durations, window, cx));
        self.max_references.update(cx, |input, cx| input.set_value(references.to_string(), window, cx));
        self.form = Some(Form { existing, provider, modes, ratios, resolutions, sound, workflow: None });
        self.focus_pending = Some(self.name.clone());
        self.error.clear();
        self.menu = None;
        self.open = Some(Open::Form);
        cx.notify();
    }

    fn pick_kind(&mut self, value: &str, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else { return };
        let supported = kind_of(value).modes;

        form.provider = value.to_owned();
        form.modes.retain(|mode| supported.contains(&mode.as_str()));
        if form.modes.is_empty() {
            form.modes.push("text".to_owned());
        }
        cx.notify();
    }

    fn open_kinds(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let me = cx.entity().downgrade();
        let entries = KINDS
            .iter()
            .map(|kind| {
                let me = me.clone();

                Entry::Item(
                    Item::new(t(&format!("account.ownModels.providers.{}", kind.value)), move |_, cx| {
                        let _ = me.update(cx, |this, cx| this.pick_kind(kind.value, cx));
                    })
                    .checked(form.provider == kind.value),
                )
            })
            .collect();
        let view = cx.new(|_| MenuView::new(entries, f32::from(self.kind_cell.get().size.width).max(160.)).max_height(320.));
        let subscription = cx.subscribe(&view, |this, _, _: &MenuEvent, cx| {
            this.menu = None;
            this.open = Some(Open::Form);
            cx.notify();
        });

        self.menu = Some((view, subscription));
        self.open = Some(Open::Kind);
        cx.notify();
    }

    fn pick_workflow(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();

            let _ = this.update(cx, |this, cx| {
                match read_workflow(name.clone(), text) {
                    Ok(workflow) => {
                        if this.upstream.read(cx).value().is_empty() {
                            this.pending_name = Some(name.trim_end_matches(".json").chars().take(128).collect());
                        }
                        if let Some(form) = &mut this.form {
                            form.workflow = Some(workflow);
                        }
                        this.error.clear();
                    }
                    Err(key) => this.error = t(key),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_chip(list: &mut Vec<String>, value: String) {
        match list.iter().position(|item| *item == value) {
            Some(index) => {
                list.remove(index);
            }
            None => list.push(value),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        if self.busy {
            return;
        }

        let name = self.name.read(cx).value().trim().to_owned();
        let upstream = self.upstream.read(cx).value().trim().to_owned();
        let key = self.api_key.read(cx).value().trim().to_owned();
        let base_url = self.base_url.read(cx).value().trim().trim_end_matches('/').to_owned();
        let defaults = kind_of(&form.provider);
        let comfy = defaults.workflow;
        let saved = self.store.read(cx).acct.saved.clone();
        let state = form.existing.as_ref().map(|model| model.key_state(&saved));
        let key_required = form.existing.as_ref().is_none_or(|model| state != Some(KeyState::Saved) || base_url != model.base_url);
        let workflow_required = comfy && (form.existing.is_none() || state == Some(KeyState::Missing));

        if name.is_empty() || upstream.is_empty() {
            return;
        }
        if key_required && key.is_empty() && !comfy {
            self.error = t("account.channels.keyRequired");
            return cx.notify();
        }
        if workflow_required && form.workflow.is_none() {
            self.error = t("account.ownModels.workflowRequired");
            return cx.notify();
        }

        let modes = if comfy && let Some(workflow) = &form.workflow { vec![workflow.mode.to_owned()] } else { form.modes.clone() };
        let references: i64 =
            if form.modes.iter().any(|mode| mode == "reference") { self.max_references.read(cx).value().parse().unwrap_or(0) } else { 0 };
        let durations: Vec<i64> = self
            .durations
            .read(cx)
            .value()
            .split(|c: char| c == ',' || c.is_whitespace() || c == '，' || c == '、')
            .filter_map(|part| part.parse::<i64>().ok())
            .filter(|value| *value > 0)
            .collect();
        let spec = OwnModelSpec {
            modes,
            ratios: form.ratios.clone(),
            resolutions: form.resolutions.clone(),
            durations,
            max_references: references,
            sound: form.sound.clone(),
        };
        let input = OwnModelInput { name, provider: form.provider.clone(), base_url, upstream_model: upstream, spec, enabled: None };
        let existing = form.existing.as_ref().map(|model| model.key.clone());
        let adding = existing.is_none();
        let api_key =
            if comfy { (!key.is_empty() || key_required).then_some(key.clone()) } else { (!key.is_empty()).then_some(key.clone()) };
        let workflow = form.workflow.as_ref().map(|workflow| workflow.text.clone());
        let save = !key.is_empty() || (comfy && (key_required || workflow.is_some()));
        let me = cx.entity().downgrade();

        self.busy = true;
        self.error.clear();
        self.store.update(cx, |store, cx| {
            store.save_own_model(
                existing,
                input,
                api_key,
                workflow,
                save,
                move |result, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.busy = false;
                        match result {
                            Ok(()) => {
                                this.open = None;
                                toast::show(cx, t(if adding { "account.ownModels.added" } else { "account.ownModels.saved" }), true);
                            }
                            Err(message) => this.error = message,
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });
        cx.notify();
    }

    fn form_card(&self, window: &mut Window, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.form.as_ref()?;
        let weak = cx.entity().downgrade();
        let defaults = kind_of(&form.provider);
        let comfy = defaults.workflow;
        let saved = self.store.read(cx).acct.saved.clone();
        let state = form.existing.as_ref().map(|model| model.key_state(&saved));
        let base_url = self.base_url.read(cx).value().trim().trim_end_matches('/').to_owned();
        let key_required = form.existing.as_ref().is_none_or(|model| state != Some(KeyState::Saved) || base_url != model.base_url);
        let workflow_required = comfy && (form.existing.is_none() || state == Some(KeyState::Missing));
        let title = form.existing.as_ref().map_or_else(
            || t("account.ownModels.add"),
            |model| crate::i18n::t_with("account.channels.editTitle", &[("name", model.name.clone())]),
        );
        let key_placeholder = if key_required {
            if defaults.key_format {
                t(&format!("account.ownModels.keyFormats.{}", form.provider))
            } else {
                t(if comfy { "account.ownModels.apiKeyOptional" } else { "account.channels.apiKeyPlaceholder" })
            }
        } else {
            t("account.channels.apiKeyKeep")
        };

        for (input, text) in [
            (&self.base_url, defaults.base_url.to_owned()),
            (&self.upstream, defaults.model.to_owned()),
            (&self.api_key, key_placeholder),
            (&self.name, t("account.ownModels.namePlaceholder")),
        ] {
            let key = input.entity_id();
            if self.holders.borrow().get(&key) != Some(&text) {
                self.holders.borrow_mut().insert(key, text.clone());
                input.update(cx, |input, cx| input.set_placeholder(text, window, cx));
            }
        }

        let mut body = div().child(labeled(t("account.channels.name"), field::input(&self.name, window, cx), p));

        body = match &form.existing {
            Some(model) => body.child(
                div().mt(px(12.)).t_caption().text_color(p.tertiary).child(t(&format!("account.ownModels.providers.{}", model.provider))),
            ),
            None => {
                let me = weak.clone();

                body.child(labeled(
                    t("account.ownModels.provider"),
                    div().relative().child(self.kind_cell.track()).child(
                        select_trigger("select-kind", t(&format!("account.ownModels.providers.{}", form.provider)), false, p).on_click(
                            move |_, _, cx| {
                                let _ = me.update(cx, |this, cx| this.open_kinds(cx));
                            },
                        ),
                    ),
                    p,
                ))
            }
        };

        body = body
            .child(labeled(
                t(if comfy { "account.ownModels.baseUrlRequired" } else { "account.channels.baseUrl" }),
                field::input(&self.base_url, window, cx),
                p,
            ))
            .child(labeled(
                t(if comfy { "account.ownModels.workflowName" } else { "account.ownModels.upstreamModel" }),
                field::input(&self.upstream, window, cx),
                p,
            ))
            .when(defaults.hint, |body| {
                body.child(
                    div()
                        .mt(px(4.))
                        .t_caption()
                        .text_color(p.tertiary)
                        .child(t(&format!("account.ownModels.modelHints.{}", form.provider))),
                )
            });

        if comfy {
            let me = weak.clone();
            let text = form.workflow.as_ref().map_or_else(
                || t(if workflow_required { "account.ownModels.workflowChoose" } else { "account.ownModels.workflowKeep" }),
                |workflow| workflow.name.clone(),
            );

            body = body.child(
                labeled(
                    t("account.ownModels.workflow"),
                    select_trigger("pick-workflow", text, form.workflow.is_none(), p).on_click(move |_, _, cx| {
                        let _ = me.update(cx, |this, cx| this.pick_workflow(cx));
                    }),
                    p,
                )
                .child(div().mt(px(4.)).t_caption().text_color(p.tertiary).child(t("account.ownModels.workflowHint"))),
            );
        }

        body = body.child(labeled(t("account.channels.apiKey"), field::input(&self.api_key, window, cx), p));

        if comfy {
            if form.workflow.is_some() || form.existing.is_some() {
                let modes: Vec<String> = form.workflow.as_ref().map_or(form.modes.clone(), |workflow| vec![workflow.mode.to_owned()]);

                body =
                    body.child(div().mt(px(12.)).h_flex().t_caption().text_color(p.secondary).child(t("account.ownModels.modes")).child(
                        div().ml(px(8.)).text_color(p.primary).child(
                            modes.iter().map(|mode| t(&format!("account.ownModels.modeNames.{mode}"))).collect::<Vec<_>>().join(", "),
                        ),
                    ));
            }
        } else {
            let on = form.modes.clone();
            let options = defaults
                .modes
                .iter()
                .map(|mode| ((*mode).to_owned(), t(&format!("account.ownModels.modeNames.{mode}")), on.iter().any(|item| item == mode)))
                .collect();

            body = body.child(div().mt(px(12.)).child(field_label(t("account.ownModels.modes"), p)).child(chips(
                "mode-chip",
                options,
                callback(cx, |this: &mut Self, value: String, _, cx| {
                    if let Some(form) = &mut this.form {
                        Self::toggle_chip(&mut form.modes, value);
                    }
                    cx.notify();
                }),
                p,
            )));
        }

        if form.modes.iter().any(|mode| mode == "reference") {
            body = body.child(labeled(t("account.ownModels.maxReferences"), field::input(&self.max_references, window, cx), p));
        }

        let ratios = RATIOS
            .iter()
            .map(|ratio| {
                (
                    (*ratio).to_owned(),
                    if *ratio == "auto" { t("common.ratioAuto") } else { (*ratio).to_owned() },
                    form.ratios.iter().any(|item| item == ratio),
                )
            })
            .collect();
        let resolutions = RESOLUTIONS
            .iter()
            .map(|resolution| ((*resolution).to_owned(), (*resolution).to_owned(), form.resolutions.iter().any(|item| item == resolution)))
            .collect();
        let sound = form.sound.clone();
        let sound_options = vec![
            (String::new(), SharedString::from(t("account.ownModels.soundOptional"))),
            ("on".to_owned(), t("account.ownModels.soundOn").into()),
            ("off".to_owned(), t("account.ownModels.soundOff").into()),
        ];
        let set_sound = callback(cx, |this: &mut Self, value: String, _, cx| {
            if let Some(form) = &mut this.form {
                form.sound = value;
            }
            cx.notify();
        });

        body = body
            .child(div().mt(px(12.)).child(field_label(t("account.ownModels.ratios"), p)).child(chips(
                "ratio-chip",
                ratios,
                callback(cx, |this: &mut Self, value: String, _, cx| {
                    if let Some(form) = &mut this.form {
                        Self::toggle_chip(&mut form.ratios, value);
                    }
                    cx.notify();
                }),
                p,
            )))
            .child(div().mt(px(12.)).child(field_label(t("account.ownModels.resolutions"), p)).child(chips(
                "resolution-chip",
                resolutions,
                callback(cx, |this: &mut Self, value: String, _, cx| {
                    if let Some(form) = &mut this.form {
                        Self::toggle_chip(&mut form.resolutions, value);
                    }
                    cx.notify();
                }),
                p,
            )))
            .child(labeled(t("account.ownModels.durations"), field::input(&self.durations, window, cx), p))
            .child(labeled(
                t("account.ownModels.sound"),
                segmented::segmented("sound", sound_options, &sound, cx, move |value, window, cx| set_sound(value, window, cx)),
                p,
            ));

        let disabled = self.busy || self.name.read(cx).value().trim().is_empty() || self.upstream.read(cx).value().trim().is_empty();
        let (cancel, save) = (weak.clone(), weak);
        let buttons = vec![
            button::outline("model-cancel", t("common.cancel"))
                .disabled(self.busy)
                .on_click(move |_, _, cx| {
                    let _ = cancel.update(cx, |this, cx| this.close(cx));
                })
                .into_any_element(),
            button::primary("model-save", t(if form.existing.is_some() { "account.channels.save" } else { "account.channels.addButton" }))
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    let _ = save.update(cx, |this, cx| this.submit(cx));
                })
                .into_any_element(),
        ];

        Some(
            div()
                .id("own-form")
                .max_h(px(f32::from(window.viewport_size().height) - 32.))
                .overflow_y_scroll()
                .rounded(px(20.))
                .child(form_card(p, 416., title, body.into_any_element(), &self.error, buttons))
                .into_any_element(),
        )
    }
}

impl Render for OwnModelsSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (models, saved, secure) = {
            let store = self.store.read(cx);

            (store.acct.own_models.clone(), store.acct.saved.clone(), store.acct.secure)
        };
        let weak = cx.entity().downgrade();
        let add_cell = self.cells.get("add");

        if let Some(name) = self.pending_name.take() {
            self.upstream.update(cx, |input, cx| input.set_value(name, window, cx));
        }

        let cols = [Col::Fr(1.), Col::Fr(1.2), Col::Px(88.), Col::Px(56.), Col::Px(128.)];
        let mut table = div().mt(px(16.)).child(table_header(
            &cols,
            header_labels(&[
                "account.channels.name",
                "account.ownModels.upstreamModel",
                "account.channels.apiKey",
                "account.channels.enabled",
                "",
            ]),
            false,
            p,
        ));

        match &models {
            Load::Ready(list) => {
                if list.is_empty() {
                    table = table.child(table_empty(t("account.ownModels.empty"), p));
                }

                for model in list {
                    let state = model.key_state(&saved);
                    let (edit_model, toggle_model, delete_key) = (model.clone(), model.clone(), model.key.clone());
                    let store = self.store.clone();
                    let edit_cell = self.cells.get(&format!("edit-{}", model.key));
                    let delete_cell = self.cells.get(&format!("delete-{}", model.key));

                    table = table.child(table_row(
                        &cols,
                        vec![
                            div()
                                .w_full()
                                .pr(px(16.))
                                .h_flex()
                                .gap(px(8.))
                                .child(div().truncate().flex_shrink_0().max_w(px(160.)).child(model.name.clone()))
                                .child(
                                    div()
                                        .truncate()
                                        .text_color(p.tertiary)
                                        .child(t(&format!("account.ownModels.providers.{}", model.provider))),
                                )
                                .into_any_element(),
                            div().truncate().pr(px(16.)).text_color(p.secondary).child(model.upstream_model.clone()).into_any_element(),
                            div()
                                .truncate()
                                .pr(px(16.))
                                .text_color(if state == KeyState::Saved { p.secondary } else { p.warning })
                                .child(t(&format!("account.channels.keys.{}", key_label(state))))
                                .into_any_element(),
                            div()
                                .child(switch::switch(
                                    SharedString::from(format!("model-on-{}", model.key)),
                                    model.enabled,
                                    window,
                                    cx,
                                    move |next, _, cx| store.update(cx, |store, cx| store.toggle_own_model(toggle_model.clone(), next, cx)),
                                ))
                                .into_any_element(),
                            div()
                                .w_full()
                                .h_flex()
                                .justify_end()
                                .gap(px(8.))
                                .pr(px(8.))
                                .child(
                                    div().relative().child(edit_cell.track()).child(
                                        button::outline(
                                            SharedString::from(format!("edit-model-{}", model.key)),
                                            t("account.channels.edit"),
                                        )
                                        .small()
                                        .disabled(!secure)
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| this.open_form(Some(edit_model.clone()), window, cx)),
                                        ),
                                    ),
                                )
                                .child(
                                    div().relative().child(delete_cell.track()).child(
                                        button::outline(
                                            SharedString::from(format!("delete-model-{}", model.key)),
                                            t("account.channels.delete"),
                                        )
                                        .small()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open = Some(Open::Delete(delete_key.clone()));
                                            cx.notify();
                                        })),
                                    ),
                                )
                                .into_any_element(),
                        ],
                        p,
                    ));
                }
            }
            Load::Failed(_) => table = table.child(table_empty(t("account.loadFailed"), p)),
            _ => {}
        }

        let section = div()
            .mt(px(48.))
            .child(section_title(t("account.ownModels.title"), true, p))
            .child(
                div()
                    .mt(px(16.))
                    .h_flex()
                    .items_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().t_body_strong().child(t("account.ownModels.add")))
                            .child(div().mt(px(8.)).t_caption().text_color(p.tertiary).child(t("account.ownModels.addHint"))),
                    )
                    .child(
                        div().relative().child(add_cell.track()).child(
                            button::outline("add-model", t("account.ownModels.add"))
                                .disabled(!secure)
                                .on_click(cx.listener(|this, _, window, cx| this.open_form(None, window, cx))),
                        ),
                    ),
            )
            .child(table);

        let overlay = match self.open.clone() {
            None => None,
            Some(Open::Form) | Some(Open::Kind) => {
                let anchor = self
                    .form
                    .as_ref()
                    .and_then(|form| form.existing.as_ref())
                    .map_or_else(|| add_cell.get(), |model| self.cells.get(&format!("edit-{}", model.key)).get());
                let dismiss = weak.clone();
                let back = weak.clone();
                let menu = self.menu.as_ref().map(|(view, _)| view.clone());
                let target = self.kind_cell.get();

                self.form_card(window, p, cx).map(|card| {
                    div()
                        .child(popup(window, cx, anchor, Place::new(Side::Below, Align::End, 8.), card, move |_, cx| {
                            let _ = dismiss.update(cx, |this, cx| this.close(cx));
                        }))
                        .children(menu.map(|view| {
                            popup(window, cx, target, Place::new(Side::Below, Align::Start, 4.).menu(), view, move |_, cx| {
                                let _ = back.update(cx, |this, cx| {
                                    this.menu = None;
                                    this.open = Some(Open::Form);
                                    cx.notify();
                                });
                            })
                        }))
                        .into_any_element()
                })
            }
            Some(Open::Delete(key)) => models.ready().and_then(|list| list.iter().find(|model| model.key == key)).map(|model| {
                let (cancel, accept, dismiss) = (weak.clone(), weak.clone(), weak.clone());
                let delete_key = key.clone();
                let card = dialog::popover_confirm(
                    p,
                    crate::i18n::t_with("account.channels.deleteTitle", &[("name", model.name.clone())]),
                    t("account.ownModels.deleteDescription"),
                    t("account.channels.delete"),
                    false,
                    move |_, cx| {
                        let _ = cancel.update(cx, |this, cx| this.close(cx));
                    },
                    move |_, cx| {
                        let _ = accept.update(cx, |this, cx| {
                            this.open = None;
                            this.store.update(cx, |store, cx| store.delete_channel(delete_key.clone(), true, cx));
                            cx.notify();
                        });
                    },
                );

                popup(
                    window,
                    cx,
                    self.cells.get(&format!("delete-{key}")).get(),
                    Place::new(Side::Below, Align::End, 8.),
                    card,
                    move |_, cx| {
                        let _ = dismiss.update(cx, |this, cx| this.close(cx));
                    },
                )
                .into_any_element()
            }),
        };

        if let Some(input) = self.focus_pending.take() {
            input.update(cx, |input, cx| input.focus(window, cx));
        }

        div().child(section).children(overlay)
    }
}

#[allow(dead_code)]
fn unused(_: &str) -> String {
    translate_server("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn workflows_must_be_api_exports_with_a_prompt() {
        let text_only = r#"{"1":{"class_type":"KSampler","inputs":{"text":"{{prompt}}"}}}"#;
        let with_image = r#"{"1":{"class_type":"LoadImage","inputs":{"image":"{{image}}"}},"2":{"class_type":"CLIPTextEncode","inputs":{"text":"{{prompt}}"}}}"#;

        assert_eq!(read_workflow("a.json".into(), text_only.into()).unwrap().mode, "text");
        assert_eq!(read_workflow("b.json".into(), with_image.into()).unwrap().mode, "image");
        assert_eq!(read_workflow("c.json".into(), "not json".into()).err(), Some("account.ownModels.workflowInvalid"));
        assert_eq!(read_workflow("d.json".into(), r#"{"1":{"inputs":{}}}"#.into()).err(), Some("account.ownModels.workflowInvalid"));
        assert_eq!(read_workflow("e.json".into(), r#"{"1":{"class_type":"X"}}"#.into()).err(), Some("account.ownModels.workflowPrompt"));
    }

    #[::core::prelude::v1::test]
    fn provider_defaults_exist_for_every_kind() {
        assert_eq!(kind_of("comfyui").workflow, true);
        assert_eq!(kind_of("kling").key_format, true);
        assert_eq!(kind_of("nope").value, "ark");
        assert!(KINDS.iter().all(|kind| !kind.modes.is_empty()));
    }
}
