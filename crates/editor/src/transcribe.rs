//! 语音识别：整条时间线按 16 kHz 单声道混音后编码为 16 位 PCM 的 WAV 上传，按识别记录查询结果，识别出的分句转为字幕

use serde::{Deserialize, Serialize};

use crate::subtitles::Cue;

/// 识别用音频的采样率
pub const TRANSCRIBE_RATE: u32 = 16000;

/// 一次识别的最长时长（秒），与服务端一致
pub const MAX_TRANSCRIBE_SECONDS: f64 = 30.0 * 60.0;

/// 识别的最短时长（秒）
pub const MIN_TRANSCRIBE_SECONDS: f64 = 1.0;

/// 查询识别结果的间隔（秒）与最长等待（秒）
pub const TRANSCRIBE_POLL_SECONDS: u64 = 2;
pub const TRANSCRIBE_TIMEOUT_SECONDS: u64 = 12 * 60;

/// 识别出的一句：时间为在上传音频里的秒数
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TranscriptionStatus {
    Pending,
    Done,
    Failed,
}

/// 一次识别的状态：完成后 `segments` 为带时间的分句，失败时积分已退还，`refunded` 为退还的积分
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transcription {
    pub key: String,
    pub status: TranscriptionStatus,
    #[serde(default)]
    pub segments: Vec<TranscriptSegment>,
    #[serde(default)]
    pub credits: f64,
    #[serde(default)]
    pub refunded: f64,
}

/// 时间线时长是否在可识别的范围内
pub fn can_transcribe(duration: f64) -> bool {
    (MIN_TRANSCRIBE_SECONDS..=MAX_TRANSCRIBE_SECONDS).contains(&duration)
}

/// 识别结果转为字幕：每句至少显示 0.3 秒
pub fn cues_from_segments(segments: &[TranscriptSegment]) -> Vec<Cue> {
    segments
        .iter()
        .map(|segment| Cue {
            start: segment.start,
            end: segment.end.max(segment.start + 0.3),
            text: segment.text.clone(),
            ..Default::default()
        })
        .collect()
}

/// 单声道采样（-1 到 1）编码为 16 位 PCM 的 WAV
pub fn encode_wav(samples: &[f32]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);

    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&TRANSCRIBE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(TRANSCRIBE_RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2_u16.to_le_bytes());
    bytes.extend_from_slice(&16_u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());

    for sample in samples {
        let value = sample.clamp(-1.0, 1.0);
        let value = if value < 0.0 { value * 32768.0 } else { value * 32767.0 };

        bytes.extend_from_slice(&(value as i16).to_le_bytes());
    }

    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_and_wav() {
        let cues = cues_from_segments(&[
            TranscriptSegment { text: "短".into(), start: 1.0, end: 1.1 },
            TranscriptSegment { text: "长".into(), start: 2.0, end: 4.0 },
        ]);

        assert_eq!((cues[0].end, cues[1].end), (1.3, 4.0));
        assert!(can_transcribe(60.0) && !can_transcribe(0.5) && !can_transcribe(1801.0));

        let wav = encode_wav(&[0.0, 1.0, -1.0, 2.0]);

        assert_eq!((wav.len(), &wav[..4], &wav[40..44]), (52, &b"RIFF"[..], &8_u32.to_le_bytes()[..]));
        assert_eq!(i16::from_le_bytes([wav[46], wav[47]]), 32767);
        assert_eq!(i16::from_le_bytes([wav[48], wav[49]]), -32768);
        assert_eq!(i16::from_le_bytes([wav[50], wav[51]]), 32767);

        let parsed: Transcription =
            serde_json::from_str(r#"{"key":"k","status":"done","segments":[{"text":"a","start":0,"end":1}],"credits":2,"refunded":0}"#)
                .unwrap();

        assert_eq!((parsed.status, parsed.segments.len()), (TranscriptionStatus::Done, 1));
    }
}
