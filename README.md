# Folder DIT

[English](README.md) | [简体中文](README.zh-CN.md)

Folder DIT is a Rust desktop application for browsing, tagging, and assigning display names to local photo and video collections. It also provides a small command-line interface for scanning and registering project folders. The application interface and command output are currently in Simplified Chinese.

The Cargo package and executable are named `folder`.

## Build and run on macOS

Prerequisites:

- A current stable Rust toolchain with Cargo. The project uses Rust edition 2024; no minimum supported Rust version is declared.
- Xcode Command Line Tools, including a C compiler for the bundled SQLite dependency.
- FFmpeg tools for video features: `ffprobe` reads metadata, `ffmpeg` generates previews and proxy chunks, and `ffplay` plays audio.
- A desktop session for the native window and folder/file dialogs.

If needed, install Apple's build tools with `xcode-select --install`. With Homebrew installed, `brew install ffmpeg` installs the media tools; confirm that `ffmpeg`, `ffprobe`, and `ffplay` are on your `PATH`.

From the repository root:

```sh
cargo build --locked
cargo run --locked
```

Running without arguments opens the **Folder DIT** window. The initial screen waits for a project folder; it does not automatically scan a directory. The first build downloads Cargo dependencies and compiles bundled SQLite.

To build an optimized executable:

```sh
cargo build --release --locked
./target/release/folder
```

SQLite is linked through `libsqlite3-sys` with its `bundled` feature, so a separate SQLite server or command-line installation is unnecessary. The source also contains Linux integration; Linux environment setup is not covered here.

### Build on Windows

On a Windows x64 desktop, install Rust stable with the MSVC toolchain and Visual Studio Build Tools with “Desktop development with C++” and the Windows SDK. Add FFmpeg, ffprobe, and ffplay to `PATH`. From the repository root in PowerShell:

```powershell
cargo test --locked
cargo build --release --locked
.\target\release\folder.exe
```

Windows builds use `winresource` to embed the ICO in the executable. This UI revision has only been verified locally on macOS; Windows builds and runtime verification are pending.

### Icon assets and regeneration

`assets/app-icon.svg` is the editable master. Matching `app-icon.png`, `app-icon.icns`, and `app-icon.ico` assets supply the running window, macOS application bundle, and Windows executable respectively. Normal Cargo builds use the committed assets without Node.js or image tools. The macOS packager copies ICNS into `Contents/Resources` and sets `CFBundleIconFile`; running a bare executable does not verify the Finder/Dock bundle icon.

Only after editing the SVG, install Node.js and the design-time Sharp tool and regenerate the assets:

```sh
npm install --prefix /tmp/folder-dit-icon-tools --no-package-lock --no-save sharp
NODE_PATH=/tmp/folder-dit-icon-tools/node_modules node scripts/generate-icons.cjs
```

This updates PNG, ICNS, and the ICO containing 16–256 pixel sizes, without producing an installer. On Windows, install Sharp in a temporary tools directory and set PowerShell's `$env:NODE_PATH` to its `node_modules` before running the same script.

### Automated test builds

[Desktop CI](.github/workflows/desktop.yml) runs on pushes, pull requests, and manual dispatches. It uses Rust 1.91.0 on native macOS 15 ARM64 and Windows Server 2025 x86_64 runners, checks formatting on macOS, and runs locked tests and release builds on both. Each job installs and checks `ffmpeg`, `ffprobe`, and `ffplay`; missing media tools fail the job.

After a successful GitHub Actions run, download `folder-dit-macos-arm64` or `folder-dit-windows-x86_64` from its artifacts. The ZIP contains a macOS `.app` or Windows `.exe` and runtime instructions; the artifact also includes a separate SHA-256 checksum. FFmpeg remains an external prerequisite. Normal push/PR builds and manual runs with the default `sign_macos=false` produce unsigned test packages; the macOS app is not notarized.

An owner can request Developer ID signing and Apple notarization by manually running **Desktop builds** from `main` with `sign_macos=true`, after configuring the six repository secrets listed in the signing step of [desktop.yml](.github/workflows/desktop.yml). Notarization uses `APPLE_ID`, `APPLE_TEAM_ID`, and `APPLE_APP_SPECIFIC_PASSWORD`; generate the app-specific password at [Apple Account → Sign-In and Security → App-Specific Passwords](https://support.apple.com/en-us/102654) with two-factor authentication enabled. Use an app-specific password, never the normal Apple Account password. No `.p8`, API key ID, or Issuer ID is required; repository Secrets and Actions permissions are still needed. Signing is restricted to manual runs on `refs/heads/main`. A successful signed run provides the `folder-dit-macos-arm64-signed-notarized` artifact containing `folder-dit-macos-arm64-signed-notarized.zip` and its checksum. Windows stays unsigned. No path publishes a GitHub release or deploys the app. Verify the actual signed workflow results and the downloaded app before treating a build as successfully signed and notarized.

## Use the desktop app

The original two-pane layout is retained: a top toolbar, a left media browser and filters, and a scrollable right pane containing preview, media information, and category/shot tags in that order. The initial window is 1180×760, with a minimum of 860×560. Appearance follows the system, using `#f5f5f7` light surfaces, neutral dark surfaces, and Apple Blue for interactive emphasis.

Buttons respond immediately on press and use a critically damped spring to scale to about 97%. Release restores their current presentation smoothly, without moving the hit target or locking input. **减少动态效果** (Reduce motion) in the toolbar disables scaling and transitions while preserving immediate color feedback; this option applies only to the current window. The icon uses a translucent frosted folder, diffused blur, and glass lens edges.

1. Click **选择项目文件夹** (Choose project folder). The app registers the folder and recursively lists recognized images and videos. If the project has no saved proxy location, choose whether to store proxies inside the project or in another folder. Click **代理位置** (Proxy location) in the toolbar to change this choice later.
2. Select a file to view its preview and available metadata. Videos play automatically by default. Turn off **自动播放视频** (Autoplay videos) to show a still preview on selection; the setting is saved for this project across launches. Click the preview or **播放** (Play) to start playback, and use the time slider to seek. Metadata and previews load in background workers.
3. Open **标签规则** (Tag rules) to create a hierarchy of **分类** (Category) tags and a separate **镜头类别** (Shot type) hierarchy. Rules can have keyboard shortcuts.
4. Apply tags to the selected file using its tag buttons or assigned shortcuts. Search by source filename/path or display name, applied tag, or an inclusive `YYYYMMDD` date range.
5. Use **生成名称 (R)** (Generate name) for the selected categorized file, or **批量生成名称** (Generate names in bulk) for all categorized files in the project. Bulk generation skips uncategorized files and is not limited to the current search results. These actions save display names in SQLite without changing files on disk.

The media panel defaults to **目录树** (Directory tree), with expandable folders built from the imported media paths. Switch to **列表** (List) for a flat view; the choice is remembered for the project. Searches show only branches containing matching files. In tree view, next/previous keyboard navigation follows the tree's file order and opens the selected file's parent folders.

Video thumbnails, including tree leaves, show a duration badge in the bottom-right corner: `MM:SS`, or `H:MM:SS` for clips lasting at least an hour. `…` means metadata is loading; `--:--` means the duration is unavailable. Image thumbnails have no duration badge.

### Video preview proxies

Playback uses reusable H.264 `.ts` proxy chunks of up to two seconds at 24 fps. Preview encoding first tries available H.264 hardware encoders (VideoToolbox on macOS; NVENC, QSV, or AMF on Windows), then falls back to software if hardware is busy, fails, or stops making progress. Encoding has time limits and remains cancellable. Hardware encoding targets 500 kbps; the software fallback uses CRF 32. Both use a 500 kbps VBV maximum rate and a 1 Mb buffer to reduce proxy size. Short clips and container overhead can make the measured average bitrate higher. Selecting a video immediately starts preparing its current chunk in the background, even with autoplay off. Pressing Play reuses that preparation instead of restarting it. After the current chunk is ready, the app keeps buffering the rest of the selected video from the playhead onward, including while paused. It does not wait until playback approaches the next chunk. An uncached position can still require FFmpeg processing, but preparation begins before you press Play and later visits reuse the completed chunk.

Seeking restarts background preparation at the new position; switching files or changing preview resolution cancels obsolete work. Current playback and preview requests take priority over the selected video's background preparation. Proxies contain video only; audio is played from the original file with `ffplay`. Proxy resolution follows the preview size. Changes to the source path, file size, modification time, or proxy resolution prevent reuse of an incompatible cached chunk.

**闲时准备代理** (Prepare proxies while idle) is enabled by default and saved per project as `proxy.idle_render`. While the app remains open, 60 seconds without keyboard or pointer input anywhere in the current desktop session allows it to prepare the other project videos, one at a time, after the selected video has finished buffering. Input or foreground preview/playback work cancels the current background chunk promptly; completed chunks remain reusable, and preparation resumes during a later idle period. Idle preparation of other videos pauses when the 512 MiB cache budget is full instead of evicting and regenerating the library. This toggle controls idle preparation of other videos; the selected video always buffers ahead. Idle detection measures input inactivity, not CPU load or power state.

The blue line below the timeline shows completed proxy ranges, and **已代理** (Proxied) reports their total duration and percentage. Only complete chunks at the current preview resolution count; unfinished work, gaps, and evicted chunks are excluded.

Proxy generation and playback are local; the app does not upload proxies to a cloud service. Each chosen cache root has a best-effort 512 MiB limit. Cleanup removes older unused completed chunks, protecting active and recently generated chunks, so disk usage can temporarily exceed that limit.

### Export a video range

Select a video with a known duration, seek to its start point, and press **I** or **标记入点 (I)** (Mark in). Seek to its end point and press **O** or **标记出点 (O)** (Mark out). The timeline fills the available preview-panel width and resizes with it; compact current-time and duration readouts appear on a separate row. Compact white opposing brackets mark In and Out around a neutral range band, with a distinct red playhead showing the current position. Both points must be marked within the video duration. Reversed points swap automatically, whether you mark Out before an existing In or In after an existing Out; equal points remain invalid for export. Use **清除入点** (Clear in) or **清除出点** (Clear out) to remove one marker, or **清除范围** (Clear range) to remove both. Marking and clearing only change the range selection; they do not alter the media file.

While paused, use **Left/Right** to refine the playhead by one 24 fps preview frame (`1/24` second) before marking a boundary. This advances preview time rather than indexing native source frames. Holding an arrow repeats the step, including with timeline focus; steps clamp at the video start and end. Arrows do not seek during playback, text editing, or open dialogs.

Click **导出选中范围…** (Export selected range) or **分割视频** (Split video) and choose a new MP4 destination in the Save As dialog. FFmpeg exports the range from the original source using H.264 at CRF 18 with AAC audio when present. The original video stays unchanged, and existing destination files are never overwritten. Export runs in the background and can be canceled from the status bar.

### Display names

Generated display names use this recipe:

```text
YYYYMMDD_category-path_original-stem.ext
YYYYMMDD_category-path_shot-path_original-stem.ext
```

Tag hierarchy components are joined with hyphens. A category is required; shot tags are optional. New display names derive their original stem from the unchanged source filename; files renamed by older versions reuse their saved original stem when available. Repeated generation therefore does not keep adding prefixes. Duplicate display names are allowed: each belongs to a separate media record identified by its actual project-relative source path.

The tree and list show the display name when one is set, with the source filename/path separately under **源文件** (Source file). The details panel shows **磁盘文件** (Disk file) and **显示名称** (Display name), or **未设置** (Not set). Use **清除显示名称** (Clear display name) to return to showing the source name. Search matches both source paths and display names.

Generating or clearing a display name only updates the SQLite mapping. It does not rename or move the original file. Folder hierarchy, playback, proxies, and tag assignments continue to use the actual source paths. Bulk generation saves the label changes in one database transaction.

Dates use the video's parsed capture time when available, otherwise the file modification time, and finally a saved manual date. Capture times are displayed in the laptop's current system timezone, including the UTC offset and daylight-saving rules for that timestamp. A timestamp without a valid source timezone stays visible as its marked original value instead of receiving an assumed timezone. Generated names and date filters use the same local date. The manual date field appears only when no automatic date is available.

### Keyboard controls

| Key | Action |
| --- | --- |
| Down or Enter | Select the next matching file in the current view's order |
| Up or Shift+Enter | Select the previous matching file in the current view's order |
| Space | Toggle play/pause for the selected video, including when the timeline has focus |
| Left / Right | While paused, step backward / forward by one 24 fps preview frame (`1/24` second); hold to repeat |
| R | Generate a display name for the selected categorized file |
| D | Move the selected file to the system Trash |
| I / O | Mark the selected video's in / out point at the current playhead |
| Configured tag shortcut | Apply its tag to the selected file |

Space toggles once per press; it ignores held-key repeats, modifier combinations, text inputs, and open dialogs. Shortcuts are suppressed while editing text or tag rules. Plain `R` and `D` are reserved. The tag editor also prevents new `I`/`O` bindings; existing bindings are retained, but video range controls take precedence when a video is selected. **D** and the **移入回收站** button act immediately; the app does not show its own confirmation dialog. On macOS, the Trash action uses Finder through `osascript` and may trigger an Automation permission prompt.

## Command-line interface

Arguments select CLI mode instead of opening the desktop window:

```sh
cargo run --locked -- help
cargo run --locked -- scan "/path/to/media"
cargo run --locked -- init "/path/to/media"
cargo run --locked -- projects
```

| Command | Behavior |
| --- | --- |
| `help` | Print command usage |
| `scan <directory>` | Recursively scan an existing directory and print results; does not register it |
| `init <directory>` | Register an existing directory, then scan it; does not create a new media directory |
| `projects` | List registered project IDs, names, and paths |

CLI scans include unknown file types and probe videos with `ffprobe`. GUI scans omit unknown types and probe videos after the initial listing.

For a single-file metadata diagnostic, supply a path explicitly:

```sh
cargo run --locked --example probe_check -- "/path/to/video.mp4"
```

## Local data and media tools

Each media project keeps its active database, settings, default proxies, and migration backups together:

```text
<project>/.dit-folder/
  config.json
  project.sqlite3
  proxies/
  backups/
```

SQLite may also create WAL and shared-memory sidecar files. Only the recent-project index remains at `~/.folder/projects.tsv` (`HOME`, falling back to `USERPROFILE`); it records project names and paths, not active tag metadata. Project IDs in that index are derived from the project path.

On first opening an older project, the app migrates its old home-directory database or legacy TSV into `.dit-folder`. SQLite migration uses the online backup API, including committed WAL data, and validates the snapshot before publishing the upgraded database. A recovery copy is saved in `.dit-folder/backups`. The old home-directory database is left untouched for recovery; once the local database exists, it is authoritative and the app no longer reads or writes the old database. Invalid local metadata produces an error instead of being silently replaced.

An old root-level `dit-config.json` is validated, backed up, and moved into `.dit-folder/config.json` without overwriting an existing local config. Its saved relative or custom proxy location is preserved. The old config is removed only after the migrated replacement has been checked. Read-only scans can read legacy settings without migrating them.

Playback, media view, and proxy settings use `.dit-folder/config.json`. For example:

```json
{
  "version": 1,
  "autoplay": true,
  "file_view": "tree",
  "proxy": {
    "directory": ".dit-folder/proxies",
    "idle_render": true
  }
}
```

`autoplay` defaults to enabled. The optional `file_view` accepts `"tree"` or `"list"` and defaults to `"tree"` when omitted. Relative proxy paths are resolved from the project root, not from `.dit-folder`; an absolute path can place proxies elsewhere. The location chooser uses `<project>/.dit-folder/proxies` for the in-project option or `<chosen-folder>/.folder-dit-proxies` for a custom folder. Changing autoplay, media view, idle preparation, or proxy location saves it to this JSON file. The location prompt appears only when the project has no saved proxy location.

The scanner skips `.dit-folder`, legacy `dit-config.json`, `.folder-dit-proxies` directories, and the configured cache location, so generated metadata and proxy chunks do not appear as source media. Proxy data is disposable; the database, config, and backups are not. A config is created when project settings are saved or migrated, rather than during compilation.

**导出 SQLite** (Export SQLite) exports the current tag data and display-name mappings. **导入 SQLite** (Import SQLite) replaces the current project's tag data and mappings with the imported data; it does not merge records, import media files, or rename source files.

### Database relationships

The canonical schema is [src/tagging_schema.sql](src/tagging_schema.sql), with SQLite `user_version = 2`. It follows third normal form: the source path and optional fingerprint belong to `media`; tag-tree ownership is stored only for roots, with descendants derived through parent links; each tag assignment stores only the selected endpoint, reconstructing its ancestor path when loaded. A selected endpoint can itself have children. The byte count hashed is derived as `min(file size, 1 MiB)` rather than stored redundantly.

Media identity, optional metadata, and history:

```mermaid
erDiagram
    media ||--o| media_labels : media_id
    media ||--o| media_origins : media_id
    media ||--o| manual_dates : media_id
    media |o--o{ directory_operations : media_id
```

Tag hierarchy and root ownership; descendant membership is derived:

```mermaid
erDiagram
    tag_trees ||--o{ tag_tree_roots : tree_code
    tag_rules ||--o| tag_tree_roots : tag_id
    tag_rules |o--o{ tag_rules : parent_id
```

Assignments store a selected endpoint, which may itself have children:

```mermaid
erDiagram
    media ||--o{ media_tag_assignments : media_id
    tag_rules ||--o{ media_tag_assignments : tag_id
```

| Table | Stored facts and relationships |
| --- | --- |
| `media` | Stable `id`, unique project-relative source path, optional source size and first-chunk SHA-256 |
| `tag_trees` / `tag_tree_roots` | Category (`C`) and shot (`S`) trees; roots reference a rule and its tree |
| `tag_rules` | Tag attributes and optional parent rule; descendant tree membership is derived |
| `media_tag_assignments` | Media/rule foreign-key pair for each selected endpoint; no duplicated tree, position, or ancestor list |
| `media_labels` / `media_origins` / `manual_dates` | Optional display name, legacy original stem, and manual date, each keyed by media ID |
| `directory_operations` | Optional media reference plus historical old/new paths, status, error, and timestamp |

Foreign keys are enabled for writes, and schema migration and saves use checked transactions. Application validation also rejects cycles, invalid roots, and multiple selected endpoints in the same tree for one media record. Historical `old_path` and `new_path` are deliberately snapshots, not foreign keys: they survive a media record being removed, when the optional `media_id` becomes null. Read-only imports accept supported older databases without modifying them; unsupported future versions are rejected.

For recognizing a file moved within the project, the app hashes up to the first **1 MiB of the original source** with SHA-256 and stores its full file size. A unique match between one missing path and one newly discovered path can retain the same media identity and metadata. This is a lightweight fingerprint, not a full-file content hash. Ambiguous copies are not automatically associated; hash-read failures preserve the previous identity rather than clearing metadata.

### Media executables

Media executables default to names resolved through `PATH`. Override them individually when necessary:

| Environment variable | Default executable | Purpose |
| --- | --- | --- |
| `FOLDER_FFPROBE` | `ffprobe` | Video metadata |
| `FOLDER_FFMPEG` | `ffmpeg` | Video thumbnails, still previews, proxies, playback frames, and range export |
| `FOLDER_FFPLAY` | `ffplay` | Playback audio |

Image previews use the Rust `image` crate. Recognized file extensions do not guarantee decoder support; for example, HEIC files are listed but may not preview. The app tries installed Chinese fonts, including PingFang on macOS. Missing fonts can cause square placeholders in the interface.

## Development

See [AGENTS.md](AGENTS.md) for the source map and development guidance.

Useful checks:

```sh
cargo test --locked
cargo fmt --all -- --check
```

Unit tests use inline modules and dedicated files such as `src/label_tests.rs` and `src/tagging_schema_tests.rs`. Media tests generate temporary videos with FFmpeg to exercise proxy generation, playback, and range export. Tests that return early when FFmpeg cannot start do not verify those media features in that environment. Use the running desktop application to check selection, duration badges, seeking, playback controls, range export, display names, and saved settings. Keep the English and Simplified Chinese README and repository guide synchronized when behavior changes.

Current incomplete features: directory-organization planning and execution exist in the source but have no entry point in the main interface; short-media warning settings are stored but not currently used to display warnings.
