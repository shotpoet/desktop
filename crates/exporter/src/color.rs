//! 调色：把 `Grade` 写成 `.cube` 查找表，由 ffmpeg 的 `lut3d` 使用，结果与预览一致

use std::fmt::Write;
use std::path::Path;

use shotpoet_editor::Grade;

/// 查找表每个通道的格点数
const SIZE: usize = 33;

/// `.cube` 文件的内容：红色变化最快，蓝色最慢
pub fn cube(grade: &Grade) -> String {
    let mut text = format!("LUT_3D_SIZE {SIZE}\n");
    let level = |index: usize| index as f32 / (SIZE - 1) as f32;

    for index in 0..SIZE * SIZE * SIZE {
        let [r, g, b] = grade.apply([level(index % SIZE), level(index / SIZE % SIZE), level(index / SIZE / SIZE)]);

        let _ = writeln!(text, "{r:.6} {g:.6} {b:.6}");
    }

    text
}

/// 滤镜图里的文件路径：先按选项的值转义，再按滤镜图转义
pub fn escape(path: &Path) -> String {
    let quote = |text: &str, special: &str| {
        text.chars().fold(String::new(), |mut out, ch| {
            if special.contains(ch) {
                out.push('\\');
            }

            out.push(ch);

            out
        })
    };

    quote(&quote(&path.to_string_lossy(), "\\':"), "\\'[],;")
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use shotpoet_editor::ColorAdjust;

    use super::*;
    use crate::tools::Toolchain;

    /// 路径带特殊字符时 ffmpeg 仍能读到查找表，颜色与直接计算的一致（没有 ffmpeg 时跳过）
    #[test]
    fn lookup_table_matches_the_grade() {
        let Ok(tools) = Toolchain::locate(None) else { return };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("it's [a], b;c.cube");
        let color = ColorAdjust { contrast: Some(0.2), saturation: Some(0.3), filter: Some("film".into()), ..Default::default() };
        let grade = Grade::of(&color).unwrap();

        std::fs::write(&path, cube(&grade)).unwrap();

        let output = Command::new(&tools.ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=0x4080c0:s=16x16:d=0.1,format=rgb24",
                "-filter_complex",
            ])
            .arg(format!("[0:v]lut3d=file={}", escape(&path)))
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap();
        let expected = grade.apply([64.0 / 255.0, 128.0 / 255.0, 192.0 / 255.0]);

        assert!(output.stdout.len() >= 3, "{}", String::from_utf8_lossy(&output.stderr));

        for (value, expected) in output.stdout.iter().zip(expected) {
            assert!((f32::from(*value) - expected * 255.0).abs() < 4.0, "{:?} != {expected}", &output.stdout[..3]);
        }
    }
}
