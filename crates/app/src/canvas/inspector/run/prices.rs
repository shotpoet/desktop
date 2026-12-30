//! 报价只使用涨价后开始读取并成功返回的目录。普通生成、音频与视频编辑分别更新

use super::*;

#[derive(Default)]
pub(super) struct Prices {
    models: bool,
    audio: bool,
    video: bool,
    pub(super) loading: bool,
}

impl Prices {
    pub(super) fn outdated(&self) -> bool {
        self.models || self.audio || self.video
    }
}

impl Canvas {
    pub(super) fn check_run_prices(&mut self, cx: &mut Context<Self>) {
        let run = &mut self.inspector.run;
        run.price_change_at = 0;
        let Some(latest) = run.shown() else { return };
        if latest["status"] == "running" || !array(&latest["members"]).iter().any(|m| m["reason"] == "price_changed") {
            return;
        }
        let now = chrono::Utc::now().timestamp_millis();
        run.price_change_at = latest["updatedAt"].as_i64().filter(|&t| t > 0).unwrap_or(now).min(now);
        self.refresh_run_prices(self.run_prices(cx), cx);
    }

    pub(super) fn run_prices(&self, cx: &App) -> Prices {
        let mut prices = Prices::default();
        let run = &self.inspector.run;
        let since = run.price_change_at;
        if since == 0 {
            return prices;
        }
        let acct = &self.store.read(cx).acct;
        let catalog = &self.inspector.catalog;
        for member in array(&run.latest["members"]).iter().filter(|m| m["reason"] == "price_changed") {
            let Some(node) = self.node(string(&member["node"])) else { continue };
            let fields = if node["kind"] == "generation" { &node["generation"] } else { &node["draft"] };
            if fields["audio"].is_object() {
                prices.audio |= catalog.audio_loaded_at < since;
            } else if fields["videoEdit"].is_object() {
                prices.video |= catalog.video_loaded_at < since;
            } else {
                prices.models |= acct.models_loaded_at < since;
            }
        }
        prices.loading = (prices.models && acct.models_loading) || ((prices.audio || prices.video) && catalog.pending.is_some());
        prices
    }

    pub(super) fn refresh_run_prices(&mut self, prices: Prices, cx: &mut Context<Self>) {
        if !self.owner() || self.denied || self.client(cx).workspace_gone() || !self.client(cx).has_session() {
            return;
        }
        if prices.models {
            self.store.update(cx, |s, cx| s.load_models(cx));
        }
        if prices.audio || prices.video {
            self.load_fixed_models(Some((prices.audio, prices.video)), cx);
        }
    }
}
