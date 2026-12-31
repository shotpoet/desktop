//! 按站点精修报价筛选输出尺寸，图片按张、图层按层、视频按原片时长计费

use super::*;

const SMOOTH: u32 = 60;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::canvas::photo) enum Tool {
    Cutout,
    Image,
    Video,
    Layers,
    Depth,
}

impl Tool {
    pub(in crate::canvas::photo) fn title(self) -> &'static str {
        match self {
            Self::Cutout => "common.refine.cutout",
            Self::Image => "common.refine.image",
            Self::Video => "common.refine.video",
            Self::Layers => "common.refine.layers",
            Self::Depth => "common.refine.depth",
        }
    }

    pub(in crate::canvas::photo) fn available(self, out: &Value, quote: &Value) -> bool {
        if out["status"] != "succeeded" || !out["deletedAt"].is_null() || out["kind"] == "audio" || source(out).is_none() {
            return false;
        }
        if out["video"].is_string() {
            return self == Self::Video && !resolutions(quote, out).is_empty();
        }
        match self {
            Self::Cutout => unit(quote, "cutout") > 0,
            Self::Image => !upscalers(quote, out).is_empty(),
            Self::Layers => unit(quote, "layers") > 0,
            Self::Depth => unit(quote, "depth") > 0,
            Self::Video => false,
        }
    }
}

pub(super) fn source(out: &Value) -> Option<&str> {
    out["video"].as_str().or_else(|| out["file"].as_str()).or_else(|| out["image"].as_str()).filter(|s| s.starts_with("/api/files/"))
}

fn unit(quote: &Value, tier: &str) -> i64 {
    quote["credits"][tier].as_i64().unwrap_or_default().max(0)
}

fn dimensions(out: &Value) -> (u64, u64) {
    (out["width"].as_u64().unwrap_or_default(), out["height"].as_u64().unwrap_or_default())
}

pub(super) struct Upscaler {
    pub version: String,
    pub factors: Vec<u64>,
    price: i64,
}

fn upscalers(quote: &Value, out: &Value) -> Vec<Upscaler> {
    let (w, h) = dimensions(out);
    let (short, long) = (w.min(h), w.max(h));
    let pixels = quote["maxImagePixels"].as_u64().unwrap_or_default();
    array(&quote["upscalers"])
        .iter()
        .filter_map(|item| {
            let version = item["version"].as_str()?;
            let price = unit(quote, &format!("image:{version}"));
            if price == 0
                || short == 0
                || short < item["minShort"].as_u64()?
                || long > item["maxLong"].as_u64()?
                || item["maxShort"].as_u64().is_some_and(|n| n > 0 && short > n)
            {
                return None;
            }
            let edge = item["maxEdge"].as_u64()?;
            let factors: Vec<_> = [2, 4].into_iter().filter(|&f| long <= edge / f && short <= pixels / long / f / f).collect();
            (!factors.is_empty()).then(|| Upscaler { version: version.to_owned(), factors, price })
        })
        .collect()
}

pub(super) struct Resolution {
    pub label: String,
    larger: bool,
    normal: i64,
    smooth: i64,
}

fn resolutions(quote: &Value, out: &Value) -> Vec<Resolution> {
    let (w, h) = dimensions(out);
    let edge = w.min(h);
    if edge == 0 {
        return vec![];
    }
    let pixels = quote["maxVideoPixels"].as_f64().unwrap_or_default();
    let fps = out["fps"].as_f64().unwrap_or_default();
    array(&quote["resolutions"])
        .iter()
        .filter_map(|item| {
            let label = item["resolution"].as_str()?;
            let short = item["short"].as_f64()?;
            let scale = short / edge as f64;
            if edge as f64 > short * 1.05 || w as f64 * scale * h as f64 * scale > pixels {
                return None;
            }
            let high = unit(quote, &format!("video:{label}:high"));
            let normal = if fps <= 0. || fps.round() > 30. { high } else { unit(quote, &format!("video:{label}")) };
            let smooth = if (15.0..f64::from(SMOOTH)).contains(&fps) { high } else { 0 };
            (normal > 0 || smooth > 0).then(|| Resolution { label: label.to_owned(), larger: short > edge as f64 * 1.05, normal, smooth })
        })
        .collect()
}

#[derive(PartialEq)]
pub(super) struct Bill {
    pub body: Value,
    pub total: i64,
}

impl Review {
    pub(super) fn sizes(&self, quote: &Value) -> (Vec<Upscaler>, Vec<Resolution>) {
        match self.tool {
            Tool::Image => (upscalers(quote, &self.output), vec![]),
            Tool::Video => (vec![], resolutions(quote, &self.output)),
            _ => Default::default(),
        }
    }

    pub(in crate::canvas::photo) fn select_defaults(&mut self, quote: &Value) {
        let (models, sizes) = self.sizes(quote);
        if let Some(model) = models.iter().find(|m| m.version == self.version).or_else(|| models.first()) {
            self.version.clone_from(&model.version);
            if !model.factors.contains(&self.factor) {
                self.factor = model.factors[0];
            }
        }
        if let Some(size) =
            sizes.iter().find(|s| s.label == self.resolution).or_else(|| sizes.iter().find(|s| s.larger)).or_else(|| sizes.first())
        {
            self.resolution.clone_from(&size.label);
            self.smooth = size.normal == 0 || self.smooth && size.smooth > 0;
        }
    }

    pub(super) fn enlarged(&self) -> String {
        let (w, h) = dimensions(&self.output);
        format!("{} × {}", w * self.factor, h * self.factor)
    }

    pub(super) fn bill(&self, quote: &Value, cx: &App) -> Result<Bill, String> {
        let unavailable = || t("canvasRefine.unavailable");
        let (price, total, mut body) = match self.tool {
            Tool::Cutout => {
                let text = self.prompt.read(cx).value();
                let prompt = text.trim();
                if prompt.chars().count() > 500 {
                    return Err(t("canvasRefine.promptLimit"));
                }
                let price = unit(quote, if prompt.is_empty() { "cutout" } else { "cutout:prompt" });
                if price == 0 && !prompt.is_empty() {
                    return Err(t("canvasRefine.noPrompt"));
                }
                (price, price, json!({"tool":"cutout","prompt":prompt}))
            }
            Tool::Layers => {
                let price = unit(quote, "layers");
                (price, price.saturating_mul(self.count), json!({"tool":"layers","count":self.count}))
            }
            Tool::Depth => {
                let price = unit(quote, "depth");
                (price, price, json!({"tool":"depth"}))
            }
            Tool::Image => {
                let model = upscalers(quote, &self.output)
                    .into_iter()
                    .find(|m| m.version == self.version && m.factors.contains(&self.factor))
                    .ok_or_else(unavailable)?;
                (model.price, model.price, json!({"tool":"image","version":model.version,"factor":self.factor}))
            }
            Tool::Video => {
                let seconds = self.seconds.ok_or_else(|| t("canvasWatch.unreadable"))?;
                if seconds > 600. {
                    return Err(t("canvasRefine.tooLong"));
                }
                let size = resolutions(quote, &self.output).into_iter().find(|s| s.label == self.resolution).ok_or_else(unavailable)?;
                let (price, fps) = if self.smooth { (size.smooth, SMOOTH) } else { (size.normal, 0) };
                let total = (seconds * price as f64 - 1e-6).ceil().max(1.) as i64;
                (price, total, json!({"tool":"video","resolution":size.label,"fps":fps}))
            }
        };
        if price == 0 {
            return Err(unavailable());
        }
        body["source"] = json!(source(&self.output).ok_or_else(unavailable)?);
        body["maxUnitCredits"] = json!(price);
        Ok(Bill { body, total })
    }
}

impl Resolution {
    pub(super) fn rates(&self) -> Vec<(bool, SharedString)> {
        let mut choices = Vec::new();
        if self.normal > 0 {
            choices.push((false, t("common.refine.sourceFps").into()));
        }
        if self.smooth > 0 {
            choices.push((true, t_with("common.refine.smoothFps", &[("count", SMOOTH.to_string())]).into()));
        }
        choices
    }
}
