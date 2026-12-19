//! 起始页：新建项目的输入框与项目列表

use gpui_kit::base::StyledExt as _;
use gpui_kit::*;

use crate::store::AppStore;
use crate::theme::ThemeExt;
use crate::workspace::chrome::{TITLE_BAR, window_controls, window_start};

pub struct StartPage {
    store: Entity<AppStore>,
    opener: Option<Box<dyn Fn(&str, &mut App)>>,
}

impl StartPage {
    pub fn new(store: Entity<AppStore>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        Self { store, opener: None }
    }

    pub fn set_opener(&mut self, opener: Box<dyn Fn(&str, &mut App)>) {
        self.opener = Some(opener);
    }
}

impl Render for StartPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let _ = &self.store;

        div()
            .v_flex()
            .size_full()
            .bg(p.background)
            .child(div().h(px(TITLE_BAR)).flex_none().h_flex().items_center().gap(px(4.)).px(px(12.)).window_control_area(WindowControlArea::Drag).children(window_start(cx)).child(div().flex_1()).child(window_controls()))
    }
}
