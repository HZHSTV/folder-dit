# Folder DIT

[English](README.md) | [简体中文](README.zh-CN.md)

Folder DIT 是一个 Rust 桌面应用，用于浏览本地照片和视频、添加标签，以及生成素材显示名称。它还提供一个简单的命令行界面，用于扫描和注册项目文件夹。目前，应用界面和命令行输出均为简体中文。

Cargo 包和可执行文件的名称均为 `folder`。

## 在 macOS 上构建和运行

准备以下环境：

- 当前稳定版 Rust 工具链及 Cargo。项目采用 Rust 2024 edition，尚未声明最低支持的 Rust 版本。
- Xcode Command Line Tools，包括编译内置 SQLite 依赖所需的 C 编译器。
- FFmpeg 工具：`ffprobe` 读取视频元数据，`ffmpeg` 生成预览和代理分段，`ffplay` 播放音频。
- 可显示原生窗口和文件夹、文件选择对话框的桌面会话。

如需安装 Apple 编译工具，可运行 `xcode-select --install`。已安装 Homebrew 时，可通过 `brew install ffmpeg` 安装媒体工具；请确认 `ffmpeg`、`ffprobe` 和 `ffplay` 均位于 `PATH` 中。

在仓库根目录运行：

```sh
cargo build --locked
cargo run --locked
```

不传入参数时会打开 **Folder DIT** 窗口。初始界面等待选择项目文件夹，不会自动扫描目录。首次构建会下载 Cargo 依赖并编译内置 SQLite。

构建优化后的可执行文件：

```sh
cargo build --release --locked
./target/release/folder
```

SQLite 通过 `libsqlite3-sys` 的 `bundled` 功能链接，无需单独安装 SQLite 服务或命令行程序。源代码也包含 Linux 集成；这里不提供 Linux 环境配置说明。

### 在 Windows 上构建

在 Windows x64 桌面环境中安装 Rust stable（MSVC 工具链）、Visual Studio Build Tools 的“使用 C++ 的桌面开发”（包含 Windows SDK），并将 FFmpeg、ffprobe、ffplay 加入 `PATH`。在仓库根目录的 PowerShell 中运行：

```powershell
cargo test --locked
cargo build --release --locked
.\target\release\folder.exe
```

Windows 构建通过 `winresource` 将 ICO 嵌入 `.exe`。本次界面改版仅在 macOS 本机验证，Windows 构建和运行仍待实际验证。

### 图标资源与重新生成

`assets/app-icon.svg` 是可编辑主稿；同源的 `app-icon.png` 用于运行窗口，`app-icon.icns` 用于 macOS 应用包，`app-icon.ico` 用于 Windows 可执行文件。普通 Cargo 构建直接使用这些已提交资源，无需 Node.js 或图像处理工具。macOS 打包脚本会把 ICNS 复制到 `Contents/Resources` 并设置 `CFBundleIconFile`；直接运行裸二进制不能代替 Finder/Dock 的应用包图标验证。

仅在修改 SVG 后，安装 Node.js 和设计工具 Sharp 并重新生成资源：

```sh
npm install --prefix /tmp/folder-dit-icon-tools --no-package-lock --no-save sharp
NODE_PATH=/tmp/folder-dit-icon-tools/node_modules node scripts/generate-icons.cjs
```

此命令更新 PNG、ICNS 和包含 16–256 像素尺寸的 ICO，不生成安装包。Windows 可先在临时工具目录安装 Sharp，再通过 PowerShell 的 `$env:NODE_PATH` 指向该目录的 `node_modules` 后运行相同脚本。

### 自动测试构建

[Desktop CI](.github/workflows/desktop.yml) 在推送、拉取请求及手动触发时运行。它在原生 macOS 15 ARM64 和 Windows Server 2025 x86_64 runner 上使用 Rust 1.91.0，在 macOS 检查格式，在两个平台运行锁定依赖的测试和 release 构建。每个任务都安装并检查 `ffmpeg`、`ffprobe` 和 `ffplay`；缺少媒体工具时任务失败。

GitHub Actions 运行成功后，可从产物中下载 `folder-dit-macos-arm64` 或 `folder-dit-windows-x86_64`。ZIP 包包含 macOS `.app` 或 Windows `.exe` 及运行说明，产物还附有独立的 SHA-256 校验文件。FFmpeg 仍需单独安装。普通推送/PR 构建，以及保持默认 `sign_macos=false` 的手动运行，均生成未签名测试包；其中 macOS 应用未经公证。

所有者配置 [desktop.yml](.github/workflows/desktop.yml) 签名步骤列出的六个仓库 Secrets 后，可从 `main` 手动运行 **Desktop builds** 并设置 `sign_macos=true`，使用 Developer ID 签名和 Apple 公证。公证使用 `APPLE_ID`、`APPLE_TEAM_ID` 和 `APPLE_APP_SPECIFIC_PASSWORD`；启用双重认证后，在 [Apple Account → Sign-In and Security → App-Specific Passwords](https://support.apple.com/en-us/102654) 生成专用密码。必须使用 App 专用密码，不能填入日常登录 Apple 账户的密码。不需要 `.p8`、API Key ID 或 Issuer ID，但仍需仓库 Secrets 和 Actions 权限。签名仅允许在 `refs/heads/main` 上手动触发。签名运行成功后，`folder-dit-macos-arm64-signed-notarized` 产物包含 `folder-dit-macos-arm64-signed-notarized.zip` 及校验文件。Windows 仍不签名。所有路径均不会发布 GitHub release 或部署应用。确认签名和公证成功前，应检查实际签名工作流的运行结果，并验证下载后的应用。

## 使用桌面应用

界面保留原版左右布局：顶部工具栏、左侧素材列表与筛选、右侧依次排列预览、素材信息和分类／镜头标记。默认窗口 1180×760，最小 860×560；右侧内容可滚动。外观跟随系统，采用 `#f5f5f7` 浅色表面、深色中性灰和 Apple Blue 交互强调色。

按钮在按下时立即反馈，并以无回弹弹簧缩放至约 97%；释放后从当前位置平滑恢复，不改变点击区域或锁定输入。工具栏的 **减少动态效果** 关闭缩放与过渡，保留即时颜色反馈；该选项仅影响本次窗口。图标使用半透明磨砂文件夹、漫射模糊和玻璃镜头边缘。

1. 点击 **选择项目文件夹**。应用会注册该文件夹，并递归列出支持识别的图片和视频。如果项目尚未保存代理位置，请选择将代理保存在项目内或其他文件夹。以后可点击工具栏中的 **代理位置** 修改选择。
2. 选择素材查看预览和可用元数据。视频默认自动播放。关闭 **自动播放视频** 后，选择视频只显示静态预览；该设置按项目保存，并在下次启动时继续使用。点击预览或 **播放** 开始播放，拖动时间滑块跳转。元数据和预览由后台工作线程加载。
3. 打开 **标签规则**，建立 **分类** 标签层级，以及独立的 **镜头类别** 标签层级。规则可以分配键盘快捷键。
4. 通过标签按钮或已分配的快捷键为选中素材添加标签。可按源文件名、路径或显示名称、已应用的标签，以及包含起止日期的 `YYYYMMDD` 日期范围搜索。
5. 使用 **生成名称 (R)** 为选中的已分类素材生成显示名称，或使用 **批量生成名称** 处理项目内所有已分类素材。批量操作会跳过未分类素材，且不限于当前搜索结果。这些操作将显示名称保存到 SQLite，不修改磁盘上的文件。

素材面板默认使用 **目录树**，根据已导入素材的路径显示可展开的文件夹。切换到 **列表** 可查看平铺视图；该选择按项目保存。搜索时仅显示包含匹配素材的分支。在目录树中，上一项、下一项快捷键按树中的素材顺序导航，并展开所选文件的上级文件夹。

视频缩略图（包括目录树中的素材）右下角显示时长：通常为 `MM:SS`，达到一小时后为 `H:MM:SS`。`…` 表示正在加载元数据，`--:--` 表示无法获取时长。图片缩略图不显示时长。

### 视频预览代理

播放使用可复用的 H.264 `.ts` 代理分段，每段最长两秒，帧率为 24 fps。预览优先尝试可用的 H.264 硬件编码器（macOS 使用 VideoToolbox，Windows 尝试 NVENC、QSV 或 AMF），硬件繁忙、编码失败或进度停滞时自动回退到软件编码。编码设有超时限制，并始终支持取消。硬件编码目标为 500 kbps，软件回退使用 CRF 32；两者均设置 500 kbps 的 VBV 最大码率和 1 Mb 缓冲，以减小代理文件。短分段及容器开销可能使实际测得的平均码率高于该值。选中视频后立即在后台准备当前位置的分段，即使关闭自动播放也会提前准备。点击播放会复用正在进行的准备工作，不会重新开始编码。当前分段就绪后，会从播放头开始持续缓冲所选视频的剩余部分，暂停时也会继续，无需等到播放接近下一段时才开始。未缓存的位置仍可能需要等待 FFmpeg 处理，但准备工作会在点击播放之前开始，后续访问则复用已完成的分段。

跳转后从新位置重新安排后台准备；切换素材或更改预览分辨率会取消已经不需要的任务。当前播放和预览请求优先于所选视频的后台准备。代理只包含视频，音频由 `ffplay` 从原文件播放。代理分辨率随预览尺寸调整。源路径、文件大小、修改时间或代理分辨率发生变化时，不会复用与之不匹配的缓存分段。

**闲时准备代理** 默认开启，并按项目保存为 `proxy.idle_render`。应用保持打开时，当前桌面会话中连续 60 秒没有键盘或指针输入后，会在所选视频完成缓冲后，逐个为项目中的其他视频准备代理。用户输入或前台预览/播放工作会及时取消当前后台分段；已完成分段会保留，之后再次空闲时继续。缓存达到 512 MiB 预算后，其他视频的闲时准备会暂停，避免反复删除和重建素材库代理。此开关仅控制其他视频的闲时准备；所选视频始终自动向后缓冲。空闲判断依据输入空闲时间，不测量 CPU 负载或电源状态。

时间轴下方的蓝色线条表示已完成的代理范围，**已代理** 显示其总时长和百分比。只计入当前预览分辨率下的完整分段，不计入尚未完成、缺失或已被清理的分段。

代理在本机生成和播放，应用不会将代理上传到云服务。每个选定的缓存根目录以 512 MiB 为清理目标。清理会删除较旧且未使用的完整分段，保留正在使用和刚生成的分段，因此磁盘占用可能暂时超过该值。

### 导出视频范围

选择已读取时长的视频，跳转到开始位置，按 **I** 或点击 **标记入点 (I)**；再跳转到结束位置，按 **O** 或点击 **标记出点 (O)**。时间线铺满预览面板的可用宽度，并随面板调整；当前时间和总时长以紧凑样式单独成行显示。小巧的白色相向括号标记入点和出点，中间以中性色带表示范围，独立的红色播放头表示当前位置。必须同时标记两端，且均位于视频时长范围内。两端顺序颠倒时会自动交换：无论把出点设在已有入点之前，还是把入点设在已有出点之后，都会自动排序；两端相等时仍不能导出。**清除入点** 或 **清除出点** 可单独移除对应标记，**清除范围** 同时移除两端。标记和清除只改变范围选择，不修改媒体文件。

暂停时，可用 **左/右方向键** 每次后退/前进一帧 24 fps 预览（`1/24` 秒），微调播放位置后再标记边界。这是按预览时间步进，并非按源视频原生帧索引定位。长按方向键会连续步进，时间线获得焦点时也有效；到达视频开头或结尾时停止越界。播放中、编辑文本或打开对话框时，方向键不会触发跳转。

点击 **导出选中范围…** 或 **分割视频**，在另存为对话框中选择新的 MP4 目标文件。FFmpeg 从原始素材导出所选范围，视频采用 H.264、CRF 18，存在音频时使用 AAC。原视频保持不变，已有目标文件不会被覆盖。导出在后台进行，可通过状态栏取消。

### 显示名称

显示名称按以下规则生成：

```text
YYYYMMDD_category-path_original-stem.ext
YYYYMMDD_category-path_shot-path_original-stem.ext
```

标签层级之间用连字符连接。分类为必选，镜头类别为可选。新显示名称从未改变的源文件名中取得原始文件名主体；对于旧版本曾重命名的文件，如有保存的原始名称则继续使用。因此，重复生成不会反复叠加前缀。不同素材可以拥有相同的显示名称：每个名称都属于独立的素材记录，通过实际源文件的项目相对路径识别。

设置显示名称后，目录树和列表以它作为主标题，并在 **源文件** 一栏单独显示源文件名或路径。详情面板分别显示 **磁盘文件** 和 **显示名称**；没有显示名称时显示 **未设置**。点击 **清除显示名称** 可恢复显示源文件名。搜索同时匹配源路径和显示名称。

生成或清除显示名称只更新 SQLite 中的映射，不会重命名或移动原文件。文件夹层级、播放、代理和标签关联仍以实际源路径为准。批量生成会在同一个数据库事务中保存所有显示名称变更。

日期优先使用视频中解析出的拍摄时间，其次使用文件修改时间，最后使用保存的手动日期。拍摄时间按笔记本当前的系统时区显示，包含该时间点的 UTC 偏移，并采用相应的夏令时规则。缺少有效来源时区的时间戳会保留原始值并明确标注，不会假定它属于某个时区。生成名称和日期筛选使用相同的本地日期。只有无法自动获取日期时才显示手动日期输入框。

### 键盘操作

| 按键 | 操作 |
| --- | --- |
| Down 或 Enter | 按当前视图顺序选择下一个匹配素材 |
| Up 或 Shift+Enter | 按当前视图顺序选择上一个匹配素材 |
| 空格 | 切换所选视频的播放/暂停，时间线获得焦点时也有效 |
| 左 / 右方向键 | 暂停时后退 / 前进一帧 24 fps 预览（`1/24` 秒）；长按连续步进 |
| R | 为选中的已分类素材生成显示名称 |
| D | 将选中素材移入系统回收站 |
| I / O | 在当前播放位置标记所选视频的入点 / 出点 |
| 配置的标签快捷键 | 为选中素材应用对应标签 |

空格每次按下只切换一次；长按产生的重复事件、修饰键组合、文本输入及打开的对话框中均不触发播放切换。编辑文本或标签规则时会暂停响应这些快捷键。单独的 `R` 和 `D` 为保留按键。标签编辑器也禁止新增 `I`/`O` 绑定；已有绑定会保留，但选中视频时优先处理入点、出点操作。**D** 和 **移入回收站** 按钮会立即执行，应用不会再弹出自己的确认对话框。在 macOS 上，回收站操作通过 `osascript` 调用 Finder，可能触发系统自动化权限提示。

## 命令行界面

传入参数会进入命令行模式，而不是打开桌面窗口：

```sh
cargo run --locked -- help
cargo run --locked -- scan "/path/to/media"
cargo run --locked -- init "/path/to/media"
cargo run --locked -- projects
```

| 命令 | 行为 |
| --- | --- |
| `help` | 输出使用说明 |
| `scan <directory>` | 递归扫描已有目录并输出结果，不注册项目 |
| `init <directory>` | 注册已有目录并扫描，不创建新的素材目录 |
| `projects` | 列出已注册项目的 ID、名称和路径 |

命令行扫描默认包含未知文件类型，并通过 `ffprobe` 分析视频。图形界面扫描会省略未知类型，先列出素材，再分析视频。

诊断单个文件的元数据时，请明确传入路径：

```sh
cargo run --locked --example probe_check -- "/path/to/video.mp4"
```

## 本地数据与媒体工具

每个素材项目将正在使用的数据库、设置、默认代理和迁移备份集中保存在：

```text
<project>/.dit-folder/
  config.json
  project.sqlite3
  proxies/
  backups/
```

SQLite 还可能生成 WAL 和共享内存辅助文件。只有最近项目索引仍保存在 `~/.folder/projects.tsv`（主目录优先使用 `HOME`，其次使用 `USERPROFILE`）；它记录项目名称和路径，不保存正在使用的标签元数据。索引中的项目 ID 由项目路径生成。

首次打开旧项目时，应用会将主目录中的旧数据库或旧版 TSV 迁移到 `.dit-folder`。SQLite 迁移使用在线备份 API，包含已提交的 WAL 数据，校验快照后才发布升级后的数据库。恢复副本保存在 `.dit-folder/backups`。主目录中的旧数据库保持不变，仅供恢复；本地数据库一旦存在，便成为唯一有效数据库，应用不再读写旧数据库。本地元数据无效时会报告错误，不会静默替换。

项目根目录中的旧 `dit-config.json` 会先校验、备份，再迁移到 `.dit-folder/config.json`，不会覆盖已有的本地配置。已保存的相对路径或自定义代理位置保持不变。只有检查迁移结果成功后，才会删除旧配置。只读扫描可以读取旧设置，但不会迁移它们。

播放、素材视图和代理设置使用 `.dit-folder/config.json`。例如：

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

`autoplay` 默认开启。可选的 `file_view` 接受 `"tree"` 或 `"list"`，省略时默认为 `"tree"`。代理相对路径从项目根目录解析，而不是从 `.dit-folder` 解析；绝对路径可将代理放到其他位置。选择项目内存储时使用 `<project>/.dit-folder/proxies`，选择自定义文件夹时使用 `<chosen-folder>/.folder-dit-proxies`。更改自动播放、素材视图、闲时准备或代理位置后，设置会保存到此 JSON 文件。只有项目未保存代理位置时，才会显示位置选择提示。

扫描器会跳过 `.dit-folder`、旧版 `dit-config.json`、`.folder-dit-proxies` 目录及配置中的缓存位置，因此生成的元数据和代理分段不会被当作源素材列出。代理可以重新生成，数据库、配置和备份则不属于可随意清理的缓存。配置文件在保存或迁移项目设置时创建，编译程序本身不会创建项目配置。

**导出 SQLite** 会导出当前标签数据和显示名称映射。**导入 SQLite** 会用导入的数据替换当前项目的标签数据和映射，不会合并记录、导入媒体文件或重命名源文件。

### 数据库关系

数据库结构以 [src/tagging_schema.sql](src/tagging_schema.sql) 为准，SQLite `user_version = 2`。结构采用第三范式：源路径和可选指纹属于 `media`；标签树归属仅保存在根节点上，子节点通过父关系推导；每个标签关联只存储选中的终点，加载时重建其祖先路径。选中的终点本身可以包含子节点。参与哈希的字节数按 `min(文件大小, 1 MiB)` 推导，不重复存储。

素材身份、可选元数据及历史：

```mermaid
erDiagram
    media ||--o| media_labels : media_id
    media ||--o| media_origins : media_id
    media ||--o| manual_dates : media_id
    media |o--o{ directory_operations : media_id
```

标签层级及根节点归属；子节点所属树通过关系推导：

```mermaid
erDiagram
    tag_trees ||--o{ tag_tree_roots : tree_code
    tag_rules ||--o| tag_tree_roots : tag_id
    tag_rules |o--o{ tag_rules : parent_id
```

关联仅保存所选终点，该终点本身可以包含子节点：

```mermaid
erDiagram
    media ||--o{ media_tag_assignments : media_id
    tag_rules ||--o{ media_tag_assignments : tag_id
```

| 表 | 保存的事实与关系 |
| --- | --- |
| `media` | 稳定的 `id`、唯一项目相对源路径、可选的源文件大小及首段 SHA-256 |
| `tag_trees` / `tag_tree_roots` | 分类（`C`）和镜头（`S`）树；根节点关联标签规则及所属树 |
| `tag_rules` | 标签属性及可选父规则；子节点所属树通过关系推导 |
| `media_tag_assignments` | 每个所选终点对应素材/规则外键对；不重复存储树、位置或祖先列表 |
| `media_labels` / `media_origins` / `manual_dates` | 可选显示名称、旧版原始文件名主体及手动日期，均以素材 ID 为键 |
| `directory_operations` | 可选素材引用，以及历史旧/新路径、状态、错误和时间戳 |

写入时启用外键，结构迁移和保存使用经过校验的事务。应用还会拒绝标签循环、无效根节点，以及同一素材在同一标签树中选择多个终点。历史 `old_path` 和 `new_path` 有意保存为快照，而不是外键：移除素材记录后，可选的 `media_id` 变为空值，历史路径仍然保留。只读导入支持旧版数据库，不修改来源；不支持的未来版本会被拒绝。

为识别项目内移动的文件，应用对**原始素材的前 1 MiB**（不足时使用全部内容）计算 SHA-256，并保存完整文件大小。只有一个消失的路径与一个新发现路径唯一匹配时，才会保留相同素材身份和元数据。这是轻量指纹，并非完整文件内容哈希。有歧义的副本不会自动关联；哈希读取失败时保留原有身份，不清空元数据。

### 媒体可执行文件

媒体工具默认通过 `PATH` 查找。必要时可分别使用以下环境变量指定可执行文件：

| 环境变量 | 默认可执行文件 | 用途 |
| --- | --- | --- |
| `FOLDER_FFPROBE` | `ffprobe` | 视频元数据 |
| `FOLDER_FFMPEG` | `ffmpeg` | 视频缩略图、静态预览、代理、播放画面和范围导出 |
| `FOLDER_FFPLAY` | `ffplay` | 播放音频 |

图片预览使用 Rust 的 `image` crate。能识别扩展名并不代表支持解码，例如 HEIC 文件可能出现在列表中但无法预览。应用会尝试加载已安装的中文字体，包括 macOS 上的 PingFang；缺少字体时，界面中的中文可能显示为方框。

## 开发

代码结构和开发约定见 [AGENTS.zh-CN.md](AGENTS.zh-CN.md)。

常用检查命令：

```sh
cargo test --locked
cargo fmt --all -- --check
```

单元测试使用内联模块，以及 `src/label_tests.rs`、`src/tagging_schema_tests.rs` 等独立文件。媒体测试通过 FFmpeg 生成临时视频，以验证代理生成、播放和范围导出。在 FFmpeg 无法启动时提前返回的测试，不能证明该环境中的对应媒体功能可用。修改桌面流程后，应在实际运行的应用中检查选择素材、时长标记、跳转、播放控制、范围导出、显示名称和设置保存。行为变化时，请同步维护英文与简体中文 README 和仓库指南。

尚未完成的功能：源代码中已有目录整理的计划和执行逻辑，但主界面没有入口；短素材警告设置可以保存，但目前不会据此显示警告。
