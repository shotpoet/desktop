//! 画面：RGBA 字节与宽高

use std::sync::Arc;

/// 一帧画面：每像素 4 字节 `R G B A`（直通 alpha，视频帧不透明），按行紧密排列；克隆只增加引用计数
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// 画面的时间（秒）：解码器给出的是素材里的时间戳，`Compositor` 与 `Player` 给出的是时间线时间
    pub time: f64,
    pub data: Arc<Vec<u8>>,
}

impl Frame {
    pub fn new(width: u32, height: u32, time: f64, data: Vec<u8>) -> Self {
        debug_assert_eq!(data.len(), width as usize * height as usize * 4);

        Frame { width, height, time, data: Arc::new(data) }
    }

    pub fn solid(width: u32, height: u32, color: [u8; 4]) -> Self {
        Frame::new(width, height, 0.0, color.repeat(width as usize * height as usize))
    }

    pub fn rgba(&self) -> &[u8] {
        &self.data
    }

    /// 某像素的 `[R, G, B, A]`
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let offset = (y as usize * self.width as usize + x as usize) * 4;

        [self.data[offset], self.data[offset + 1], self.data[offset + 2], self.data[offset + 3]]
    }

    /// 与另一帧逐通道（不含 alpha）的平均绝对差，0 到 255；尺寸不同时返回 `None`
    pub fn mean_diff(&self, other: &Frame) -> Option<f64> {
        if self.width != other.width || self.height != other.height {
            return None;
        }

        let (mut sum, mut count) = (0u64, 0u64);

        for (a, b) in self.data.chunks_exact(4).zip(other.data.chunks_exact(4)) {
            for channel in 0..3 {
                sum += u64::from(a[channel].abs_diff(b[channel]));
            }

            count += 3;
        }

        Some(sum as f64 / count.max(1) as f64)
    }

    /// 同一块像素数据（按引用比较）
    pub(crate) fn same_data(&self, other: &Frame) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }
}

/// 解码时的输出尺寸；画面按显示方向（已应用旋转元数据）计算，保持宽高比时不放大（`Height` 与 `Exact` 除外）
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Size {
    /// 原始尺寸
    Native,
    /// 长边不超过该值，不放大
    MaxEdge(u32),
    /// 固定高度，宽度按比例（用于缩略图条）
    Height(u32),
    /// 固定宽高（用于合成：画面直接缩放到铺在画布上的尺寸）
    Exact(u32, u32),
}

impl Size {
    /// 由显示尺寸 `(width, height)` 求输出尺寸，宽高至少为 1
    pub fn resolve(self, width: u32, height: u32) -> (u32, u32) {
        let (width, height) = (width.max(1), height.max(1));

        match self {
            Size::Native => (width, height),
            Size::MaxEdge(edge) => {
                let scale = (f64::from(edge.max(1)) / f64::from(width.max(height))).min(1.0);

                (((f64::from(width) * scale).round() as u32).max(1), ((f64::from(height) * scale).round() as u32).max(1))
            }
            Size::Height(target) => (((f64::from(width) * f64::from(target.max(1)) / f64::from(height)).round() as u32).max(1), target.max(1)),
            Size::Exact(w, h) => (w.max(1), h.max(1)),
        }
    }
}
