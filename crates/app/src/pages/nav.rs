//! 外框的页面跳转：对话框、项目菜单与工作台里的入口经它回到项目列表或打开项目，由 `Shell` 登记

use std::rc::Rc;

use super::projects::Kind;
use gpui_kit::*;

/// 按项目标识打开项目的回调
pub type OpenProject = Rc<dyn Fn(&str, &mut App)>;
pub type CreateProject = Rc<dyn Fn(Option<Kind>, &mut App)>;
pub type OpenPage = Rc<dyn Fn(usize, &mut App)>;

#[derive(Clone)]
pub struct Nav {
    pub projects: Rc<dyn Fn(&mut App)>,
    pub project: OpenProject,
    pub create: CreateProject,
    /// 按序号打开导航页：首页、我的项目、资产库、回收站、剪辑工程
    pub page: OpenPage,
}

impl Global for Nav {}

pub fn new_project(kind: Option<Kind>, cx: &mut App) {
    if let Some(nav) = cx.try_global::<Nav>().cloned() {
        (nav.create)(kind, cx);
    }
}

/// 回到项目列表（起始页）
pub fn go_projects(cx: &mut App) {
    if let Some(nav) = cx.try_global::<Nav>().cloned() {
        (nav.projects)(cx);
    }
}

/// 打开项目的工作台
pub fn go_project(key: &str, cx: &mut App) {
    if let Some(nav) = cx.try_global::<Nav>().cloned() {
        (nav.project)(key, cx);
    }
}

/// 按序号打开导航页
pub fn go_page(index: usize, cx: &mut App) {
    if let Some(nav) = cx.try_global::<Nav>().cloned() {
        (nav.page)(index, cx);
    }
}
