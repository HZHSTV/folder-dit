# Folder DIT

[English](README.md) | [简体中文](README.zh-CN.md)

Folder DIT 是一个桌面应用，用于浏览本地照片和视频、添加标签，以及生成素材显示名称。React、TypeScript 和 Ant Design 界面在默认浏览器中打开。Rust 宿主通过本机回环地址提供界面，并通过子进程连接现有 Rust 控制器及媒体服务。原有 egui 界面和简单命令行界面仍然可用。浏览器界面支持简体中文和英文；原有 egui 界面和命令行输出仍为简体中文。

Cargo 包和可执行文件的名称均为 `folder`。

## 在 macOS 上构建和运行

准备以下环境：

- Rust 1.91 或更新版本及 Cargo。项目采用 Rust 2024 edition，声明 `rust-version = "1.91"`；Rust 1.91.0 是已在本地验证的基准版本。
- Node.js 22.12 或更新版本及 npm，用于构建浏览器界面；运行已构建的应用不需要 Node.js。
- Xcode Command Line Tools，包括编译内置 SQLite 依赖所需的 C 编译器。
- FFmpeg 工具：`ffprobe` 读取视频元数据，`ffmpeg` 生成预览和代理分段，`ffplay` 播放音频。
- 可使用浏览器和原生文件夹、文件选择对话框的桌面会话。

如需安装 Apple 编译工具，可运行 `xcode-select --install`。已安装 Homebrew 时，可通过 `brew install ffmpeg` 安装媒体工具；请确认 `ffmpeg`、`ffprobe` 和 `ffplay` 均位于 `PATH` 中。

在仓库根目录安装前端依赖并启动浏览器界面：

```sh
npm install
npm run dev
```

`npm run dev` 构建 TypeScript/React 界面和 Rust 可执行文件，然后自动在默认浏览器中打开界面。Rust 宿主提供编译后的本地文件；此命令不提供热更新，修改源码后请重新运行。初始界面等待选择项目文件夹，不会自动扫描目录。首次构建会下载依赖并编译内置 SQLite。使用 **文件 → 关闭应用**可停止本地宿主及媒体工作进程。从终端启动时，使用浏览器标签页期间请保持命令运行；也可在该终端按 Ctrl+C 停止应用。

只构建而不启动，然后打开已构建的浏览器界面：

```sh
npm run build
npm start
```

前端资源在构建时嵌入 Rust 可执行文件，因此已构建的可执行文件不需要源码目录或 Node.js。应用使用已安装的浏览器，不捆绑 Electron 或 Chromium。本地宿主和媒体处理均在这台电脑上运行，不使用云端后端。

Rust 可执行文件默认打开浏览器界面。仍可通过可选的 `native-gui` 功能启动原有 egui 界面：

```sh
cargo run --locked --features native-gui -- gui
```

构建优化后的可执行文件前，先构建前端：

```sh
npm run build:ui
cargo build --release --locked
./target/release/folder
```

SQLite 通过 `libsqlite3-sys` 的 `bundled` 功能链接，无需单独安装 SQLite 服务或命令行程序。源代码也包含 Windows 和 Linux 集成，但上述 macOS 命令不构成这两个平台的安装说明。

### 自动测试构建

[Desktop CI](.github/workflows/desktop.yml) 在推送到 `main`、来源不是本仓库 `develop` 分支的拉取请求及手动触发时运行。它先测试打包和签名保护逻辑，再使用 Node.js 22 安装锁定的前端依赖、检查 TypeScript、构建浏览器资源并测试前端桥接层，之后编译 Rust。在原生 macOS 15 ARM64 和 Windows Server 2025 x86_64 runner 上，Rust 1.91.0 运行锁定依赖的测试及 `cargo clippy --locked --all-targets --all-features -- -D warnings`。Rust 依赖及其编译产物按平台分别缓存。推送和拉取请求不构建 release 可执行文件。每个任务都安装并检查 `ffmpeg`、`ffprobe` 和 `ffplay`；缺少媒体工具时任务失败。跨平台验证应以实际工作流结果为准。从 `main` 手动触发时，还会用当前浏览器资源构建 release 可执行文件、运行内嵌宿主冒烟测试并打包可下载的构建。后续推送不会取消手动运行。Node.js 仅为构建工具，不随应用分发。

推送到 `develop` 时运行 [Develop Rust checks](.github/workflows/develop-rust.yml)：一个 Ubuntu 24.04 任务使用独立 Rust 缓存和经过验证的 FFmpeg 工具，执行锁定依赖的 Rust 测试及默认特性的 Clippy。不安装 Node.js，不构建浏览器资源、release 可执行文件或安装包，也不上传二进制。当前端、包文件、浏览器宿主或 IPC/模型桥接文件变化时，[Develop frontend checks](.github/workflows/develop-node.yml) 还会在单个 Ubuntu runner 上使用 npm 缓存执行 `npm ci`、`npm run build:ui` 和 `npm test`，不构建 Rust 可执行文件或可下载产物。来源为本仓库 `develop` 分支的拉取请求跳过 Desktop 构建任务，避免重复执行跨平台检查。

从 `main` 手动运行 **Desktop builds** 成功后，可从产物中下载已签名的 macOS 包 `folder-dit-macos-arm64-signed-notarized`、未签名的 macOS 包 `folder-dit-macos-arm64`，或 Windows 包 `folder-dit-windows-x86_64`。ZIP 包包含 macOS `.app` 或 Windows `.exe` 及运行说明，产物还附有独立的 SHA-256 校验文件。FFmpeg 仍需单独安装。保持默认 `sign_macos=false` 的手动运行生成未签名测试包；这些 macOS 应用未经公证。推送和拉取请求运行不生成安装包。

所有者可从 `main` 手动运行 **Desktop builds** 并设置 `sign_macos=true`，使用 [desktop.yml](.github/workflows/desktop.yml) 签名步骤列出的六个仓库 Secrets 完成 Developer ID 签名、Apple 公证和打包。公证使用 `APPLE_ID`、`APPLE_TEAM_ID` 和 `APPLE_APP_SPECIFIC_PASSWORD`；启用双重认证后，在 [Apple Account → Sign-In and Security → App-Specific Passwords](https://support.apple.com/en-us/102654) 生成专用密码。必须使用 App 专用密码，不能填入日常登录 Apple 账户的密码。不需要 `.p8`、API Key ID 或 Issuer ID，但仍需仓库 Secrets 和 Actions 权限。签名要求引用准确为 `refs/heads/main`，且事件为启用 `sign_macos=true` 的 `workflow_dispatch`；其他事件及引用不签名。签名运行成功后，`folder-dit-macos-arm64-signed-notarized` 产物包含 `folder-dit-macos-arm64-signed-notarized.zip` 及校验文件。Windows 仍不签名。所有路径均不会发布 GitHub release 或部署应用。确认签名和公证成功前，应检查实际签名工作流的运行结果，并验证下载后的应用。

### 依赖维护

[Dependabot](.github/dependabot.yml) 每周一按 America/New_York 时区的 09:00 检查 npm、Cargo（含传递依赖）及 GitHub Actions，并自动向默认分支提出依赖更新 PR。同一生态的次版本及补丁更新合并成组；主版本更新分别提出 PR。配置进入默认分支后生效。更新需要审核并通过 CI；未配置自动合并。

[Dependency audit](.github/workflows/dependency-audit.yml) 在每个 PR、推送到 `main`、手动运行及每周五 UTC 00:00 定时时执行 `npm audit`。RustSec 任务只在该每周定时触发时运行，安装固定版本的预编译 `cargo-audit` 0.22.2 二进制文件，审计完整的 Cargo 锁文件。两项审计都包含开发依赖；Cargo 锁文件还包含可选 Rust 依赖。已知漏洞会使对应任务失败；RustSec 提示性警告仍显示在结果中。工作流仅拥有仓库读取权限，只检查依赖元数据，不运行应用代码。Desktop CI 继续在 macOS 和 Windows 上对依赖更新 PR 运行测试及 Clippy。

## 使用桌面应用

1. 点击 **选择项目文件夹**。应用会注册该文件夹，并递归列出支持识别的图片和视频。如果项目尚未保存代理位置，请选择将代理保存在项目内或其他文件夹。以后可通过 **设置 → 代理位置** 修改选择。
2. 选择素材查看预览和可用元数据。视频默认自动播放。关闭 **设置 → 偏好设置 → 自动播放视频** 后，选择视频只显示静态预览；该设置按项目保存，并在下次启动时继续使用。点击预览或 **播放** 开始播放，拖动时间滑块跳转。元数据和预览由后台工作线程加载。
3. 打开 **项目 → 标签规则**，建立 **分类** 标签层级，以及独立的 **镜头类别** 标签层级。规则可以分配键盘快捷键。
4. 通过标签按钮或已分配的快捷键为选中素材添加标签。可按源文件名、路径或显示名称、已应用的标签，以及包含起止日期的 `YYYYMMDD` 日期范围搜索。
5. 使用 **生成名称 (R)** 为选中的已分类素材生成显示名称，或使用 **批量生成名称** 处理项目内所有已分类素材。批量操作会跳过未分类素材，且不限于当前搜索结果。这些操作将显示名称保存到 SQLite，不修改磁盘上的文件。

浏览器工作台在左上方显示紧凑的预览，右上方显示素材管理，下方横向铺开素材串。分类操作位于预览下方，右侧的额外元数据默认折叠。源路径与显示名称仍分开显示。顶部 **文件**、**项目**、**工作区** 和 **设置** 菜单集中放置项目操作、布局控件及不常修改的设置。

拖动分隔线可调整上下两组面板的宽度，或调整素材串上下各行的高度。通过 **工作区** 可选择 **均衡布局**、**预览优先** 或 **分类优先**，显示/隐藏各个面板，以及恢复默认布局。分隔线获得焦点后，可用方向键调整大小，按住 Shift 加大步长，Home/End 调到允许的尺寸边界。布局仅作用于当前浏览器页面，刷新后重置。窄窗口将可见面板纵向排列，不显示拖动分隔线。

通过 **设置 → 偏好设置 → 语言 / Language** 可选择 **跟随浏览器**、**简体中文** 或 **English**。默认跟随浏览器，按浏览器偏好顺序采用第一个支持的中文或英文；均不匹配时使用英语。选择全局保存，在项目间及重启后保留。原生对话框标题跟随浏览器最终采用的语言；操作系统控件及外部诊断保留原有语言。

通过 **设置 → 偏好设置 → 外观** 可选择 **跟随系统**、**浅色** 或 **深色**。默认采用 **跟随系统**，应用打开期间也会随浏览器或系统配色变化更新。外观属于个人偏好，在所有项目间共用，并在重启应用后保留。

素材面板默认使用 **目录树**，根据已导入素材的路径显示可展开的文件夹。切换到 **列表** 可查看平铺视图；该选择按项目保存。搜索时仅显示包含匹配素材的分支。在目录树中，上一项、下一项快捷键按树中的素材顺序导航，并展开所选文件的上级文件夹。

使用 **按分类整理媒体文件** 可先预览源路径和目标路径，再执行文件移动。已分类素材按分类层级、镜头类别层级逐层进入目录；未分类素材留在原位置。同名冲突会追加 `_1`、`_2` 等序号，不覆盖已有文件。整理会更新项目数据库中的素材记录和显示名称映射，然后重新扫描项目。如果执行前文件发生变化，需要重新检查计划。此操作会改变磁盘上的源文件位置。执行在后台工作线程中进行，可通过状态栏的 **取消整理** 停止待处理项和正在进行的复制；已完成的移动及其数据库记录会保留。清理完成前，项目切换和编辑暂时禁用。

在 Windows 上，移动需要复制文件数据时（例如跨卷移动），应用会自动使用已有的 [FastCopy](https://fastcopy.jp/) 安装。应用检查注册的安装路径、Program Files 和 Local AppData 下的常见位置，以及 `PATH` 中的绝对目录；自定义或便携安装可将 `FOLDER_FASTCOPY` 设置为 `FastCopy.exe` 的绝对路径。FastCopy 为可选工具，应用不会自动安装。未找到或无法启动时，使用内置复制。FastCopy 先复制到目标卷的临时目录，应用再以不覆盖方式发布完整文件，最后删除源文件。复制失败或超时会保留源文件并报告错误。整理预览中的 **复制后校验文件内容（哈希）** 默认开启，并按项目保存；它对两种复制方式都启用全文件校验，关闭后仍保留文件大小、写入刷新和不覆盖检查。同卷硬链接移动不复制文件数据。

视频缩略图（包括目录树中的素材）右下角显示时长：通常为 `MM:SS`，达到一小时后为 `H:MM:SS`。`…` 表示正在加载元数据，`--:--` 表示无法获取时长。图片缩略图不显示时长。

### 视频预览代理

播放使用可复用的 H.264 `.ts` 代理分段，每段最长两秒，帧率为 24 fps。选择硬件编码时，预览优先尝试可用的 H.264 硬件编码器（macOS 使用 VideoToolbox，Windows 尝试 NVENC、QSV 或 AMF），硬件繁忙、编码失败或进度停滞时自动回退到软件编码。编码设有超时限制，并始终支持取消。硬件编码目标为 500 kbps，软件回退使用 CRF 32；两者均设置 500 kbps 的 VBV 最大码率和 1 Mb 缓冲，以减小代理文件。短分段及容器开销可能使实际测得的平均码率高于该值。选中视频后立即在后台准备当前位置的分段，即使关闭自动播放也会提前准备。点击播放会复用正在进行的准备工作，不会重新开始编码。当前分段就绪后，会从播放头开始持续缓冲所选视频的剩余部分，暂停时也会继续，无需等到播放接近下一段时才开始。未缓存的位置仍可能需要等待 FFmpeg 处理，但准备工作会在点击播放之前开始，后续访问则复用已完成的分段。

跳转后从新位置重新安排后台准备；切换素材或更改预览分辨率会取消已经不需要的任务。当前播放和预览请求优先于所选视频的后台准备。代理只包含视频，音频由 `ffplay` 从原文件播放。代理分辨率随预览尺寸调整。源路径、文件大小、修改时间或代理分辨率发生变化时，不会复用与之不匹配的缓存分段。

**闲时准备代理** 默认开启，并按项目保存为 `proxy.idle_render`。应用保持打开时，当前桌面会话中连续 60 秒没有键盘或指针输入后，会在所选视频完成缓冲后，逐个为项目中的其他视频准备代理。用户输入或前台预览/播放工作会及时取消当前后台分段；已完成分段会保留，之后再次空闲时继续。缓存达到 512 MiB 预算后，其他视频的闲时准备会暂停，避免反复删除和重建素材库代理。此开关仅控制其他视频的闲时准备；所选视频始终自动向后缓冲。空闲判断依据输入空闲时间，不测量 CPU 负载或电源状态。

**视频处理** 中可分别为 **视频解码** 和 **视频编码** 选择 **软件** 或 **硬件优先**，按项目保存为 `video.decode` 和 `video.encode`。Windows 使用 D3D11VA 解码，并依次尝试 NVENC、QSV、AMF 编码；macOS 使用 VideoToolbox。硬件不可用、不支持源格式或繁忙时回退到软件。解码用于视频缩略图、源视频代理生成、静态预览、播放及范围导出；编码用于代理和范围导出。缓存播放和静态预览的硬件单帧读取超过五秒时会改用软件重试；软件单帧读取和解码进程退出等待也有时间限制。暂停时间不计入单帧超时。Windows 默认软件解码，macOS 默认硬件优先解码；两者默认硬件优先编码。切换方式会取消旧预览/缓冲任务并在原位置重新准备，暂停状态保持不变；不同设置使用独立缓存标识。导出期间需先完成或取消导出再切换。旧版 `proxy.hardware_decode` 仍可读取，显式 `video` 设置优先。

时间轴下方的蓝色线条表示已完成的代理范围，**已代理** 显示其总时长和百分比。只计入当前预览分辨率下的完整分段，不计入尚未完成、缺失或已被清理的分段。

代理在本机生成和播放，应用不会将代理上传到云服务。每个选定的缓存根目录以 512 MiB 为清理目标。清理会删除较旧且未使用的完整分段，保留正在使用和刚生成的分段，因此磁盘占用可能暂时超过该值。

### 导出视频范围

选择已读取时长的视频，跳转到开始位置，按 **I** 或点击 **标记入点 (I)**；再跳转到结束位置，按 **O** 或点击 **标记出点 (O)**。时间线铺满预览面板的可用宽度，并随面板调整；当前时间和总时长以紧凑样式单独成行显示。小巧的白色相向括号标记入点和出点，中间以中性色带表示范围，独立的红色播放头表示当前位置。必须同时标记两端，且均位于视频时长范围内。两端顺序颠倒时会自动交换：无论把出点设在已有入点之前，还是把入点设在已有出点之后，都会自动排序；两端相等时仍不能导出。**清除入点** 或 **清除出点** 可单独移除对应标记，**清除范围** 同时移除两端。标记和清除只改变范围选择，不修改媒体文件。

暂停时，可用 **左/右方向键** 每次后退/前进一帧 24 fps 预览（`1/24` 秒），微调播放位置后再标记边界。这是按预览时间步进，并非按源视频原生帧索引定位。长按方向键会连续步进，时间线获得焦点时也有效；到达视频开头或结尾时停止越界。播放中、编辑文本或打开对话框时，方向键不会触发跳转。

点击 **导出选中范围…** 或 **分割视频**，在另存为对话框中选择新的 MP4 目标文件。FFmpeg 从原始素材导出所选范围，视频采用 H.264，存在音频时使用 AAC。软件编码使用 CRF 18；硬件导出使用各编码器的画质参数（NVENC CQ 18、QSV global quality 18、AMF QP 18、VideoToolbox quality 70），画质和文件大小不与 CRF 18 等同。原视频保持不变，已有目标文件不会被覆盖。导出在后台进行，可通过状态栏取消。

### 显示名称

显示名称按以下规则生成：

```text
YYYYMMDD_category-path_original-stem.ext
YYYYMMDD_category-path_shot-path_original-stem.ext
```

标签层级之间用连字符连接。分类为必选，镜头类别为可选。新显示名称从未改变的源文件名中取得原始文件名主体；对于旧版本曾重命名的文件，如有保存的原始名称则继续使用。因此，重复生成不会反复叠加前缀。不同素材可以拥有相同的显示名称：每个名称都属于独立的素材记录，通过实际源文件的项目相对路径识别。

设置显示名称后，目录树和列表以它作为主标题，并单独显示源文件名或路径。详情面板分别显示 **磁盘文件** 和 **显示名称**；没有显示名称时显示 **未设置**。点击 **清除显示名称** 可恢复显示源文件名。搜索同时匹配源路径和显示名称。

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

以下命令扫描和注册项目，不打开浏览器界面：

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
| `browser` | 启动本地宿主并打开浏览器界面；不传参数时默认执行此模式 |
| `browser --no-open` | 启动本地宿主，不自动打开浏览器 |
| `browser [--no-open] --project <directory>` | 启动时打开指定的素材项目；可选的 `--no-open` 禁止自动打开浏览器 |
| `gui` | 使用 `--features native-gui` 编译后打开原有原生 egui 界面 |
| `ipc` | 运行浏览器宿主使用的本地 JSON Lines 后端；从 stdin 读取命令，向 stdout 写入协议事件 |

例如，`cargo run --locked -- browser --project "/path/to/media"` 会直接打开该项目。未传入项目参数时，界面等待选择项目。

`cargo run --locked -- ipc` 可直接启动后端进行协议诊断；它不会打开窗口，也不会监听网络端口。正常使用时由浏览器宿主自动管理此进程。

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

SQLite 还可能生成 WAL 和共享内存辅助文件。最近项目索引保存在 `~/.folder/projects.tsv`（主目录优先使用 `HOME`，其次使用 `USERPROFILE`）；它记录项目名称和路径，不保存正在使用的标签元数据。索引中的项目 ID 由项目路径生成。

全局外观及语言偏好单独保存在 `~/.folder/appearance.json`，例如 `{"version":1,"mode":"auto","language":"auto"}`。外观模式支持 `"auto"`、`"light"` 和 `"dark"`；`language` 接受 `"auto"`、`"zh-CN"` 和 `"en"`。旧版 version-1 文件缺少 `language` 时跟随浏览器。缺少设置时，两项均默认为 Auto；已有数据无效时会保留并报告错误。更改外观保留语言，更改语言也保留外观。外观不改变项目配置或数据库结构，正在使用的素材元数据仍保存在各项目内。

开发或冒烟测试需要隔离会话时，将 `FOLDER_PROJECT_REGISTRY` 和 `FOLDER_APPEARANCE_CONFIG` 分别设为两个临时文件的绝对路径。前者只更改最近项目索引的位置，后者只更改外观偏好文件的位置；正常使用无需设置。

首次打开旧项目时，应用会将主目录中的旧数据库或旧版 TSV 迁移到 `.dit-folder`。SQLite 迁移使用在线备份 API，包含已提交的 WAL 数据，校验快照后才发布升级后的数据库。恢复副本保存在 `.dit-folder/backups`。主目录中的旧数据库保持不变，仅供恢复；本地数据库一旦存在，便成为唯一有效数据库，应用不再读写旧数据库。本地元数据无效时会报告错误，不会静默替换。

项目根目录中的旧 `dit-config.json` 会先校验、备份，再迁移到 `.dit-folder/config.json`，不会覆盖已有的本地配置。已保存的相对路径或自定义代理位置保持不变。只有检查迁移结果成功后，才会删除旧配置。只读扫描可以读取旧设置，但不会迁移它们。

播放、素材视图和代理设置使用 `.dit-folder/config.json`。例如：

```json
{
  "version": 1,
  "autoplay": true,
  "file_view": "tree",
  "copy_verify_hash": true,
  "video": { "decode": "software", "encode": "hardware" },
  "proxy": {
    "directory": ".dit-folder/proxies",
    "idle_render": true,
    "hardware_decode": false
  }
}
```

`autoplay` 默认开启。`video.decode` 和 `video.encode` 接受 `"software"` 或 `"hardware"`，默认值见上文。可选的 `file_view` 接受 `"tree"` 或 `"list"`，省略时默认为 `"tree"`。代理相对路径从项目根目录解析，而不是从 `.dit-folder` 解析；绝对路径可将代理放到其他位置。选择项目内存储时使用 `<project>/.dit-folder/proxies`，选择自定义文件夹时使用 `<chosen-folder>/.folder-dit-proxies`。更改自动播放、素材视图、闲时准备、视频处理方式或代理位置后，设置会保存到此 JSON 文件。只有项目未保存代理位置时，才会显示位置选择提示。

扫描器会跳过 `.dit-folder`、旧版 `dit-config.json`、`.folder-dit-proxies` 目录、`.folder-dit-export-*.tmp.mp4` 和 `.folder-encoder-*` 临时文件及配置中的缓存位置，因此生成的元数据、代理分段和临时媒体文件不会被当作源素材列出。代理可以重新生成，数据库、配置和备份则不属于可随意清理的缓存。配置文件在保存或迁移项目设置时创建，编译程序本身不会创建项目配置。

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

启动时检查 `ffmpeg`、`ffprobe` 和 `ffplay`。若工具不可用，**FFmpeg 工具** 对话框提示选择 `ffmpeg` 可执行文件（同目录需有另两个工具），或下载安装脚本。验证成功的位置全局保存在 `~/.folder/media-tools.json`，格式为 `{"version":1,"directory":"绝对路径"}`；不会写入媒体项目。查找顺序为下方环境变量覆盖、已保存目录、`PATH`。无效的已有配置会报错并保留。

两个脚本均先验证已保存配置；目录中的三个工具可用时直接复用，支持离线重跑和 Windows `-DirectDownload`。已有无效配置会在安装前报错并保留。macOS 缺少 Python 3 时，若存在配置文件，脚本保留该文件并提示手动选择工具。

Windows 可运行 `powershell -ExecutionPolicy Bypass -File scripts/install-ffmpeg.ps1`。脚本先复用现有工具，再依次尝试已安装的 winget、Scoop、Chocolatey，最后通过 curl（无 curl 时使用 PowerShell）下载 FFmpeg 官网所链接的 Gyan 构建并校验 SHA-256。便携安装位于 `%LOCALAPPDATA%/FolderDIT/ffmpeg`，不修改系统 PATH；`-DirectDownload` 跳过包管理器，`-InstallRoot` 和 `-ConfigPath` 可用于隔离测试。

macOS 可运行 `bash scripts/install-ffmpeg.sh`。脚本先复用现有工具，优先使用已有 Homebrew，再尝试 MacPorts（可能要求管理员密码）；Intel Mac 可通过 curl 下载 FFmpeg 官网所链接的 Evermeet 构建（需要 Python 3）。其下载源没有原生 ARM 完整工具包，Apple Silicon 应使用包管理器或手动选择已有安装。安装后点击 **重新检测**；只有用户主动运行脚本才会安装，应用不会自动执行安装器。浏览器内的脚本下载来自本地内嵌资源。

隔离测试可将 `FOLDER_MEDIA_TOOLS_CONFIG` 设为临时配置文件的绝对路径。环境变量覆盖仍优先，可分别指定工具：

| 环境变量 | 默认可执行文件 | 用途 |
| --- | --- | --- |
| `FOLDER_FFPROBE` | `ffprobe` | 视频元数据 |
| `FOLDER_FFMPEG` | `ffmpeg` | 视频缩略图、静态预览、代理、播放画面和范围导出 |
| `FOLDER_FFPLAY` | `ffplay` | 播放音频 |

图片预览使用 Rust 的 `image` crate。能识别扩展名并不代表支持解码，例如 HEIC 文件可能出现在列表中但无法预览。浏览器界面使用系统字体；可选的 egui 界面会尝试加载已安装的中文字体，包括 macOS 上的 PingFang。缺少中文字体时，两套界面都可能显示方框。

## 开发

代码结构和开发约定见 [AGENTS.zh-CN.md](AGENTS.zh-CN.md)。

桌面应用保留 Rust 模型和控制器，提供两套视图实现。浏览器视图通过带类型定义的本地桥接层通信：

```mermaid
flowchart LR
    React[浏览器：React + TypeScript + Ant Design] <-->|经认证的回环 HTTP| Host[Rust 浏览器宿主]
    Host <-->|stdin/stdout 上的 JSON Lines| Rust[Rust 控制器 + 模型]
    Rust --> Services[SQLite + 媒体服务 + FFmpeg]
```

Rust 宿主通过回环地址提供静态资源，管理原生文件对话框和后端子进程，并打开默认浏览器。前端适配层暴露带类型定义的 `window.folder` API，从 URL 片段读取每次启动生成的令牌，并用它认证同源 API 请求。浏览器无法直接访问 Node.js、文件系统或 shell。应用状态和预览图像通过协议事件返回，项目数据和媒体处理仍由 Rust 负责。宿主仅在本机运行，不依赖云服务。

源码职责如下：

| 层 | 源码 | 职责 |
| --- | --- | --- |
| 模型 | `src/model.rs` | 应用状态及领域查询，不依赖 egui |
| 控制器 | `src/controller/` | 应用操作、工作线程生命周期、播放协调、持久化及明确的文件修改 |
| 浏览器视图 | `desktop/renderer/` | React 组件、Ant Design 控件、预览渲染及输入适配 |
| 浏览器宿主 | `src/browser.rs`、`src/browser/`、`build.rs` | 内嵌资源、经认证的回环 API、原生对话框、浏览器启动及后端生命周期 |
| 类型桥接层 | `desktop/shared/protocol.ts` | 命令、状态快照、图像事件及浏览器 API 协议 |
| Rust IPC 适配层 | `src/ipc.rs`、`src/ipc/` | 经验证的命令分发、控制器更新、状态/图像事件及传输清理 |
| 原有视图 | `src/view/` | egui 面板、对话框、纹理、时间轴渲染及输入适配 |
| 媒体服务 | `src/services/` | 独立于 GUI 的 RGBA 解码及播放子进程 |

用户更改应用状态或保存的数据时，两套视图都调用控制器操作。浏览器桥接层将命令传给 Rust 控制器，不在 JavaScript 中重新实现 SQLite、代理编码、播放或导出规则。控制器负责取消任务及退出清理，其中 `navigation.rs` 处理选择、导航及快捷键操作。原有视图在 `toolbar.rs`、`sidebar.rs` 和 `preview.rs` 中渲染面板；`textures.rs` 将解码图像传入 GPU 纹理。`src/presentation.rs` 提供独立于 GUI 的重绘回调；`src/main.rs` 负责启动组装，`src/cli.rs` 负责命令行分发。现有领域及存储模块保留原有公开库 API。

常用检查命令：

```sh
npm run typecheck
npm test
cargo test --locked
cargo fmt --all -- --check
```

运行 `npm run build` 后，可执行 `python3 scripts/browser_smoke.py`，使用临时最近项目索引验证已编译的浏览器宿主，不打开素材项目。使用 `--binary target/release/folder` 可检查 release 可执行文件；Windows 上使用 `python` 及 `.exe` 路径。该测试验证 HTTP/IPC 集成和内嵌资源，不打开原生对话框。

应用回归测试位于 `src/tests/`；库测试使用内联模块，以及 `src/tagging_schema_tests.rs` 等独立文件。媒体测试通过 FFmpeg 生成临时视频，以验证代理生成、播放和范围导出。在 FFmpeg 无法启动时提前返回的测试，不能证明该环境中的对应媒体功能可用。修改桌面流程后，应在实际运行且受改动影响的界面中检查选择素材、时长标记、跳转、播放控制、范围导出、显示名称和设置保存。前端类型检查和 IPC 测试不能替代可见浏览器验证或实际分发包检查。行为变化时，请同步维护英文与简体中文 README 和仓库指南。

尚未完成的功能：短素材警告设置可以保存，但目前不会据此显示警告。
