//! 预览图缓存：站内预览图要带登录会话读取，读到后交给 GPUI 显示

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use gpui_kit::{Image, ImageFormat};

#[derive(Clone)]
pub enum Thumb {
    Loading,
    Ready(Arc<Image>),
    Failed,
}

/// 按站内路径缓存的预览图，只在界面线程使用
#[derive(Clone, Default)]
pub struct Images {
    inner: Rc<RefCell<HashMap<String, Thumb>>>,
}

impl Images {
    pub fn get(&self, path: &str) -> Option<Thumb> {
        self.inner.borrow().get(path).cloned()
    }

    /// 尚未开始读取的路径标为读取中并返回 `true`，调用方随即发起读取
    pub fn claim(&self, path: &str) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.contains_key(path) {
            return false;
        }

        inner.insert(path.to_owned(), Thumb::Loading);

        true
    }

    pub fn finish(&self, path: &str, image: Option<Arc<Image>>) {
        self.inner.borrow_mut().insert(path.to_owned(), image.map_or(Thumb::Failed, Thumb::Ready));
    }

    /// 访客权限撤销后，旧请求既不持有图片缓存，也不能写进新缓存
    pub fn request(&self, path: &str) -> Option<impl FnOnce(&Self, Option<Arc<Image>>) -> bool + use<>> {
        if !self.claim(path) {
            return None;
        }
        let cache = Rc::downgrade(&self.inner);
        let path = path.to_owned();
        Some(move |current: &Self, image| {
            if !cache.ptr_eq(&Rc::downgrade(&current.inner)) {
                return false;
            }
            current.finish(&path, image);
            true
        })
    }

    /// 读取失败的路径清出缓存，下次刷新时重试
    pub fn forget_failed(&self) {
        self.inner.borrow_mut().retain(|_, thumb| !matches!(thumb, Thumb::Failed));
    }
}

/// 按文件头判断图片格式，响应的 `Content-Type` 作为后备
pub fn decode(bytes: Vec<u8>, content_type: Option<&str>) -> Option<Arc<Image>> {
    let format = match bytes.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [0xff, 0xd8, ..] => ImageFormat::Jpeg,
        [b'G', b'I', b'F', ..] => ImageFormat::Gif,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => ImageFormat::Webp,
        _ => ImageFormat::from_mime_type(content_type?)?,
    };

    Some(Arc::new(Image::from_bytes(format, bytes)))
}
