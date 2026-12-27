//! 本地截取片段与分离音频。同一批操作共用一份原件，上传完成后删除临时目录

use super::*;
use shotpoet_core::api::Client;
use shotpoet_exporter::Toolchain;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;

const MAX_BYTES: u64 = 512 * 1024 * 1024;

pub(super) struct Video {
    tools: Toolchain,
    file: VideoFile,
}

impl Drop for VideoFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn too_large() -> String {
    t_with("agent.composer.tooLarge", &[("size", (MAX_BYTES / 1024 / 1024).to_string())])
}

async fn download(client: &Client, source: &str, path: &Path) -> Result<(), Error> {
    let failed = || Error::Server(t("detail.frameUnreadable"));
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| failed())?;
    // 共享链接只使用当前分享下的文件地址，登录会话只随站内原件请求发送
    let request = if client.is_canvas_guest() {
        let (url, _) = client.file_source(source);
        http.get(url).build().map_err(|_| failed())?
    } else {
        let path = shotpoet_local::saving::direct_path(source).ok_or_else(failed)?;
        client.request(Method::GET, &path)?.build().map_err(|_| failed())?
    };
    if request.url().origin() != client.site().origin() || !client.is_canvas_guest() && !request.url().path().starts_with("/api/files/") {
        return Err(failed());
    }
    let mut response = http.execute(request).await.map_err(|_| failed())?;
    if !client.is_canvas_guest() && response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(Error::Unauthorized);
    }
    if response.status().is_redirection() {
        let location = response.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()).ok_or_else(failed)?;
        let target = response.url().join(location).map_err(|_| failed())?;
        if target.scheme() != "https" || !target.username().is_empty() || target.password().is_some() {
            return Err(failed());
        }
        response = http.get(target).send().await.map_err(|_| failed())?;
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err(failed());
    }
    let expected = response.content_length();
    if expected.is_some_and(|n| n > MAX_BYTES) {
        return Err(Error::Server(too_large()));
    }
    let mut file = tokio::fs::File::create_new(path).await.map_err(|_| failed())?;
    let mut size = 0;
    while let Some(chunk) = response.chunk().await.map_err(|_| failed())? {
        size += chunk.len() as u64;
        if size > MAX_BYTES {
            return Err(Error::Server(too_large()));
        }
        file.write_all(&chunk).await.map_err(|_| failed())?;
    }
    if size == 0 || expected.is_some_and(|n| n != size) {
        return Err(failed());
    }
    file.flush().await.map_err(|_| failed())
}

impl Original {
    pub(in crate::canvas) async fn local_video(
        &self,
        client: &Client,
        workspace: Option<Arc<shotpoet_local::Workspace>>,
    ) -> Result<VideoFile, Error> {
        let failed = || Error::Server(t("errors.generation.videoUnavailable"));
        let dir = std::env::temp_dir().join(format!("shotpoet-extract-{}", new_key()));
        #[cfg(unix)]
        let created = {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&dir)
        };
        #[cfg(not(unix))]
        let created = std::fs::create_dir(&dir);
        created.map_err(|_| failed())?;
        let mut local = VideoFile { path: dir.join("video"), dir };
        if !client.is_canvas_guest()
            && let Some(workspace) = workspace
            && let Ok(Some(path)) = workspace.locate(&self.output, None).await
            && tokio::fs::metadata(&path).await.is_ok_and(|file| file.is_file() && file.len() > 0)
        {
            local.path = path;
        } else {
            download(client, &self.url, &local.path).await?;
        }
        Ok(local)
    }
}

impl Video {
    pub(super) async fn prepare(
        video: &Original,
        client: &Client,
        workspace: Option<Arc<shotpoet_local::Workspace>>,
    ) -> Result<Arc<Self>, String> {
        let tools = Toolchain::locate(None).map_err(|_| t("errors.generation.videoUnavailable"))?;
        let file = video.local_video(client, workspace).await.map_err(|e| match e {
            Error::Unauthorized => t("detail.frameUnreadable"),
            _ => e.to_string(),
        })?;
        Ok(Arc::new(Self { tools, file }))
    }

    pub(super) async fn extract(self: &Arc<Self>, action: Extract, name: &str, client: &Client) -> Result<Upload, String> {
        let video = self.clone();
        let output =
            tokio::task::spawn_blocking(move || video.encode(action)).await.map_err(|_| t("errors.generation.videoUnavailable"))??;
        let mut file = UploadFile::path(&output);
        file.name = if output.extension().is_some_and(|ext| ext == "wav") {
            format!("{}.wav", name.trim_end_matches(".mp3"))
        } else {
            name.to_owned()
        };
        client.upload(&file).await.map_err(|e| translate_server(&e.to_string()))
    }

    fn encode(&self, action: Extract) -> Result<PathBuf, String> {
        let unavailable = || t("errors.generation.videoUnavailable");
        let (ext, encoder) = match action {
            Extract::Audio => ("mp3", ""),
            Extract::Clip(start, end) if start >= 0. && (0.4999..=30.0001).contains(&(end - start)) => {
                ("mp4", self.tools.pick_encoder().map_err(|_| unavailable())?)
            }
            _ => return Err(t("errors.generation.clipSpan")),
        };
        let mut path = self.file.dir.join(format!("{}.{ext}", new_key()));
        if !self.transcode(action, encoder, &path) {
            if !matches!(action, Extract::Audio) {
                return Err(t("errors.generation.clipFailed"));
            }
            // 没有 MP3 编码器时使用 PCM
            path.set_extension("wav");
            if !self.transcode(action, encoder, &path) {
                return Err(unavailable());
            }
        }
        match path.metadata().map_err(|_| unavailable())?.len() {
            0 => Err(unavailable()),
            n if n >= MAX_BYTES => Err(too_large()),
            _ => Ok(path),
        }
    }

    fn transcode(&self, action: Extract, encoder: &str, output: &Path) -> bool {
        let mut cmd = Command::new(&self.tools.ffmpeg);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.args([
            "-nostdin",
            "-n",
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm",
        ]);
        if let Extract::Clip(start, _) = action {
            cmd.arg("-ss").arg(format!("{start:.6}"));
        }
        cmd.arg("-i").arg(&self.file.path).args(["-map_metadata", "-1", "-map_chapters", "-1", "-abort_on", "empty_output"]);
        if let Extract::Clip(start, end) = action {
            cmd.args([
                "-t",
                &format!("{:.6}", end - start),
                "-map",
                "0:v:0",
                "-map",
                "0:a:0?",
                "-c:v",
                encoder,
                "-b:v",
                "6000000",
                "-vf",
                "pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-movflags",
                "+faststart",
            ]);
            match encoder {
                "libx264" => {
                    cmd.args(["-preset", "fast"]);
                }
                "h264_videotoolbox" => {
                    cmd.args(["-allow_sw", "1"]);
                }
                _ => {}
            }
        } else {
            cmd.args(["-map", "0:a:0", "-vn", "-ac", "2", "-ar", "44100"]);
            if output.extension().is_some_and(|ext| ext == "wav") {
                cmd.args(["-c:a", "pcm_s16le"]);
            } else {
                cmd.args(["-c:a", "libmp3lame", "-b:a", "192k"]);
            }
        }
        cmd.arg("-fs")
            .arg(MAX_BYTES.to_string())
            .arg(output)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|result| result.success())
    }
}
