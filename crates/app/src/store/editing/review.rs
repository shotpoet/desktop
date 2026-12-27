//! 发起画布剪辑计费任务前，核对账户、价格和云端方案

use super::*;
use shotpoet_core::api::account::Profile;

#[derive(Clone)]
pub(super) struct Review {
    client: Arc<Client>,
    board: String,
    member: String,
    team: Option<String>,
    local: Option<local::LocalFile>,
}

pub(super) fn changed() -> Error {
    Error::Status { status: 409, message: t("canvasCuts.review") }
}

impl Review {
    pub(super) fn new(store: &AppStore) -> Option<Self> {
        Some(Self {
            client: store.client.clone(),
            board: store.canvas_board.clone()?,
            member: store.account.email.clone(),
            team: store.account.workspace.as_ref().map(|w| w.key.clone()),
            local: store.editing.cuts.file.clone(),
        })
    }

    pub(super) async fn profile(&self) -> Result<Profile, Error> {
        let profile = self.client.profile().await?;
        let team = profile.workspace.as_ref();
        if self.client.is_canvas_guest() || profile.email != self.member || team.map(|w| &w.key) != self.team.as_ref() {
            self.client.suspend_workspace();
            return Err(Error::WorkspaceGone);
        }
        Ok(profile)
    }

    pub(super) async fn plan(&self, key: &str) -> Result<EditPlan, Error> {
        let plans = match &self.local {
            Some(file) => file.clone().list().await?,
            None => self.client.canvas_edits(&self.board).await?,
        };
        plans.into_iter().find(|plan| plan.edit.key == key).ok_or_else(changed)
    }

    pub(super) fn funds(profile: &Profile, cost: i64) -> Result<(), Error> {
        let team = profile.workspace.as_ref();
        if team.map_or(profile.credits, |w| w.credits) < cost {
            return Err(Error::Server(t("common.notEnoughCredits")));
        }
        if team.is_some_and(|w| w.cap.is_some_and(|cap| cap.saturating_sub(w.used) < cost)) {
            return Err(Error::Server(t("agent.cards.memberLimited")));
        }
        Ok(())
    }

    pub(super) async fn check(&self, saved: &Edit, offer: Option<(i64, i64)>, transcribe: bool) -> Result<(), Error> {
        let profile = self.profile().await?;
        if let Some((rate, cost)) = offer {
            let quote = self.client.edit_api(true).transcription_quote().await?;
            if !quote.available || rate != quote.credits_per_minute {
                return Err(Error::Server(t("canvasCuts.quoteChanged")));
            }
            Self::funds(&profile, cost)?;
            if quote.usable < cost {
                return Err(Error::Server(t("agent.editing.transcribeLimited")));
            }
        }
        let plan = self.plan(&saved.key).await?;
        if plan.edit.revision != saved.revision || plan.edit.timeline != saved.timeline || (transcribe && plan.transcription.is_some()) {
            return Err(changed());
        }
        Ok(())
    }
}
