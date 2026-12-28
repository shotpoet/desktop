# ShotPoet Desktop

English | [简体中文](README.zh-CN.md)

ShotPoet is a native desktop app for macOS, Windows, and Linux, built with Rust and GPUI. The Agent workbench organizes projects into the Script, Assets, Storyboard, and Editing stages. Canvas supports node editing, media generation, and real-time collaboration. The app syncs projects and conversations with [ShotPoet](https://shotpoet.ai). You can run generation tasks locally, preview media, and export MP4 videos.

## Disk library and team workspaces

Open **Members and invitations** in the account menu, click the team name on a canvas, or use the share menu. Owners and admins can invite members by email, manage pending invitations, remove members and set monthly credit limits. Owners can also rename the team, appoint admins and transfer ownership. Members can view their own usage and remaining allowance. Only owners and admins can purchase team credits or open team billing and credit logs. Team credit logs can be filtered by member, date and type. The CSV export includes member names and email addresses. A limit of zero pauses generation.

To join a team, paste the invitation link from your email into **Join team** and confirm the team and inviter. The link must match the site and the signed-in account. When you join from a canvas, the canvas stays open in its original workspace. Switch workspaces from the account menu after closing it.

Switching workspaces, following a team canvas link, leaving the active team, or signing out prompts you to discard unsent content from the home page and Agent chats. Queues pause during confirmation. Cancel to keep your drafts.

Closing the window or quitting checks the home page, Agent projects, and the active canvas for unsent content. Queues pause during confirmation. Wait for pending Agent requests to finish. Removing all devices also checks the canvas for unsaved work.

If a team workspace becomes unavailable, the app stops writes to that workspace, refreshes the account, and shows the current workspace. A canvas opened through a guest link keeps its own access. The switch takes effect when you leave that canvas.

Select a personal or team workspace in the account menu. Open **Disk library** from the same menu or the lower-right corner of the workbench. Each workspace has its own save location. Team members who choose the same shared folder can access files synced by their teammates. Use separate folders for personal and team workspaces.

- **Local or mounted folder** — Click **Choose folder** or enter an absolute path. You need permission to create, write, rename, and delete files in the folder.
- **SMB** — On Windows, enter a path such as `\\nas\Media`. On macOS and Linux, enter an address such as `smb://nas.local/Media`, optionally including a subfolder. The app selects a unique matching mount directly. Otherwise, connect in your file manager and select the mounted folder. The operating system manages the credentials.
- **NFS or WebDAV** — Mount the share in your operating system, then select the mounted folder.

The first time you select a folder, the app binds it to the current site and workspace. Other devices using the same folder start syncing from the same date. Each workspace needs its own directory. Keep the `.shotpoet` folder intact. It stores the library ID, workspace binding and shared index.

- While the app is running, it downloads originals generated in Agent and Canvas by you or your team since the library was first selected, including previous canvas versions. Each project's `images`, `videos`, `audio` and `exports` folders hold images, videos, audio and finished cuts, respectively. The app also saves 3D renders, edited images and media extracted from videos. It does not automatically upload other files in the folder.
- Select a canvas asset to save its original or reveal the file. To include results generated before the library was selected, choose **Sync history** and confirm the workspace-wide download. Click **Sync now** to recheck missing or failed tasks.
- If the share disconnects, the app pauses writes to it. It keeps registered exports and results from personal channels on the device. Sync resumes when you remount the original library, even after a restart. Each workspace has its own location and queue.

## MCP access to personal canvases

In Manage account → MCP, turn on Include Canvas when creating a personal access token. It is off by default. An external agent can use the site's MCP tools to read personal canvases, edit nodes, insert templates and remove drafts created with that grant. A Canvas badge marks enabled tokens and apps. Team workspaces are outside this permission.

## Native Canvas

Select **New project** and choose **Canvas** or **Agent**. You can also pick either type directly on the home page. **All projects** lists both types by recent activity. Filter by type or use the badges on the cards and in the sidebar. The **Canvas** page includes the link entry for shared boards. You can link a Canvas project to an Agent project. In the storyboard, select a segment and click **Send to Canvas**, then **Open canvas** to jump to the corresponding node in the app. Use the back button in the upper-left corner to return to the previous view.

- Double-click an empty area to add a node. Click a node to edit its content and generation settings. Drag from its right port to a draft node to connect them, or to an empty area to create a downstream node. Double-click generated media to preview it.
- Hold `Shift` and click to add or remove nodes from the selection. Click any selected node to select it alone. In free layout, drag the selection to move it. Hold `Alt` (`Option` on macOS) when you release to make a copy. Dragging skips locked nodes and uploads in progress.
- Double-click a text or script node, or select it and press `Enter`, to edit the text, story or video notes in place. Press `Esc` or move focus away to save. Use **Edit shots** for the shot list. If a teammate edits the same text, choose which version to keep or save yours as a new node.
- The storyboard closes after a successful save. If saving fails, a conflict occurs or you keep editing, the sheet and its undo history stay open. Back on the canvas, undo consecutive saves from the same session in one step. If a teammate changes the shot list while you hold down a row control, releasing the mouse cancels that action.
- Select characters, scenes and shots by group, choose image and video models and settings, and add up to 100 drafts at once. On collaborative canvases, undo or redo the batch together. The app flags conflicts when teammates change the script, drafts, frames or groups.
- Type a shot duration or adjust it with the arrow keys. Set image and video output counts separately when expanding a script, and choose a transparent background on supported models. Team templates show who shares them and keep fully selected frames after excluding assets and director scenes.
- Undo and redo treat the nodes and frames added by a duplicate, paste or template as one change. Before removing nodes, the client checks their shots, director scenes, versions, frames and groups. Undo stops if a teammate has added another node to a new frame.In free layout, press `⌘+D` (`Ctrl+D` on Windows and Linux) to duplicate the selection below the original. Each repeated paste at the same point shifts by 40 canvas units on both axes.
- In free layout, drag from either side of a node. Click a label on a connection to change the input role or remove it. Selecting a node highlights its main sources and downstream connections. Dashed lines indicate hidden nodes along the path.
- Draft connections save automatically. When editing the references of an existing image or video, click **New version** to submit the changes. Team projects show who generated the current version in the node panel. If a teammate switches versions, you can save your unsubmitted changes as a separate draft.
- Use the node panel or context menu to cancel your own outputs during preparation, review or queuing. The app checks the workspace, requester and node version first. Outputs already in progress continue, and the panel shows the credits refunded.
- Switch versions of text, script and generation nodes. Generation history shows thumbnails, models, creators and status, newest first. Switching or deleting a version checks for team changes and stops if the current result or a draft that uses it has changed, is saving or is queued for generation. Return to a version to resume its local generation draft.
- Canvas node details show the original prompt, model, settings, references, and file information. Team members can see who started a generation. Guest links hide the member, Agent project, and credits. Editors, including guests with edit access, can reuse a generation as a draft and undo the copy in one step.
- Drop files on an empty part of the canvas to place them there, or on a draft or compatible generation to connect them. **Add input** in the side panel accepts library items and multiple local files. If the target version, inputs or selection change during upload, the files stay on the canvas for you to reconnect.
- Consecutive imports preserve batch order on this device. If an uploaded video has no cover and starts on a nearly solid color, the app tries frames at 1, 2 and 4 seconds.
- In Library, filter images, videos and audio by project, generated files, uploads, favorites or collections. Use the icon next to Favorites to browse collections. Right-click an asset on the canvas to favorite it, add it to a collection, remove it or create a new collection by name. Select a checked item to locate its node. In Characters, edit a character's main look, voice and reference audio. Select a look or audio sample to add it to the canvas.
- Create, update or revoke a public link for the selected image or video on a canvas. Downloads are optional when the original file is available. The app checks the workspace, asset and link settings before each change. The link only grants access to the shared work.
- Right-click a canvas image to add the selected result as a character look or create a character. The library shows which team shares it and checks the workspace and source image before saving. Search voices by name, language or gender.
- Connect video, audio or text to an audio draft for dubbing, vocal separation or speech. Changing the portrait in a face swap or motion transfer draft requires confirming consent again.
- Search voices by name, language and gender in speech drafts and existing speech nodes. Choosing a character checks the workspace library and applies the voice model, voice, style and speed while preserving the script and input connections. Speed changes in steps of 0.05×.
- Retry audio and video editing model lists separately. Drafts keep their original settings when a model is unavailable or no longer supports the selected task. Choose a replacement to continue. Single and batch generation check text, lyrics, delivery, voice and source duration.
- Video edits and face swaps support up to five non-overlapping segments. Drag the thumbnail strip or use the arrow keys to adjust segment boundaries and the continuation point. Hold `Shift` for five steps. The inspector and batch confirmation show estimated credits for the selected durations.
- Video nodes support automatic subtitle removal and precise erasing in selected areas and time ranges. Credits are based on the full video duration. The app checks pricing, member limits, and the source before submitting, then adds the result as a downstream node. Reopen the same tool on the same video to resume your selection while the canvas stays open.
- Drag across an empty area to select multiple nodes. Hold Space and drag to pan, or pinch on a trackpad to zoom. In **Free layout**, drag nodes to position them. **Auto layout** arranges nodes by source. Press `M` to toggle the minimap. Drag on the minimap to pan. Click a teammate’s colored marker to jump to their selection or pointer.
- Hidden node titles and ports stay out of the click area when you zoom out. Select newly visible cards immediately after zooming, or click a visible input label to edit its connection.
- In free layout, **Tidy** in the toolbar arranges each tree containing a selected node. It leaves room for other nodes and locked or collapsed frames. With no selection, it tidies the whole canvas and treats frames as units. Right-click a multiselection to tidy just those nodes. Tidy, undo and redo check primary connections, node sizes, positions and frame membership.
- Nodes with an automatic aspect ratio follow the first image input, or the source video for video edits, even across frames and hidden groups. Upgrading an older canvas checks the layout mode and all placed nodes first. If someone has moved a node, review the refreshed layout and select **Retry**.
- Press `?` to see available shortcuts. In canvas prompt fields, use `Shift+Enter` or `Cmd+Enter` (`Ctrl+Enter` on Windows and Linux) to generate and `Enter` to insert a line break. Switch to `Enter` to generate and use `Shift+Enter` for line breaks.
- Click a node title to rename it using up to 40 characters. Press `Enter` or click elsewhere to save, or press `Esc` to cancel. Clear the name to restore the default title.
- Press `Cmd+F` or `Ctrl+F` to find nodes. Sort the node list and filter it by type or status. Break text or video into shots, edit characters, locations, timing, visuals, camera moves and dialogue in the shot list, then expand it onto the canvas. Open Find from the node list to locate nodes by operation, reference name, or group. Results update as teammates edit the canvas.
- Before breaking down a video, review its duration, audio track, dialogue transcription cost and available credits. Each video can be up to 5 minutes long and yield up to 60 shots.
- Choose **New coded video** or open **Coded video** on a text node. Write a `draw(ctx, t, env)` function or ask the model to generate or revise it. Start from image ports to use up to eight pictures in connection order. Click **Preview** to run locally. Press Space to pause and the arrow keys to step through frames. Drawing supports common Canvas 2D paths, text, gradients, transforms and images. Output is a silent 1–30 second H.264 video at 30 fps, with 1080 pixels on the shorter side.
- In coded videos, use `Path2D` to reuse SVG paths and `addPath` to combine shapes. Set `ctx.filter` to apply up to eight filters to shapes, text or reference images, including blur, drop shadows and color adjustments. Use `createPattern` to tile a reference image or a snapshot of the canvas, including single-axis repeats and transforms. Use `drawImage` to copy a region of the current frame. Each frame can use up to eight canvas snapshots for patterns.
- Before uploading a coded video and before adding it to the canvas, the app checks the code version and reference images. If a teammate changes a source, the uploaded video stays in the library.
- Use **More** in the image tools to crop, rotate, flip or split a grid into individual images. When trimming video, drag clip edges and use the arrow keys for small adjustments. Hold `Shift` for larger steps. If a teammate replaces the source or changes the selected result during upload, uploaded files stay in the library without being linked to the new source. If part of an upload fails, retrying processes only the remaining cells or clips.
- In full-screen canvas previews, use the arrow keys to browse available results, zoom and pan images, or inspect the current file. Videos loop muted by default. Space pauses or resumes playback. Guests can preview results without changing the team's selection.
- Online media loads from the site. Seeking in a video requests byte ranges from the temporary HTTPS storage address when available. The session cookie stays on the site.
- Use **Add to canvas** in the library or full-screen preview to send media to another canvas in the current workspace or create a new one. It adds the result on screen. If the generation is already on the destination canvas, its selection stays unchanged.
- Select an image to repaint or erase a region. Use the brush, eraser, rectangle or lasso to edit the mask. You can invert the selection or undo strokes. To extend the image, drag the edges of the outpainting frame. Results appear as new nodes.
- Mark points and regions on images and video frames, then move, resize or undo them. Models receive a video clip or stills. The editor checks workspace access, sources and results before and after submission to avoid duplicate nodes. Capture the first, last or current frame, press `S` to save the current frame, or `Shift+S` to reference it in a new image draft.
- When prompt enhancement is available, image and video nodes and the annotation panel let you enhance or undo a prompt. Enhancements keep annotation, media and text references. Edits made while a request is pending take precedence.
- Canvas Agent cards open cutout, image upscaling, layer separation, video upscaling, inpainting, object removal and outpainting on the specified result. Open the same tools in the inspector, including the image’s More menu. Review settings and estimated credits before submitting.
- Canvas Agent groups tool steps, shows elapsed time and unfinished tasks, and locates nodes from generation and refinement cards. Enter advances or submits an answer. Run approvals update immediately and stay closed when older messages arrive.
- You can annotate and refine media inside a locked frame. New results stay outside locked frames. The app checks the original, price and monthly team allowance before submitting. If the original is replaced after submission, find the result in the library.
- Select an unexpired video preview and choose **Finalize in 1080p** to review its expiry and estimated credits. The full video appears downstream. If a teammate replaces the original, find the result in the library.
- Paste PNG, JPEG or WebP images up to 20 MB each and MP4, WebM, MP3, WAV or OGG files up to 100 MB each onto the canvas. Canvas Agent also accepts UTF-8 TXT and MD files and keeps valid items from mixed selections, drops and pastes. Each message allows 10 attachments totaling 40 MB, with 20 MB per image, 30 MB per video or audio file and 1 MB of text in total.
- Paste an image or media file into a prompt that accepts references to connect it to the current node. If the selection or connections change during upload, the file stays in the library.
- Type `@` in a canvas image or video prompt to find connected inputs and available nodes by name, prompt or number. Workspace members can also choose linked Agent assets, character looks and library files. You can mention a connected look by character name again. It keeps its original connection and reference number. Use the arrow keys to navigate, Enter or Tab to insert, and Esc to close. Guest editors can only reference content on the shared canvas.
- Use **Camera angle** or **Lighting** to adjust the camera or light. Review the downstream drafts and the total credit cost before starting the batch. Reopen the editor if a teammate replaces the source or switches the selected result.
- Select image, video or audio nodes and send them to the timeline. Drag the top edge to resize the dock, or expand it for multitrack editing. Choose an aspect ratio, switch cuts, create a rough cut, transcribe dialogue, remove subtitles or replace clips whose source has changed. The app renders the MP4 locally, uploads it to the workspace and adds it to the canvas. It saves a copy to the selected disk library or Downloads.
- Add a selection or an entire frame to the timeline in one undoable step. Visuals and audio play in canvas order on separate tracks. Trimming updates only the active clip and stops if a teammate edits the same clip. Smart rough cuts check the cloud edit, dialogue recognition price and available team credits before submission.
- Canvas editing checks the cloud edit, subtitle track, quote and team allowance before transcription. If the edit changes, confirm the existing result in the Text panel. After a restart, applied results only need their status synced.
- Canvas timelines mark source updates and subtitle removal per clip. Removal checks the quote, team allowance and edit revision, then resumes from the same job on reopen. Replacements preserve current trims and speed and support undo. Results for deleted, replaced or locked clips stay in the library.
- The editor shares a media cache across previews, waveforms, filmstrips and exports, scoped to the app data directory, site, account and team. Renewed signatures reuse the same cached file. Changing workspaces or losing access stops pending downloads.
- If a teammate changes or deletes a cut, you can save your timeline as a new cut. Saves retry automatically after a network error. Reload missing media or replace it from the source node. Resolve unsaved changes before leaving the canvas.
- Press `Tab` on a selection to continue downstream. Assign reference roles to connections, check sources, execution order and total credits, then run a selection or rerun just the nodes with changed sources. You can group a selection, put it in a frame or save it as a template. Send a frame's media directly to the timeline.
- Press `B` to skip or resume drafts, or resume a skipped draft in its inspector. The client checks sources and downstream links before applying, undoing or redoing the change.
- Select multiple nodes to group them, run drafts, send clips to the timeline or download results. In **Free layout**, align the left edges, tops or vertical centers, or distribute three or more nodes horizontally. Alignment keeps frame membership intact and skips locked frames. If a teammate moves a reference node or locks a frame, the app reports a conflict.
- Before generating, running a batch or processing a script, the app checks the nodes, connections and input media. Review any changes from collaborators before resubmitting. Moving or renaming a node and adding comments do not affect submission. Batch runs skip nodes with pending version edits.
- While a run has launched a node but its new version is still syncing, editing and generation are paused for that node. The client reloads the canvas and respects version changes made by teammates.
- The **Source updated** badge shows which inputs changed and the cost of a new version. Regeneration uses the currently chosen results from those sources. If a portrait reference changes, confirm permission to use the new image.
- Click the plus sign on the right to create a draft. With multiple nodes selected, the number next to the plus sign counts usable inputs. Drag to a draft to add inputs. In **Free layout**, drag to empty space to choose a new node. Its port appears where you released the pointer. The node joins the frame containing its center.
- In **Auto layout**, click above or below a generated result to place a new draft first or last among branches from that source. With permission, drag from the left to another image or click the left plus sign to choose a source from the library. This creates a separate draft for a new version. Drafts join the frame of their main source. The app checks the sources, frame and branch order before saving.
- Select nodes and press `Shift+F` to put them in a new frame. Click the title to select visible members or double-click it to rename the frame. Double-click a collapsed frame to expand it. In **Free layout**, drag the title to move the frame and all its members, including hidden ones. Drag the bottom-right corner to resize. Members whose centers fall outside leave the frame, and unframed nodes whose centers fall inside join it. One undo reverses a move or resize along with any membership changes. **Auto layout** arranges frames according to the connections between their members. If a teammate changes frame membership during a drag, the app checks membership again and preserves their changes.
- Click a dot next to a node’s name to isolate a group, select its members, or change which selected nodes belong to it. Click the extra count to open the group list. Isolating a group affects only your view. Hiding a group affects all members. Right-click a node to join or leave a group by name and color. Select all visible ungrouped nodes from the Ungrouped row. Removing nodes from multiple groups takes one undo. The app checks group names, colors, visibility and membership and only undoes confirmed changes. Double-click a group name to rename it. Counts include only nodes still on the canvas.
- When a node has multiple results, click the count in the upper left to view them or use the arrows to switch. Drafts that directly reference the node update with it unless already queued. Undo reverses the switch and the draft changes together. Review connections if a teammate edits the source or a draft at the same time.
- Extract the first, last or current video frame, separate audio or trim multiple clips. The new nodes link to their source. Before replacing media, the canvas checks the original file, version and downstream references. The canvas asks for confirmation when an uploaded file will clear the node’s version history or an uploaded video will disconnect image or frame references.
- Hover over a video node for a muted looping preview. Select it to play, pause, scrub or toggle sound. Project owners can open the frame picker at the current position. Audio waveforms load when you select the node or use its controls. Click a waveform to seek or drag it to move the node. Playback positions stay local.
- Open **3D stage** from the add menu to pose figures, add motion steps, place shapes and set up cameras and keyframes. Press `W` to move, `E` to rotate or `R` to scale. Use the left and right arrow keys to switch steps. Drag an axis or plane to constrain movement. Drag a ring to rotate an object or joint. In Free view, drag the right mouse button to pan and the middle mouse button to zoom. Press `Esc` to cancel a drag. Free view also shows movement paths. Click the inset to return to the camera. Export color, depth and skeleton images or camera and skeleton videos. The app merges team edits to different objects, steps or keyframes. If changes conflict, save your version as a separate node.
- The 3D director merges edits by axis and preserves teammates’ changes during undo and redo. It checks submitted scenes after reconnecting and waits for saves before leaving the canvas.
- In the 3D director, use thumbnails to link, replace or unlink character references. Rendering checks team access, scene, frame and draft references before upload and before adding results to the board. A partial upload adds only successful assets.
- Enter exact positions, rotations, dimensions and camera settings in the 3D director. Use the arrow keys for small changes or hold Shift for larger steps. Drag the sliders for height, joints, focal length and duration. Free view includes a camera preview. Camera view shows the frame and the area beyond it. Drafts are selected by default for color renders and camera videos. Start generation separately.
- In **3D stage**, select a figure and click **Capture motion from video**. Choose a canvas video. The app detects one person automatically. To choose a specific person, draw a box around them in the first frame. Click once to clear the box. Turn off **Follow the person’s movement** to keep the figure in place. The app processes up to 15 seconds locally at 8 frames per second. It downloads, verifies, and caches a 6.1 MiB pose model from the current site on first use and a 2.8 MiB detection model the first time you use automatic detection. Preview the result, then click **Apply motion** to replace the figure’s pose and steps and update the current camera’s duration. One undo reverses these changes.
- Open Agent from the canvas toolbar to reference selected nodes or type `@` to search nodes, library images and videos. Repeated references to the same file count once toward the 10-file limit shared with local attachments. Skipped files show individual reasons. You can switch or rename conversations, answer questions, and stop a run. Press `Alt+Enter` during a run to queue a message. Messages are sent in order while the active conversation is open and idle. Click an operation to locate its nodes and frames. Review nodes and costs before starting a batch, and confirm inpainting, erasing, or outpainting in the corresponding editor.
- Canvas chat loads attachment names and image or video thumbnails on demand. Click a node mention to find it on the canvas, or retry attachments that failed to load.
- When a Canvas Agent chat is deleted, restore local drafts, attachments and queued messages to a new chat before leaving the canvas. Manually entered card replies become text. Closing the panel, switching conversations, a teammate’s instruction, a stop, a rewind or a connection failure pauses the queue. Check the conversation for unconfirmed deliveries before sending each message.
- With Canvas Agent open, the chat list flags updates in other chats and new operations refresh the canvas. Before a rename or deletion, the client checks for conflicting changes from teammates.
- Agent projects, canvas chat and linked assets are available to authorized members or when enabled sitewide. Both project types remain visible without access, and members can still create canvases and unlink projects.
- Canvas Agent waits for node saves and checks the canvas and chat before sending, continuing or replying to cards. If a referenced node or input changes while a message is queued, the queue pauses and keeps the draft for review.
- Agent and Canvas Agent load older messages without gaps. Agent reloads the latest messages after a teammate rewinds a chat. Unsent Canvas Agent card replies stay in that chat and can be added to the draft.
- The main Agent keeps unsent messages, attachments, mentions, selections and form entries in memory for each project and chat. Failed sends preserve both drafts. Workspace changes and app exit also check inactive chats.
- The main Agent refreshes team chats with the project. If a teammate deletes a chat, you can recover unsent messages, attachments, form entries and queued instructions as drafts in a new chat in the same project. Each draft is sent manually.
- Before a rewind, retry or edited resend, the main Agent checks the project version, chat and messages with the site. It keeps local edits if anything changed or the check failed, and skips edits canceled or modified during verification.
- Select assets and segments across episodes, or Shift-click to select a range. Reference up to 20 items per message, limit the Agent to those items, or send selected segments together to the linked canvas.
- Open **Disk library** in the top bar to choose where the current workspace saves files.

### Collaboration and sharing

Collaboration and generation tools depend on the site’s APIs. On sites that only provide snapshots, the app checks for team changes every four seconds and supports team links. Live pointers, comments and guest sharing are unavailable. If the site lacks cloud editing, the app saves cuts locally by account, workspace and canvas and exports to the disk library or Downloads.

- Open the online member list to jump to a teammate’s selection or follow their view. Members with the same name have numbered labels. The inspector shows who else has selected the node. If either person disconnects, the app waits up to 15 seconds for a fresh view from the same teammate and resumes following automatically. Pan and zoom settings are saved on each device.
- Press `C` to comment. Drag a pin to move a discussion to another node or a point on the canvas. You can reply, edit, resolve and reopen threads. Open **Drafts** in the comments list to resume unsent comments, replies and edits while the canvas is open. If the thread or node is unavailable, choose a new spot to post the draft. If someone edits the same comment, compare the versions and choose which one to keep. While the canvas is open, the comment list and pins flag new discussions and replies from teammates.
- The app retries temporary failures when loading comments. Before sending a reply, it checks the pin location, original text and resolution status. If a teammate changes any of these, your draft stays open. Locate the original comment and review it before sending. You can reopen a resolved thread when sending your reply. If delivery is uncertain, the client reloads the discussion to check the author, location or thread, and text. Once it finds the new comment, it clears the matching draft only if you haven’t changed it.
- A rename and a text edit merge automatically. In the storyboard table, edits to different cells merge by row ID, even if a teammate inserts a shot or changes the order. After a network interruption, the app reads the latest canvas before retrying a save. If two people change the same field, keep your input, use the current canvas value, or save a new node. If a teammate removes the node, you can still save pending edits to a new node while the canvas is open.
- On a live canvas you can move the same node several times and undo each move. After a brief network failure, the app checks the positions and frame membership of every node in the move. It skips saved changes and stops if a teammate has moved a node elsewhere.
- If two people rename a group or frame at once, the editor that encounters a conflict keeps its draft while the canvas is open. Reopen the name field to review it and press Enter to save.
- The app checks node contents and links before removing nodes or undoing a node creation. When you switch to automatic layout, it checks all saved positions. If a teammate has changed them, review the current canvas and retry. While the live connection is down, the app checks for changes every four seconds.
- Returning to Projects, closing a canvas window, or quitting from the macOS app menu waits for pending saves and prompts you about unsent drafts. Press Esc to stay on the canvas. Saves already in progress continue.
- Use the share menu to copy a team link or create, change and revoke guest links. Choose **Open canvas link** in the project list and paste a link from the current site. Confirm the workspace switch when opening another team's canvas. Retry a failed team lookup or workspace switch without losing the nodes selected in the link.
- Project cards check the latest project details before renaming, deleting, linking, or unlinking. The sharing panel checks the guest link and its permissions before copying, changing access, or revoking the link. When another member has made a change, the app shows the latest state and waits for you to try again. If a connection error leaves the outcome uncertain, the app reads the current permissions again to avoid repeating the request.
- Anyone with a view link can view the canvas without signing in. Edit links let signed-in guests make changes. Guests cannot run generations, add files or access the team's disk library.
- When a guest link changes to view only, use Unsent text at the top of the canvas to recover unsent node text, prompts, storyboard edits, and comments. Submit them manually if you regain edit access. Leaving the canvas or revoking the link clears this text.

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

On pushes to `master` and pull requests, `Check desktop client` runs Clippy and the workspace tests on Linux, Windows and macOS 26 Intel. Manual runs offer `arm64` and `x64` for macOS and default to Apple Silicon. The macOS tests build and cache FFmpeg separately for each architecture.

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
3. Commit and push the changes, tag that commit `v<version>`, and push the tag. The [release workflow](https://github.com/shotpoet/desktop/actions/workflows/release.yml) builds nine packages and two manifests, then verifies the uploaded files before publishing. The client checks [ShotPoet desktop releases](https://github.com/shotpoet/desktop/releases/latest) for updates. Published versions cannot be overwritten.

Manual runs default to `build_only`. GitHub Actions retains the packages and manifests for 14 days. Clear `build_only` to publish the selected commit. Only the publishing job has `contents: write` access through `GITHUB_TOKEN`.

## License

ShotPoet Desktop is licensed under the [GNU Affero General Public License, version 3 only](LICENSE) (`AGPL-3.0-only`). Third-party components retain their own licenses. See the [FFmpeg notice](packaging/ffmpeg/NOTICE.md) for the bundled FFmpeg binaries and libraries.
