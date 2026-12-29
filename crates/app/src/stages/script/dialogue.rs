//! 台词本按角色汇总，按集和场次排列，点击单句回到分场剧本

use super::marks::Jump;
use super::screen::{chip, count, heading};
use super::screenplay::{Analysis, Role};
use super::storyboard::duration_label;
use super::*;

impl Role {
    pub(super) fn title(&self) -> String {
        if self.name.is_empty() { t("agent.script.narration") } else { self.name.clone() }
    }

    fn stats(&self) -> String {
        let mut parts = vec![
            count("agent.script.lines", self.lines.len()),
            t_with("agent.script.estimate", &[("duration", duration_label(self.seconds))]),
        ];
        if self.voice_over > 0 {
            parts.push(count("agent.script.voiceOver", self.voice_over));
        }
        parts.join(" · ")
    }
}

fn markdown(project: &str, episodes: &[Episode], roles: &[Role]) -> String {
    let mut text = format!("# {project} · {}\n", t("agent.script.dialogue"));
    for role in roles {
        text.push_str(&format!("\n## {}\n\n{}\n", role.title(), role.stats()));
        let mut episode = None;
        let mut scene = None;
        for line in &role.lines {
            if episode != Some(&line.episode) {
                episode = Some(&line.episode);
                scene = None;
                if let Some(item) = episodes.iter().find(|item| item.key == line.episode) {
                    text.push_str(&format!("\n### {}\n", heading(item)));
                }
            }
            if scene != Some(&line.scene) {
                scene = Some(&line.scene);
                text.push('\n');
                if !line.scene.is_empty() {
                    text.push_str(&format!("**{}**\n\n", line.scene));
                }
            }
            text.push_str(&format!("- {}\n", line.said()));
        }
    }
    text
}

impl ScriptStage {
    pub(super) fn toggle_dialogue(&mut self, cx: &mut Context<Self>) {
        if self.editing(cx) || self.saving.is_some() {
            return;
        }
        if self.tab == Tab::Dialogue {
            let tab = self.docs.previous.take().unwrap_or(Tab::Story);
            self.select_tab(tab, cx);
        } else {
            self.docs.previous = Some(self.tab);
            self.select_tab(Tab::Dialogue, cx);
        }
    }

    fn current_role<'a>(&self, data: &'a Analysis) -> Option<&'a Role> {
        data.roles.iter().find(|role| self.docs.role.as_ref() == Some(&role.name))
    }

    fn download_dialogue(&mut self, cx: &mut Context<Self>) {
        if self.preview.is_some() || self.tab != Tab::Dialogue {
            return;
        }
        let Some(board) = self.store.read(cx).board.as_ref().filter(|b| self.project.as_ref() == Some(&b.project.key)) else { return };
        let mut episodes = board.episodes.clone();
        episodes.sort_by_key(|episode| episode.number);
        let project = board.project.name.clone();
        let data = screenplay::analyze(&episodes);
        let mut title = format!("{project}-{}", t("agent.script.dialogue"));
        let roles = match self.current_role(&data) {
            Some(role) => {
                title.push_str(&format!("-{}", role.title()));
                std::slice::from_ref(role)
            }
            None => data.roles.as_slice(),
        };
        if !roles.is_empty() {
            self.download_markdown(&title, markdown(&project, &episodes, roles), cx);
        }
    }

    pub(super) fn dialogue_header(&self, data: &Analysis, p: Palette, cx: &mut Context<Self>) -> Div {
        let heading = div()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .py(px(12.))
            .child(div().flex_none().t_body().font_weight(MEDIUM).text_color(p.primary).child(t("agent.script.dialogue")))
            .child(div().t_caption().min_w_0().flex_1().truncate().text_color(p.tertiary).child(t("agent.script.dialogueHint")))
            .child(
                chip("dialogue-back", t("agent.script.backToScript"), false, p)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_dialogue(cx))),
            );
        let header = div().v_flex().child(heading);
        if data.roles.is_empty() {
            return header;
        }
        let current = self.current_role(data);
        let mut chips = div().id("dialogue-filter").h_flex().flex_1().min_w_0().overflow_x_scroll().gap(px(4.));
        for (i, role) in std::iter::once(None).chain(data.roles.iter().map(Some)).enumerate() {
            let name = role.map(|role| role.name.clone());
            let active = current.map(|role| &role.name) == name.as_ref();
            let title = role.map_or_else(|| t("agent.script.allRoles"), |role| format!("{}  {}", role.title(), role.lines.len()));
            chips = chips.child(chip(("dialogue-role", i), title, active, p).on_click(cx.listener(move |this, _, _, cx| {
                this.docs.role = if active { None } else { name.clone() };
                this.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            })));
        }
        let download = current
            .map_or_else(|| t("agent.script.downloadDialogue"), |role| t_with("agent.script.downloadRole", &[("name", role.title())]));
        header.child(div().h_flex().gap(px(8.)).py(px(8.)).border_t_1().border_color(p.alpha2).child(chips).when(
            self.preview.is_none(),
            |row| {
                row.child(
                    chip("dialogue-export", download, false, p)
                        .child(icon("download-sm", 16, p.secondary))
                        .on_click(cx.listener(|this, _, _, cx| this.download_dialogue(cx))),
                )
            },
        ))
    }

    pub(super) fn dialogue_body(
        &self,
        episodes: &[Episode],
        data: &Analysis,
        excerpt: &mut Excerpt,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let scale = self.scale;
        let mut body = div().v_flex().pt(scale.px(20.)).pb(scale.px(36.)).gap(scale.px(20.));
        if data.roles.is_empty() {
            return body.child(scale.body().text_color(p.tertiary).child(t("agent.script.noDialogue")));
        }
        let roles = self.current_role(data).map_or(data.roles.as_slice(), std::slice::from_ref);
        let mut id = 0usize;
        for role in roles {
            let title = role.title();
            excerpt.push(&title);
            let mut section = div().v_flex().gap(scale.px(4.)).child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(scale.px(10.))
                    .child(scale.body().font_weight(FontWeight::BOLD).text_color(p.primary).child(title))
                    .child(scale.caption().text_color(p.tertiary).child(role.stats())),
            );
            let mut episode = None;
            let mut scene = None;
            for entry in &role.lines {
                if episode != Some(&entry.episode) {
                    episode = Some(&entry.episode);
                    scene = None;
                    if let Some(item) = episodes.iter().find(|ep| ep.key == entry.episode) {
                        let title = heading(item);
                        excerpt.push(&title);
                        section = section.child(scale.body().mt(scale.px(12.)).font_weight(MEDIUM).text_color(p.secondary).child(title));
                    }
                }
                if scene != Some(&entry.scene) {
                    scene = Some(&entry.scene);
                    if !entry.scene.is_empty() {
                        excerpt.push(&entry.scene);
                        section = section.child(scale.caption().mt(scale.px(6.)).text_color(p.tertiary).child(entry.scene.clone()));
                    }
                }
                id += 1;
                let line = entry.clone();
                let said = line.said();
                excerpt.push(&said);
                section = section.child(
                    scale
                        .body()
                        .id(("dialogue-line", id))
                        .rounded(scale.px(8.))
                        .py(scale.px(6.))
                        .px(scale.px(8.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.alpha1))
                        .text_color(p.primary)
                        .child(said)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.tab != Tab::Dialogue {
                                return;
                            }
                            this.select_tab(Tab::Screenplay, cx);
                            this.docs.episode = Some(line.episode.clone());
                            this.docs.highlight = (!line.name.is_empty()).then(|| line.name.clone());
                            this.docs.jump = Some(Jump::Line(line.clone()));
                        })),
                );
            }
            body = body.child(section);
        }
        body
    }
}
