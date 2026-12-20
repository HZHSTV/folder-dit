# Folder DIT

[English](README.md) | [简体中文](README.zh-CN.md)

浏览本地照片和视频、给素材打标签、导出选中的片段。Folder DIT 在 macOS 和 Windows 上默认打开原生窗口，也可以使用浏览器，或在可信的局域网内协作。原始素材和项目数据库都保存在主机上。

[开始使用](#打开项目) · [搜索](#搜索素材) · [快捷键](#键盘操作) · [恢复备份](#恢复旧版项目数据库) · [源码构建](#从源码构建)

> **正在从 LadybugDB 0.22.3 升级？** 请先退出旧版应用。打开项目就可能改变数据库格式。切换版本前请先阅读[备份与恢复步骤](#恢复旧版项目数据库)。

## 打开项目

1. 进入 [Desktop builds](https://github.com/HZHSTV/folder-dit/actions/workflows/desktop.yml)，选择一次成功的 `main` 分支推送构建，下载适用于本机的产物。Arm 版 Windows 11 选择 `folder-dit-windows-arm64`，使用 Intel 或 AMD 处理器的 Windows 电脑选择 `folder-dit-windows-x86_64`。
2. 解压下载文件，再解压其中的 ZIP。请保留随应用提供的库文件。Apple 芯片的 Mac 打开 **Folder DIT.app**（已签名并公证），Windows 打开 **folder.exe**（未签名）。
3. **欢迎使用 Folder DIT** 指南会介绍工作区并检查 [FFmpeg 视频工具](#设置-ffmpeg)。可点击**跳过**继续使用。应用会在各项目、原生窗口和主机浏览器间记住你的选择。通过**设置 → 入门指南…**可重新打开指南。
4. 选择项目文件夹和代理位置。Folder DIT 会递归扫描可识别的素材，原文件保留在原处。列出的文件仍可能因缺少解码支持而无法预览。切换**目录树**和**列表**可改变浏览顺序。
5. 在**预览**页选择素材。拖动分隔条或通过**工作区**菜单切换布局。在**设置 → 偏好设置**中选择语言、外观和自动播放选项。macOS 原生窗口的菜单位于系统菜单栏。

选择**文件 → 打开浏览器界面**可加入同一会话。关闭附属浏览器标签页后，原生会话继续运行。退出原生应用会结束会话。网页资源已内嵌，运行打包好的应用无需 Node.js 或独立数据库服务器。

### 设置 FFmpeg

仅主机需要安装 `ffmpeg`、`ffprobe` 和 `ffplay`，分别用于视频处理、读取元数据和播放声音。启动时若有工具未通过检查，可按提示操作或打开**设置 → FFmpeg 工具…**。只有你主动操作后，应用才会开始安装。

| 系统 | 缺少包管理器时 | 安装 FFmpeg |
| --- | --- | --- |
| macOS | 安装 [Homebrew](https://brew.sh/) 或 [MacPorts](https://www.macports.org/install.php)，再点击**重新检测**。 | 点击**使用 Homebrew 安装**。使用 MacPorts 时，在“终端”运行 [`sudo port install ffmpeg`](https://ports.macports.org/port/ffmpeg/)，再点击**重新检测**。 |
| Windows | [WinGet](https://learn.microsoft.com/zh-cn/windows/package-manager/winget/) 需要 Windows 10 1809（内部版本 17763）或更高版本。可运行 `winver` 查看版本。若版本过旧，请先[升级 Windows](https://www.microsoft.com/software-download/windows11)。然后安装或更新 [Microsoft 应用安装程序](https://apps.microsoft.com/detail/9nblggh4nns1)，再点击**重新检测**。 | 点击**使用 WinGet 安装**。ARM64 版应用会请求原生 ARM64 工具。 |
| Linux | 使用发行版的软件包管理器。 | 安装包含上述三个工具的 FFmpeg 软件包，再点击**重新检测**。 |

若显示**复制命令**，可点击后在“终端”或 PowerShell 中手动运行。也可从 [FFmpeg 官方下载页](https://ffmpeg.org/download.html) 选择合适的版本。macOS 和 Windows 的主机浏览器还可在**查看检测结果和其他安装方式**下下载可选脚本。安装后点击**重新检测**。

若已安装，请点击**选择 ffmpeg…**，选择与 `ffprobe` 和 `ffplay` 位于同一目录的 `ffmpeg`（Windows 下为 `ffmpeg.exe`）。验证通过的位置可供所有项目使用。环境变量 `FOLDER_FFMPEG`、`FOLDER_FFPROBE` 和 `FOLDER_FFPLAY` 指定的路径优先。

如果安装失败，可按提示点击**更新 Homebrew 并重试**或**刷新 WinGet 源并重试**。使用 MacPorts 时，先运行 `sudo port selfupdate`，再执行安装命令并点击**重新检测**。

若问题仍未解决，请检查错误日志，删除用户名、路径等隐私信息，再点击**复制错误日志**，将日志提供给开发者。应用不会自动发送日志。

若应用提示配置无法读取，请修复 `~/.folder/media-tools.json` 或检查 `FOLDER_MEDIA_TOOLS_CONFIG`，然后重新检测。应用会保留原文件。

## 分类和查找素材

### 标签与快捷键

在**标签设置**中创建日期、地点等维度。项目初始包含分类（Category）和镜头（Shot）。为各维度添加标签，选择子标签时会包含上级。每个素材在每个维度中可选一个标签，也可留空。

- 在**预览**页显示需要的分类面板。点击标签或按快捷键即可标记，重复操作可清除。多个可见维度共用一个快捷键时，会一起切换匹配的标签。焦点自动移至下一个有标签且尚未标记的面板，当前素材保持选中。
- 在快捷键输入框内按字母或数字，可搭配修饰键。移开焦点即可保存，按 Escape 清除绑定。浏览器用户可在偏好设置中为当前标签页停用纯字符快捷键。
- 同级标签名去除两端空格并忽略英文字母大小写后必须唯一。使用**查看并合并**并确认，可合并旧项目中的重复标签，保留最早匹配标签的设置。
- 用**导入标签预设**和**导出标签预设**在项目间传递 JSON 规则和快捷键。导入按维度名称和标签路径匹配，保留已有标记。导入项目数据库会替换标签数据和显示名称，请先备份项目。

### 搜索素材

输入路径、显示名称或查询条件，按 **Enter** 或点击**搜索**应用。候选列表打开时，Enter 先补全当前位置的词，再按一次才搜索。Escape 关闭候选列表。在浏览器中，点击条件块可编辑对应的原文。

```text
type:video AND (tag:"Interview" OR tag:"Wide") duration:>=10s
"camera A" (resolution:1080p OR resolution:4k) fps:24..60
date:2026-01-01..2026-01-31 codec:h264 audio:yes NOT classified:no
```

| 条件 | 含义 |
| --- | --- |
| `type:video`、`type:image` | 仅查找视频或图片。 |
| `tag:"Wide"`、`classified:yes` | 前者查找任意维度已应用的标签，后者要求素材已设置分类（Category）。 |
| `duration:10..60`、`fps:>24` | 时长默认单位是秒，也可写 `s`、`m`、`h`。帧率不带单位。范围默认包含端点，`>` 或 `<` 标出的端点除外。 |
| `resolution:sd`、`720p`、`1080p`、`4k` | 按画面短边分档，分界为 720、1080 和 2160 像素。 |
| `codec:hevc`、`audio:no` | 编码名忽略大小写并精确匹配。音频状态未知时不匹配 `audio:no`。 |
| `date:>=2026-01-01` | 使用与生成名称相同的本地日期。 |

大写运算符优先级依次为 `NOT`、`AND`、`OR`。相邻条件默认为 `AND`。连续普通文字作为一个子串匹配。要按字面搜索运算符、冒号或括号，请加引号。缺少元数据时正向条件不匹配，取反后可能包含未知项。

素材筛选会同步影响会话中所有人的素材串、前后导航和源磁带。搜索出错会保留上次结果。若编辑时协作者更改了筛选，请先重新载入共享条件。**清除**可重置查询。

### 视频地图

按一个或多个维度分组，调整分组顺序、折叠分支，或勾选**隐藏未标记视频**排除所有维度都没有标签的视频。地图使用相同的搜索语法，筛选仅影响当前窗口。达到 2,048 个节点上限时，请缩小搜索范围或减少分组维度。

将视频拖到分支上可应用沿途的标签。**未分配**层级会清除对应维度。要单独更改一个标签，可使用检查面板。拖动背景或使用方向按钮平移。**适应**让可见节点全部进入画面，**重置视图**还会展开所有分支。

进入地图会暂停共享预览。在地图选中视频后，回到**预览**页点击播放即可继续。切换标签页会保留草稿和布局。

## 预览与导出

**单素材模式**播放一个视频。**源磁带模式**按筛选后的顺序串联时长已知且大于零、可以定位的视频。定位可跨越视频并保留播放或暂停状态，播放至末尾后停止。入点和出点始终属于同一个源文件。

- 点击当前时间码可精确定位。预览默认静音，在主机上使用扬声器按钮和音量滑块调节声音。倍速范围为 0.25× 到 4×。点击倍速数值可恢复到 1×。这些控件不影响导出的声音、时间和画质。
- 蓝色条表示已完成的代理片段。即使暂停或关闭自动播放，选中视频也会缓冲。启用**闲时准备代理**后，当前视频缓冲完毕且电脑空闲时才会处理其他视频。默认等待 15 秒，可设为 5 到 3,600 秒。
- 在**视频处理**中分别选择硬件或软件解码和编码。播放失败时请检查三个 FFmpeg 工具，并尝试软件模式。视频缩略图上的 `…` 表示加载中，`--:--` 表示时长不可用。

在时长已知的视频中标记两个不同的时间点，应用会自动排列先后。选择**导出选中范围**或**分割视频**，指定新的 MP4 路径。两者都读取原片，输出 H.264 视频，有音频时使用 AAC。已有文件不会被覆盖。可在状态栏取消导出。

### 键盘操作

macOS 使用 Command，Windows 和 Linux 使用 Ctrl。在预览页操作时，请先离开文本输入框并关闭对话框。

| 按键 | 操作 |
| --- | --- |
| ↓ / Enter | 下一个匹配文件 |
| ↑ / Shift+Enter | 上一个匹配文件 |
| 空格 | 播放或暂停，时间线有焦点时也有效 |
| ← / → | 暂停时步进 1/24 秒，按住可连续步进 |
| Ctrl/Command+I / O | 标记入点 / 出点 |
| Ctrl/Command+R | 生成显示名称 |
| Ctrl/Command+D | **立即将选中文件移到系统回收站** |

单独按 I、O、R、D 仍可用于标签。macOS 将文件移到废纸篓时可能请求控制 Finder 的权限。

## 显示名称与文件移动

**生成名称**在项目数据库中保存显示名称，**清除显示名称**移除该记录。原文件名和路径保持不变。批量生成时跳过未设置分类的素材。

```text
YYYYMMDD_category-path_original-stem.ext
YYYYMMDD_category-path_shot-path_original-stem.ext
```

日期依次取电脑所在时区的拍摄日期、文件修改日期和手动日期。缺少有效时区的时间戳仍按原文显示。手动日期与较新修改冲突时，**重新载入**会放弃当前草稿。

**按分类整理媒体文件**会移动磁盘上的文件。确认前请核对路径。分类和镜头决定子文件夹，重名会追加 `_1` 等后缀。未分类的文件保留原位。取消会停止待执行的操作和正在进行的复制，已完成的移动及其元数据会保留。

建议保留完整内容哈希校验。关闭后，内容核对仅比较文件大小。Windows 可使用已安装的 FastCopy 或内置复制引擎，应用不会自动安装 FastCopy。

## 在可信局域网内协作

在主机打开**局域网协作**，选择私有 IPv4 地址，开启共享并将邀请链接发给协作者。**同一网络中持有链接的人可以编辑选中素材。** 链接使用未加密的 HTTP。关闭共享可撤销访问，切换项目也会使邀请失效。

访客使用浏览器，共享选中项、播放进度、素材筛选和范围标记，可修改选中项的标签和显示名称。主机负责解码和播放音频。访客接收预览图像和相对路径。文件操作、批量修改、规则、主机设置及关闭应用由主机控制。

## 项目数据与恢复

| 位置 | 内容 |
| --- | --- |
| `.dit-folder/project.lbug` | 标签、素材身份、显示名称、日期和操作历史 |
| `.dit-folder/config.json` | 项目播放、文件视图、复制和视频偏好 |
| `.dit-folder/backups/` | 迁移和升级备份 |
| `.dit-folder/proxies/` 或 `<custom-folder>/.folder-dit-proxies/` | 可复用的预览，每个缓存目录尽量控制在 512 MiB 内 |
| `~/.folder/` | `projects.tsv` 记录最近项目，`appearance.json` 保存全局偏好，`media-tools.json` 保存工具位置 |

请分别备份原始素材和项目元数据，保留项目中的整个 `.dit-folder` 目录。重开项目时，Folder DIT 可根据文件大小和前 1 MiB 内容重新关联唯一匹配的移动素材。重复或有歧义的素材需手工核对。旧版 SQLite 或 TSV 数据通过校验后的副本迁移。已有图数据库优先，打开失败时请保留现场以便恢复。

### 恢复旧版项目数据库

首次用本版打开项目前，请退出旧版应用。即使没有编辑，LadybugDB 0.23.1 也可能升级数据库。Folder DIT 先用 SHA-256 校验备份，再升级另一份副本并核对元数据，确认无误后才替换原库。使用 0.22.3 创建的项目会在 `.dit-folder/backups/project-before-upgrade-v49-*.lbug` 保留旧库。请为两份副本预留空间。备份文件名包含 UTC 升级时间。

- 如果旧格式数据库需要恢复，请保留数据库及其配套文件，先用旧版打开并正常关闭项目。如果备份失败，请检查磁盘空间和写入权限。
- 如果退出所有实例后仍有 `project.lbug.upgrade/`，应用会暂停打开项目。请保留整个 `.dit-folder` 目录。`project.lbug` 和 `project.lbug.upgrade/exchange.lbug` 都可能含有较新的编辑，请对比副本后再选择要恢复的版本。切勿删除恢复目录来跳过检查。

如需回到旧版，请使用本项目本次升级前的备份。

1. 退出所有应用实例。将当前的 `project.lbug`（如有）和全部 `project.lbug.*` 文件及目录一起移到项目外的安全文件夹。
2. 将升级前的备份**复制**到 `.dit-folder/project.lbug`，保留备份原件。
3. 用旧版重新打开项目，检查标签和日期。恢复后的元数据以备份时为准，不包含之后的编辑。已经移动的文件仍在新位置。

## 命令行

可执行文件名为 `folder`。请将示例路径换成素材目录。

```sh
folder desktop --project "/path/to/media"
folder browser --no-open --project "/path/to/media"
folder scan "/path/to/media"
folder init "/path/to/media"
folder projects
folder help
```

`scan` 仅列出文件，`init` 注册并扫描文件夹，`projects` 列出已注册的项目。省略 `--no-open` 可自动启动浏览器。Linux 和禁用默认特性的构建默认使用浏览器。

## 从源码构建

macOS 上请先安装 Xcode 命令行工具、Rust 1.91 或更新版本、Homebrew 和 nvm。在仓库根目录运行以下命令。

```sh
brew install cmake openssl@3 ffmpeg
export OPENSSL_ROOT_DIR="$(brew --prefix openssl@3)"
export CMAKE_PREFIX_PATH="$OPENSSL_ROOT_DIR"
nvm install
nvm use
npm ci
npm run dev
```

若只构建，运行 `npm run build`，之后用 `npm start` 或 `npm start -- browser` 启动。Windows 环境、测试和打包流程见[开发指南](https://github.com/HZHSTV/folder-dit/blob/main/docs/development.zh-CN.md)，代码结构见[仓库指南](https://github.com/HZHSTV/folder-dit/blob/main/AGENTS.zh-CN.md)。
