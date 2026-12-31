//! 从 Dock 退出、注销和关机时，系统先询问应用能否退出

use std::cell::{Cell, RefCell};

use gpui_kit::*;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{ffi, sel};
use objc2_app_kit::NSApplicationTerminateReply;

use crate::root::Root;

thread_local! {
    static WINDOW: RefCell<Option<(AsyncApp, AnyWindowHandle, WeakEntity<Root>)>> = const { RefCell::new(None) };
    static CONFIRMED: Cell<bool> = const { Cell::new(false) };
}

/// GPUI 的应用代理没有实现 `applicationShouldTerminate:`，须在应用运行前补上
pub fn install() {
    let Some(class) = AnyClass::get(c"GPUIApplicationDelegate") else { return };
    let method: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> NSApplicationTerminateReply = should_terminate;
    // SAFETY: 函数签名与类型编码一致，返回值为 `NSUInteger`，参数为发送者对象
    unsafe {
        let method =
            std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> NSApplicationTerminateReply, Imp>(method);
        ffi::class_addMethod(std::ptr::from_ref(class).cast_mut(), sel!(applicationShouldTerminate:), method, c"Q@:@".as_ptr());
    }
}

/// 登记主窗口，窗口关闭后不再拦截退出
pub fn attach(window: AnyWindowHandle, cx: &Context<Root>) {
    WINDOW.set(Some((cx.to_async(), window, cx.weak_entity())));
}

/// 核对完成后退出，系统再次询问时直接允许
pub fn quit(cx: &App) {
    CONFIRMED.set(true);
    cx.quit();
}

extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> NSApplicationTerminateReply {
    if CONFIRMED.take() {
        return NSApplicationTerminateReply::TerminateNow;
    }
    let Some((mut app, window, root)) = WINDOW.with_borrow(Clone::clone) else { return NSApplicationTerminateReply::TerminateNow };
    let Some(root) = root.upgrade() else { return NSApplicationTerminateReply::TerminateNow };
    let held = app.update_window(window, |_, _, cx| {
        let unsaved = root.read(cx).unsaved(cx);
        if unsaved {
            cx.defer(|cx| {
                cx.dispatch_action(&super::menu::ShowWindow);
                Root::quit(cx);
            });
        }
        unsaved
    });
    match held {
        Ok(false) => NSApplicationTerminateReply::TerminateNow,
        Ok(true) => NSApplicationTerminateReply::TerminateCancel,
        // 界面正在更新，本轮事件结束后重新核对
        Err(_) => {
            app.spawn(async |cx| cx.update(Root::quit)).detach();
            NSApplicationTerminateReply::TerminateCancel
        }
    }
}
