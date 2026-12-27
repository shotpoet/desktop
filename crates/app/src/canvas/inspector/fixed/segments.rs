//! 编辑时段按原片顺序排列。位置精确到十分之一秒，整秒限制只作用于长度

use super::*;

pub(super) const LIMIT: usize = 5;
pub(super) const MAX_DURATION: f64 = 120.;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Span {
    pub start: f64,
    pub end: f64,
}

impl Span {
    pub fn length(self) -> f64 {
        self.end - self.start
    }
}

#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub min: f64,
    pub max: f64,
    pub whole: bool,
}

pub(super) fn editable(operation: &str) -> bool {
    matches!(operation, "edit" | "swap")
}

pub(super) fn read(spec: &Value) -> Option<Vec<Span>> {
    let items = &spec["segments"];
    if items.is_null() {
        return Some(vec![]);
    }
    serde_json::from_value(items.clone()).ok()
}

pub(super) fn tenth(time: f64) -> f64 {
    (time * 10.).round() / 10.
}
fn tidy(time: f64) -> f64 {
    (time * 1000.).round() / 1000.
}

impl Limits {
    pub fn of(model: &Value) -> Self {
        let min = model["minSeconds"].as_f64().filter(|s| *s > 0.).unwrap_or(1.);
        let max = model["maxSeconds"].as_f64().filter(|s| *s >= min).unwrap_or(MAX_DURATION.max(min));
        Self { min, max, whole: model["wholeSeconds"] == true }
    }

    pub fn unit(self) -> f64 {
        if self.whole { 1. } else { 0.1 }
    }

    fn fit(self, length: f64, room: f64) -> Option<f64> {
        let unit = self.unit();
        let cap = ((self.max.min(room) / unit) + 1e-6).floor() * unit;
        (cap >= self.min - 1e-6).then(|| tenth(((length / unit).round() * unit).max(self.min).min(cap)))
    }

    pub fn valid(self, parts: &[Span], duration: f64) -> bool {
        let mut end = 0.;
        !parts.is_empty()
            && parts.len() <= LIMIT
            && parts.iter().all(|s| {
                let length = s.length();
                let valid = s.start >= end
                    && s.end <= duration + 0.1
                    && length > 0.
                    && length >= self.min - 0.1
                    && length <= self.max + 0.1
                    && (!self.whole || (length - length.round()).abs() < 0.25);
                end = s.end;
                valid
            })
    }

    pub fn extend(self, before: bool, duration: f64) -> Option<Span> {
        let range = if before {
            Span { start: (duration - self.max).max(0.1), end: duration - self.min }
        } else {
            Span { start: self.min, end: (duration - 0.1).min(self.max) }
        };
        (range.length() >= 0.1 - 1e-6).then_some(range)
    }

    pub fn adjusted(self, parts: &[Span], duration: f64) -> Vec<Span> {
        let mut fitted: Vec<Span> = Vec::new();
        for (index, part) in parts.iter().take(LIMIT).enumerate() {
            let from = fitted.last().map_or(0., |s| s.end);
            let to = parts.get(index + 1).map_or(duration, |s| s.start.min(duration));
            if let Some(length) = self.fit(part.length(), to - from) {
                let start = part.start.max(from).min(to - length);
                fitted.push(Span { start: tidy(start), end: tidy(start + length) });
            }
        }
        fitted
    }

    pub fn vacant(self, parts: &[Span], duration: f64, time: Option<f64>) -> Option<(usize, Span)> {
        if parts.len() >= LIMIT {
            return None;
        }
        for index in 0..=parts.len() {
            let from = if index == 0 { 0. } else { parts[index - 1].end };
            let to = parts.get(index).map_or(duration, |s| s.start);
            let at = time.unwrap_or(from);
            if at < from || at > to {
                continue;
            }
            if let Some(length) = self.fit(self.min, to - from) {
                let start = tenth(at).max(from).min(to - length);
                return Some((index, Span { start: tidy(start), end: tidy(start + length) }));
            }
        }
        None
    }

    pub fn adjust(self, parts: &mut [Span], duration: f64, index: usize, side: Side, time: f64) -> Option<f64> {
        let current = *parts.get(index)?;
        let from = if index == 0 { 0. } else { parts[index - 1].end };
        let to = parts.get(index + 1).map_or(duration, |s| s.start.min(duration));
        let next = match side {
            Side::Start => {
                let length = self.fit(current.end - time, current.end - from)?;
                Span { start: tidy(current.end - length), ..current }
            }
            Side::End => {
                let length = self.fit(time - current.start, to - current.start)?;
                let last = !self.whole && to - current.start <= self.max && to - time < 0.1;
                Span { end: if last { to } else { tidy(current.start + length) }, ..current }
            }
            Side::Move(offset) => {
                if to - from + 1e-6 < current.length() {
                    return None;
                }
                let start = tenth(time - offset).max(from).min(to - current.length());
                Span { start: tidy(start), end: tidy(start + current.length()) }
            }
        };
        parts[index] = next;
        Some(if matches!(side, Side::End) { next.end } else { next.start })
    }
}

#[derive(Clone, Copy)]
pub(super) enum Side {
    Start,
    End,
    Move(f64),
}

pub(super) fn retained(spec: &Value, duration: f64) -> f64 {
    if let Some(at) = spec["at"].as_f64().filter(|t| *t > 0.) {
        if spec["direction"] == "before" { (duration - at).max(0.) } else { duration.min(at) }
    } else {
        duration
    }
}

pub(super) fn billed(model: &Value, spec: &Value, duration: f64) -> f64 {
    let seconds = retained(spec, duration);
    if model["operation"] == "extend" { model["sourceCap"].as_f64().filter(|s| *s > 0.).unwrap_or(seconds).min(seconds) } else { seconds }
}
