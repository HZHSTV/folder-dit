# Folder DIT

[English](README.md) | [简体中文](README.zh-CN.md)

Browse local photos and videos, tag clips, and export selected ranges. Folder DIT opens a native window on macOS and Windows. You can also use your browser or share a project on a trusted local network. The host stores the originals and the project database.

[Start](#open-a-project) · [Search](#search-the-library) · [Shortcuts](#keyboard-controls) · [Recovery](#recover-an-earlier-project-database) · [Build](#build-from-source)

> **Upgrading from LadybugDB 0.22.3?** Close the old app first. Opening the project can change its database format. Read the [backup and recovery steps](#recover-an-earlier-project-database) before switching versions.

## Open a project

1. In [Desktop builds](https://github.com/HZHSTV/folder-dit/actions/workflows/desktop.yml), open a successful push to `main` and download the artifact for your computer. On Windows 11 on Arm choose `folder-dit-windows-arm64`. On Intel or AMD Windows PCs choose `folder-dit-windows-x86_64`.
2. Extract the download and the ZIP inside. Keep the bundled libraries alongside the app. On Apple silicon open **Folder DIT.app** (signed and notarized). On Windows open **folder.exe** (unsigned).
3. **Welcome to Folder DIT** introduces the workspace and checks the [FFmpeg video tools](#set-up-ffmpeg). Choose **Skip** to continue without setup. The app remembers your choice across projects and owner views. Reopen the guide under **Settings → Getting started…**.
4. Choose a project folder and a proxy location. Folder DIT scans subfolders for recognized media without moving the originals. A listed file may still lack decoder support. Switch between the tree and list views to change browsing order.
5. Select an item in **Preview**. Drag dividers or choose a layout from **Workspace**. In **Settings → Preferences**, choose language, appearance and autoplay. On macOS, native menus appear in the system menu bar.

Use **File → Open browser view** to join the same session. Closing a companion tab leaves the native session running. Quitting the native app ends it. The browser view uses embedded assets. A packaged app needs neither Node.js nor a separate database server.

### Set up FFmpeg

Only the host needs `ffmpeg`, `ffprobe` and `ffplay` for video processing, metadata and audio. If any tool fails its startup check, follow the prompt or open **Settings → FFmpeg tools…**. Installation starts only on request.

| System | If the package manager is missing | Install FFmpeg |
| --- | --- | --- |
| macOS | Install [Homebrew](https://brew.sh/) or [MacPorts](https://www.macports.org/install.php), then click **Recheck**. | Click **Install with Homebrew**. With MacPorts, run [`sudo port install ffmpeg`](https://ports.macports.org/port/ffmpeg/) in Terminal and click **Recheck**. |
| Windows | [WinGet](https://learn.microsoft.com/en-us/windows/package-manager/winget/) requires Windows 10 version 1809 (build 17763) or later. Run `winver` if unsure. On older builds, [upgrade Windows](https://www.microsoft.com/software-download/windows11) first. Then install or update [Microsoft App Installer](https://apps.microsoft.com/detail/9nblggh4nns1) and click **Recheck**. | Click **Install with WinGet**. The ARM64 app requests native ARM64 tools. |
| Linux | Use your distribution’s package manager. | Install an FFmpeg package with all three tools and click **Recheck**. |

For manual setup, use **Copy command** when available and run it in Terminal or PowerShell. You can also choose a build from the [FFmpeg download page](https://ffmpeg.org/download.html). On macOS and Windows, the owner browser also offers optional scripts under **Check results and other setup options**. Click **Recheck** after installation.

If already installed, use **Choose ffmpeg…** to select `ffmpeg` (`ffmpeg.exe` on Windows) alongside `ffprobe` and `ffplay`. The app saves the validated location for all projects. The overrides `FOLDER_FFMPEG`, `FOLDER_FFPROBE` and `FOLDER_FFPLAY` take precedence.

If setup fails, choose **Update Homebrew & retry** or **Refresh WinGet source & retry** when offered. With MacPorts, run `sudo port selfupdate`, repeat the install command and click **Recheck**.

If the problem persists, review the error log, remove private details such as usernames and paths, then use **Copy error log** to share it with the developer. Nothing is sent automatically.

If the app reports unreadable settings, repair `~/.folder/media-tools.json` or check `FOLDER_MEDIA_TOOLS_CONFIG` before rechecking. The app preserves the file.

## Classify and find clips

### Tags and shortcuts

In **Tag Settings**, create dimensions such as Day or Location. **Category** and **Shot** are available initially. Add labels under each dimension. Choosing a child includes its parents. Each item can have one selected label per dimension, and you can leave dimensions empty.

- In **Preview**, show the panes you need. Click a label or press its shortcut. Repeat to clear it. A shared shortcut toggles matches in all visible dimensions. Focus advances to the next unfilled pane with labels. The selected file stays put.
- To record a shortcut, focus its field, press letters or digits with optional modifiers, then leave the field to save. Escape clears the binding. Browser users can disable character-only shortcuts for their tab in Preferences.
- Sibling names must be unique after trimming spaces and ignoring ASCII case. **Review and merge** combines old duplicates after confirmation. The earliest matching label keeps its settings.
- Use **Import tag preset** or **Export tag preset** for portable JSON rules and shortcuts. Import matches dimensions and label paths by name and retains existing assignments. A database import replaces tag data and display names. Back up the project first.

### Search the library

Type a path, display name or query. Press **Enter** or **Search** to apply it. When suggestions are open, Enter completes the current token. Press it again to search. Escape dismisses suggestions. In a browser, click a chip to edit its original text.

```text
type:video AND (tag:"Interview" OR tag:"Wide") duration:>=10s
"camera A" (resolution:1080p OR resolution:4k) fps:24..60
date:2026-01-01..2026-01-31 codec:h264 audio:yes NOT classified:no
```

| Filter | Meaning |
| --- | --- |
| `type:video`, `type:image` | Limit results to one media type. |
| `tag:"Wide"`, `classified:yes` | Find applied labels in any dimension. Classification specifically requires a Category assignment. |
| `duration:10..60`, `fps:>24` | Use seconds, `s`, `m` or `h` for time. Frame rates have no unit. Ranges include their endpoints unless marked with `>` or `<`. |
| `resolution:sd`, `720p`, `1080p`, `4k` | The shorter edge sets the tier, with boundaries at 720, 1080 and 2160 pixels. |
| `codec:hevc`, `audio:no` | Codec matches exactly, ignoring case. Unknown audio does not match `audio:no`. |
| `date:>=2026-01-01` | Use the same local date as generated names. |

Uppercase `NOT` takes precedence over `AND`, then `OR`. Adjacent conditions imply `AND`. Bare words form one substring. Quote literal operators, colons and parentheses. Missing metadata fails a positive condition, so a negated condition can include unknowns.

Library filters apply to the strip, navigation and Source Tape for everyone in the session. A failed search keeps the previous results. Reload shared filters if someone else changed them while you were typing. **Clear** resets the query.

### Video Map

Group videos by one or more dimensions. Reorder them, collapse a branch or choose **Hide unlabeled videos** to exclude clips without any assignments. Map searches use the same syntax and stay local to your window. Narrow the search or reduce grouping if you reach 2,048 nodes.

Drag a video to a branch to apply that path. An **Unassigned** level clears its dimension. Use the inspector to change a single label. Drag the background or use the direction buttons to pan. **Fit** frames visible nodes. **Reset view** also expands branches.

Opening the map pauses the shared preview. Select a clip there, return to **Preview** and press Play to resume. Switching tabs keeps your drafts and layout.

## Preview and export

**Clip** plays one video. **Source Tape** joins seekable videos with a known positive duration in the current filtered order. Seeking can cross clips and keeps the play or pause state. Playback stops at the end. In and Out always belong to one source.

- Click the current timecode for precise seeking. Preview starts muted. Use the speaker and volume controls on the host. Playback speed ranges from 0.25× to 4×. Click the speed value to reset it to 1×. These controls leave exported audio, timing and quality unchanged.
- The blue strip shows completed proxy chunks. The selected clip buffers while paused, even with autoplay off. **Prepare proxies when idle** starts other videos after the selected one finishes buffering and the computer is idle. The default delay is 15 seconds, adjustable from 5 to 3,600 seconds.
- Choose hardware or software decoding and encoding independently under **Video processing**. If playback fails, check the three FFmpeg tools and try software mode. On thumbnails, `…` means loading and `--:--` means duration unavailable.

To save an excerpt, mark two distinct points in a video of known duration. The app orders them automatically. Choose **Export selected range** or **Split video** and a new MP4 path. Both read the original and write H.264 with AAC when audio is present. Existing destinations are refused. Cancel in the status bar.

### Keyboard controls

Use Command on macOS and Ctrl on Windows or Linux. These shortcuts apply in Preview outside text fields and dialogs.

| Key | Action |
| --- | --- |
| Down / Enter | Next matching file |
| Up / Shift+Enter | Previous matching file |
| Space | Play or pause, including with timeline focus |
| Left / Right | Step by 1/24 second while paused. Hold to repeat. |
| Ctrl/Command+I / O | Mark In / Out |
| Ctrl/Command+R | Generate a display name |
| Ctrl/Command+D | **Immediately move the selected file to the system Trash** |

Plain I, O, R and D remain available for labels. macOS may request permission to control Finder for Trash.

## Display names and file moves

**Generate name** saves a display name in the project database. **Clear display name** removes it. The original filename and path stay unchanged. Bulk generation skips files without a Category.

```text
YYYYMMDD_category-path_original-stem.ext
YYYYMMDD_category-path_shot-path_original-stem.ext
```

Dates use capture time in the computer’s time zone, then file modification time, then a manual date. A timestamp without a usable time zone remains visible as recorded. If a manual date conflicts with a newer edit, **Reload** discards your draft.

**Organize media by category** moves files on disk. Review the proposed paths before confirming. Category and Shot determine subfolders. Name collisions get suffixes such as `_1`. Unclassified files stay in place. Cancel stops pending work and active copying. Completed moves and their metadata remain.

Keep full-content hash verification enabled for copies unless you deliberately accept size-only content checks. On Windows, the app can use an installed FastCopy or its built-in copy engine. It never installs FastCopy automatically.

## Share on a trusted network

On the host, open **LAN collaboration**, select a private IPv4 address and enable sharing. Send guests the invitation link. **Anyone with the link on that network can edit the selected item.** The link uses unencrypted HTTP. Disable sharing to revoke access. Changing projects also invalidates the invitation.

Guests use a browser. They share selection, playback, library filters and range marks, and can change the selected item’s labels and display name. The host handles decoding and audio. Guests receive preview images and relative paths. File operations, bulk edits, rules, host settings and shutdown remain with the host.

## Project data and recovery

| Location | Contents |
| --- | --- |
| `.dit-folder/project.lbug` | Labels, media identities, display names, dates and operation history |
| `.dit-folder/config.json` | Project playback, file view, copy and video preferences |
| `.dit-folder/backups/` | Migration and upgrade backups |
| `.dit-folder/proxies/` or `<custom-folder>/.folder-dit-proxies/` | Reusable previews with a best-effort 512 MiB limit per cache root |
| `~/.folder/` | Recent projects in `projects.tsv`, global preferences in `appearance.json` and saved tools in `media-tools.json` |

Back up original media and project metadata separately. Keep the whole `.dit-folder` directory with the project. When reopening, Folder DIT can reconnect an unambiguous move using file size and the first 1 MiB. Check duplicate or ambiguous matches manually. Legacy SQLite or TSV data is migrated through a checked copy. An existing graph is authoritative. If opening it fails, keep the files in place for recovery.

### Recover an earlier project database

Close the previous app before opening a project with this version. LadybugDB 0.23.1 can upgrade a database even if you make no edits. Folder DIT verifies a SHA-256 copy and checks the metadata in a separate upgraded copy before replacing the original. It keeps the old database under `.dit-folder/backups/project-before-upgrade-v49-*.lbug` for projects from 0.22.3. Leave room for both copies. The backup name includes the upgrade time in UTC.

- For pending recovery in the old format, keep the database and companion files together. Open and close the project in the previous app first. For backup failures, check free space and write access.
- If `project.lbug.upgrade/` remains after all instances quit, the app blocks reopening. Preserve the entire `.dit-folder` directory. Either `project.lbug` or `project.lbug.upgrade/exchange.lbug` may contain newer edits. Compare copies before choosing a version. Never delete the recovery folder to bypass this check.

To return to the previous app, use the backup made just before this project was upgraded.

1. Quit every instance. Move the current `project.lbug` (if present) and all `project.lbug.*` files and folders together to a safe folder outside the project.
2. **Copy** the pre-upgrade backup to `.dit-folder/project.lbug`. Keep the backup itself.
3. Reopen the project in the previous app and check the labels and dates. This restores metadata as of the backup. Later edits are absent and file moves stay in effect.

## Command line

The executable is `folder`. Replace the example path with your media directory.

```sh
folder desktop --project "/path/to/media"
folder browser --no-open --project "/path/to/media"
folder scan "/path/to/media"
folder init "/path/to/media"
folder projects
folder help
```

`scan` lists files without registering the folder. `init` registers and scans it. `projects` lists registered folders. Omit `--no-open` to launch the browser automatically. Linux and builds without default features use the browser by default.

## Build from source

For macOS, install the Xcode Command Line Tools, Rust 1.91 or later, Homebrew and nvm. From the repository root, run the following commands.

```sh
brew install cmake openssl@3 ffmpeg
export OPENSSL_ROOT_DIR="$(brew --prefix openssl@3)"
export CMAKE_PREFIX_PATH="$OPENSSL_ROOT_DIR"
nvm install
nvm use
npm ci
npm run dev
```

For a build without launching, use `npm run build`, then `npm start` or `npm start -- browser`. See the [development guide](https://github.com/HZHSTV/folder-dit/blob/main/docs/development.md) for Windows prerequisites, tests and packaging, and the [repository guide](https://github.com/HZHSTV/folder-dit/blob/main/AGENTS.md) for the code layout.
