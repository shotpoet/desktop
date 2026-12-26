# ShotPoet Desktop

English | [简体中文](README.zh-CN.md)

ShotPoet is a native desktop app for macOS, Windows, and Linux, built with Rust and GPUI. The Agent workbench organizes projects into the Script, Assets, Storyboard, and Editing stages. Canvas supports node editing, media generation, and real-time collaboration. The app syncs projects and conversations with [ShotPoet](https://shotpoet.ai). You can run generation tasks locally, preview media, and export MP4 videos.

## Disk library and team workspaces

Select a personal or team workspace in the account menu. Open **Disk library** from the same menu or the lower-right corner of the workbench. Each workspace has its own save location. Team members who choose the same shared folder can access files synced by their teammates. Use separate folders for personal and team workspaces.

- **Local or mounted folder** — Click **Choose folder** or enter an absolute path. You need permission to create, write, rename, and delete files in the folder.
- **SMB** — On Windows, enter a path such as `\\nas\Media`. On macOS and Linux, enter an address such as `smb://nas.local/Media`, connect in your file manager, and select the mounted folder. The operating system manages the credentials.
- **NFS or WebDAV** — Mount the share in your operating system, then select the mounted folder.

Once you select a library, the app saves the original files from new Agent and Canvas generation tasks. Each project's `images`, `videos`, `audio`, and `exports` folders hold images, videos, audio files, and local exports, respectively. Keep the `.shotpoet` directory intact. It contains the library ID and shared index. The app syncs generated project files only. It does not upload other files from the folder.

If the share disconnects, the app pauses writes and syncs missing files when you remount the original folder. Click **Sync now** to check manually. In a personal workspace, tasks that use your own channels save files locally first and copy them to the library when it reconnects. If an export cannot be written to the library, the app shows the path to the local copy.

## Native Canvas

Select **Canvas** in the sidebar to open or create a project. You can link a Canvas project to an Agent project. In the storyboard, select a segment and click **Send to Canvas**, then **Open canvas** to jump to the corresponding node in the app. Use the back button in the upper-left corner to return to the previous view.

- Double-click an empty area to add a node. Click a node to edit its content and generation settings. Drag from its right port to a draft node to connect them, or to an empty area to create a downstream node. Double-click generated media to preview it.
- Drag across an empty area to select multiple nodes. Hold Space and drag to pan, or pinch on a trackpad to zoom. In **Free layout**, drag nodes to position them. **Auto layout** arranges nodes by source. Press `M` to toggle the minimap.
- Select an image to repaint or erase a region. Use the brush, eraser, rectangle or lasso to edit the mask. You can invert the selection or undo strokes. To extend the image, drag the edges of the outpainting frame. Results appear as new nodes.
- Use **Camera angle** or **Lighting** to adjust the camera or light. Review the downstream drafts and the total credit cost before starting the batch.
- Select image, video or audio nodes and send them to the timeline. Drag the top edge to resize the dock, or expand it for multitrack editing. Choose an aspect ratio, switch cuts, create a rough cut, transcribe dialogue, remove subtitles or replace clips whose source has changed. The app renders the MP4 locally, uploads it to the workspace and adds it to the canvas. It saves a copy to the selected disk library or Downloads.
- Click the Agent icon in the upper-right corner to chat about the current canvas. Teammates on the same canvas can see each other's pointers and selections. Press `C` to add a comment. Each team member’s pan and zoom settings are saved on their device.
- Open **Disk library** in the top bar to choose where the current workspace saves files.

## Build and run

Install `rustup` and run `rustup show` from the repository root. [rust-toolchain.toml](rust-toolchain.toml) specifies the Rust version.

Playback and frame extraction require FFmpeg shared libraries and development headers. Export requires the `ffmpeg` and `ffprobe` executables. The [CI workflow](.github/workflows/ci.yml) lists the dependencies and environment variables for each platform.

| Platform | Development environment |
| --- | --- |
| macOS | Install the Xcode Command Line Tools and run `brew install pkg-config ffmpeg`. |
| Linux | Install Clang, `pkg-config`, fonts, and development libraries for ALSA and the window system. When using the repository's FFmpeg build, set `PKG_CONFIG_PATH` to its `lib/pkgconfig` directory and `LD_LIBRARY_PATH` to its `lib` directory. |
| Windows | Use the MSVC toolchain and LLVM. Set `LIBCLANG_PATH` to LLVM's `bin` directory and `FFMPEG_DIR` to the FFmpeg root. Add FFmpeg's `bin` directory to `PATH`. |

```sh
cargo build --locked -p shotpoet
cargo run --locked -p shotpoet
```

After you sign in through the browser, the operating system passes the result to the app via `shotpoet://`. On macOS, run `scripts/dev-bundle.sh` after building to create and register `target/dev/ShotPoet.app`.

## Run with local mock data

Open two terminals at the repository root. In the first, start the mock server. It listens on `127.0.0.1:29021` by default.

```sh
python3 -B scripts/mock_site.py
```

In the second, use Bash or Zsh to start a debug build with a separate data directory.

```sh
SHOTPOET_URL=http://127.0.0.1:29021 \
SHOTPOET_SESSION=mock-session-token \
SHOTPOET_LANG=en \
cargo run --locked -p shotpoet -- --user-data-dir=target/mock-data
```

Only debug builds honor `SHOTPOET_URL` and `SHOTPOET_SESSION`. Open `故事板验证` to inspect storyboard segments in different states or `二百个段落` to test scrolling through 200 segments. The mock server keeps changes in memory. See [Mock server plugins](scripts/mock_plugins/README.md) to add data or endpoints.

## Checks and packaging

Media tests generate fixtures with an FFmpeg executable that includes `libx264`. Release packages ship an LGPL build. See the [FFmpeg notice](packaging/ffmpeg/NOTICE.md) for versions and sources.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

Use the packaging script for [macOS](packaging/macos/build.sh), [Windows](packaging/windows/build.ps1), or [Linux](packaging/linux/build.sh). The [release workflow](.github/workflows/release.yml) lists the build arguments and output paths.

## Publish a release

1. Set `workspace.package.version` in `Cargo.toml` and run `cargo check -p shotpoet` to update `Cargo.lock`.
2. Use [v0.7.0](packaging/notes/v0.7.0.md) as a template for `packaging/notes/v<version>.md`. Write the notes in Chinese and group user-visible changes, fixes, and installation notes by feature. Start each item with a hyphen and a space. GitHub displays the file as the release description.
3. Commit and push the changes, tag that commit `v<version>`, and push the tag. The [release workflow](https://github.com/shotpoet/desktop/actions/workflows/release.yml) creates or reuses a draft in [desktop-releases](https://github.com/shotpoet/desktop-releases/releases). It verifies nine packages and two manifests before publishing. Published versions cannot be overwritten.

Manual runs default to `build_only`. GitHub Actions retains the packages and manifests for 14 days. Clear `build_only` to publish the version from the selected commit. Publishing requires a `RELEASES_TOKEN` repository secret with read and write access to `Contents` in `shotpoet/desktop-releases`.

## License

ShotPoet Desktop is licensed under the [GNU Affero General Public License, version 3 only](LICENSE) (`AGPL-3.0-only`). Third-party components retain their own licenses. See the [FFmpeg notice](packaging/ffmpeg/NOTICE.md) for the bundled FFmpeg binaries and libraries.
