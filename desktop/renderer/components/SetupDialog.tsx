import React from "react";
import { Button, Modal, Spin } from "antd";
import {
  CheckCircleOutlined, CopyOutlined, ExportOutlined, FolderOpenOutlined,
  PlayCircleOutlined, TagsOutlined, WarningOutlined,
} from "@ant-design/icons";
import type { AppState } from "../../shared/protocol";
import { translateBackend, useI18n } from "../i18n";

type SetupPanel = "guide" | "tools";
export type SetupRequest = SetupPanel | "startup" | "pending-check" | null;

export function setupPanel(
  isHost: boolean,
  state: Pick<AppState, "onboardingComplete" | "mediaTools"> | null,
  request: SetupRequest,
): SetupPanel | null {
  if (!isHost || !state || !request) return null;
  if (request === "guide" || request === "tools") return request;
  if (request === "startup" && state.onboardingComplete === false) return "guide";
  return !state.mediaTools.checking && state.mediaTools.error ? "tools" : null;
}

function CopyButton({ text, label }: { text: string; label: string }) {
  const { t } = useI18n();
  const [copied, setCopied] = React.useState<boolean | null>(null);
  React.useEffect(() => setCopied(null), [text]);
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  }
  return <>
    <Button icon={<CopyOutlined aria-hidden="true" />} disabled={!text} onClick={() => void copy()}>
      <span aria-live="polite">{copied ? t("已复制") : label}</span>
    </Button>
    {copied === false && <p role="alert">{t("无法访问剪贴板，请手动选择并复制文本。")}</p>}
  </>;
}

function DownloadLink({ href, children }: { href: string; children: string }) {
  return <a className="setup-link" href={href} target="_blank" rel="noopener noreferrer">
    {children} <ExportOutlined aria-hidden="true" />
  </a>;
}

function PackageManagerSetup({ platform, windowsBuild }: Pick<AppState["mediaTools"], "platform" | "windowsBuild">) {
  const { t } = useI18n();
  if (platform === "macos") return <>
    <p>{t("请先安装 Homebrew 或 MacPorts，安装完成后点击“重新检测”以设置 FFmpeg。")}</p>
    <div className="button-row">
      <DownloadLink href="https://brew.sh/">{t("安装 Homebrew")}</DownloadLink>
      <DownloadLink href="https://www.macports.org/install.php">{t("安装 MacPorts")}</DownloadLink>
    </div>
  </>;
  if (platform === "windows") {
    const tooOld = windowsBuild != null && windowsBuild < 17763;
    return <>
      {(tooOld || windowsBuild == null) && <>
        <p>{tooOld
          ? t("WinGet 需要 Windows 10 1809（内部版本 17763）或更高版本。请先升级 Windows，再打开 Folder DIT 点击“重新检测”。")
          : t("请运行 winver 检查系统版本。若低于 Windows 10 1809（内部版本 17763），请先升级 Windows，再安装 WinGet。")}</p>
        <DownloadLink href="https://www.microsoft.com/software-download/windows11">{t("查看 Windows 升级选项")}</DownloadLink>
      </>}
      {!tooOld && <>
        <p>{t("请安装或更新 Microsoft 应用安装程序以获取 WinGet，再点击“重新检测”以设置 FFmpeg。")}</p>
        <DownloadLink href="https://apps.microsoft.com/detail/9nblggh4nns1">{t("在 Microsoft Store 中获取应用安装程序")}</DownloadLink>
      </>}
    </>;
  }
  return <p>{platform === "linux"
    ? t("请使用发行版的软件包管理器安装包含 ffmpeg、ffprobe 和 ffplay 的 FFmpeg 软件包，再点击“重新检测”。")
    : t("从 FFmpeg 官网选择适用于本机的安装包，确保其中包含 ffmpeg、ffprobe 和 ffplay。安装后点击“重新检测”。")}</p>;
}

function InstallCommand({ command, manager, retry, busy, onInstall }: {
  command: string; manager: NonNullable<AppState["mediaTools"]["packageManager"]>;
  retry: boolean; busy: boolean; onInstall: (retry: boolean) => void;
}) {
  const { t } = useI18n();
  // MacPorts needs administrator authorization in the user's own terminal.
  if (manager === "port") return <>
    <p>{retry
      ? t("请在“终端”中先运行 sudo port selfupdate，再重新运行以下 MacPorts 安装命令，完成后点击“重新检测”。")
      : t("请在“终端”中运行以下 MacPorts 安装命令，完成后点击“重新检测”。")}</p>
    <div className="button-row setup-command">
      <code>{command}</code>
      <CopyButton text={command} label={t("复制命令")} />
    </div>
  </>;
  const brew = manager === "brew";
  const label = retry
    ? (brew ? t("更新 Homebrew 并重试") : t("刷新 WinGet 源并重试"))
    : (brew ? t("使用 Homebrew 安装") : t("使用 WinGet 安装"));
  return <>
    {retry && <p>{brew
      ? t("先运行 brew update 更新 Homebrew，再重试安装 FFmpeg。")
      : t("先刷新 WinGet 的软件包源，再重试安装 FFmpeg。")}</p>}
    <div className="button-row setup-command">
      <code>{command}</code>
      <Button type="primary" disabled={busy} onClick={() => onInstall(retry)}>{label}</Button>
      <CopyButton text={command} label={t("复制命令")} />
    </div>
    <p>{brew
      ? t("也可在“终端”中手动运行安装命令，完成后点击“重新检测”。")
      : t("也可在 PowerShell 中手动运行安装命令，完成后点击“重新检测”。")}</p>
  </>;
}

function SupportLog({ log }: { log: string }) {
  const { t } = useI18n();
  const [draft, setDraft] = React.useState(log);
  React.useEffect(() => setDraft(log), [log]);
  return <>
    <p>{t("请先检查下方日志并删除隐私信息，再复制给开发者以寻求帮助。应用不会自动发送日志。")}</p>
    <textarea className="setup-log" aria-label={t("错误日志")} value={draft}
      onChange={(event) => setDraft(event.target.value)} rows={5} spellCheck={false} />
    <CopyButton text={draft} label={t("复制错误日志")} />
  </>;
}

type SetupContentProps = {
  guide: boolean;
  tools: AppState["mediaTools"];
  busy: boolean;
  onChoose: () => void;
  onRecheck: () => void;
  onInstall: (retry: boolean) => void;
};

export function SetupContent({ guide, tools, busy, onChoose, onRecheck, onInstall }: SetupContentProps) {
  const { t, locale } = useI18n();
  const { checking, error, platform, packageManager, installCommand, installStatus, installLog } = tools;
  const windows = platform === "windows";
  const needsTools = !checking && Boolean(error);
  const retry = installStatus === "failed" || installStatus === "support";
  const progress = installStatus === "installing" ? t("正在安装 FFmpeg…")
    : installStatus === "retrying" ? t("正在更新软件包信息并重新安装 FFmpeg…")
    : t("正在检查 FFmpeg…");
  return <>
    {guide && <ol className="setup-steps">
      <li>
        <FolderOpenOutlined aria-hidden="true" />
        <div><strong>{t("打开素材文件夹")}</strong><p>{t("浏览照片和视频，原文件保留在原处。")}</p></div>
      </li>
      <li>
        <PlayCircleOutlined aria-hidden="true" />
        <div><strong>{t("查看素材")}</strong><p>{t("在“预览”中选择视频，按空格键播放或暂停。")}</p></div>
      </li>
      <li>
        <TagsOutlined aria-hidden="true" />
        <div><strong>{t("用标签分类")}</strong><p>{t("在“标签设置”中创建标签，再到“视频地图”将视频拖到标签上。")}</p></div>
      </li>
    </ol>}
    {needsTools && installStatus === "configuration" && error ? <section className="setup-tools">
      <strong role="status">{t("无法读取 FFmpeg 配置。原文件已保留，请修复 media-tools.json 或检查 FOLDER_MEDIA_TOOLS_CONFIG 后重新检测。")}</strong>
      <p className="setup-diagnostics">{translateBackend(error, locale)}</p>
      <Button disabled={busy} onClick={onRecheck}>{t("重新检测")}</Button>
    </section> : <section className="setup-tools">
      <strong role="status" className="button-row">
        {checking ? <><Spin size="small" />{progress}</>
          : error ? <><WarningOutlined aria-hidden="true" />{retry
            ? t("FFmpeg 仍不可用，未能通过视频工具检测。")
            : t("请安装或配置 FFmpeg，以便预览视频、播放音频和导出片段。")}</>
          : <><CheckCircleOutlined aria-hidden="true" />{t("FFmpeg 已就绪")}</>}
      </strong>
      {needsTools && error && <>
        {installStatus === "support" && <SupportLog log={installLog || error} />}
        {packageManager && installCommand
          ? <InstallCommand command={installCommand} manager={packageManager} retry={retry} busy={busy} onInstall={onInstall} />
          : <PackageManagerSetup platform={platform} windowsBuild={tools.windowsBuild} />}
        <DownloadLink href="https://ffmpeg.org/download.html">{t("前往 FFmpeg 官方下载页")}</DownloadLink>
      </>}
      {(!guide || needsTools) && <>
        {!guide && !error && <p>{t("已安装？选择 ffmpeg 可执行文件。它所在的目录需同时包含 ffprobe 和 ffplay；位置会保存到本机。")}</p>}
        <div className="button-row">
          <Button disabled={busy || checking} onClick={onRecheck}>{t("重新检测")}</Button>
          <Button disabled={busy || checking} onClick={onChoose}>{t("选择 ffmpeg…")}</Button>
        </div>
        {needsTools && error && <details>
          <summary>{t("查看检测结果和其他安装方式")}</summary>
          <p className="setup-diagnostics">{(installStatus === "failed" && installLog) || error
            .split(/\n(?=(?:ffmpeg|ffprobe|ffplay) (?:无法运行（|版本检查失败))/)
            .map((message) => translateBackend(message, locale)).join("\n")}</p>
          <p>{t("已安装？选择 ffmpeg 可执行文件。它所在的目录需同时包含 ffprobe 和 ffplay；位置会保存到本机。")}</p>
          {(windows || platform === "macos") && <>
            <Button href={windows ? "/install-ffmpeg.ps1" : "/install-ffmpeg.sh"} download>{t("下载安装脚本")}</Button>
            <p>{windows
              ? t("Windows：在下载目录打开 PowerShell，运行 powershell -ExecutionPolicy Bypass -File .\\install-ffmpeg.ps1。优先使用已安装的 winget、Scoop 或 Chocolatey，再尝试发布者下载。")
              : t("macOS：在下载目录打开终端，运行 bash ./install-ffmpeg.sh。优先使用 Homebrew 或 MacPorts；Intel Mac 可回退到发布者下载，Apple Silicon 需要原生安装。")}</p>
          </>}
        </details>}
      </>}
    </section>}
  </>;
}

export function SetupDialog({ panel, state, nativeBusy, onClose, onChoose, onRecheck, onInstall }: {
  panel: SetupPanel | null;
  state: AppState;
  nativeBusy: boolean;
  onClose: (chooseFolder?: boolean) => void;
  onChoose: () => void;
  onRecheck: () => void;
  onInstall: (retry: boolean) => void;
}) {
  const { t } = useI18n();
  const guide = panel === "guide";
  const busy = nativeBusy || state.organizing || state.exporting;
  return <Modal
    title={guide ? t("欢迎使用 Folder DIT") : t("FFmpeg 视频工具")}
    centered width={560} open={panel !== null} destroyOnHidden
    styles={{
      container: { display: "flex", flexDirection: "column", maxHeight: "max(300px, 94dvh)" },
      body: { overflowY: "auto", paddingInline: 4 },
    }}
    closable={!nativeBusy} keyboard={!nativeBusy}
    mask={{ closable: false }}
    onCancel={() => onClose()}
    footer={<div className="button-row setup-actions">
      <Button disabled={nativeBusy} onClick={() => onClose()}>{guide && !state.onboardingComplete ? t("跳过") : t("关闭")}</Button>
      {guide && <Button type="primary" disabled={nativeBusy || state.organizing} onClick={() => onClose(!state.projectRoot)}>
        {state.projectRoot ? t("开始使用") : t("选择项目文件夹…")}
      </Button>}
    </div>}
  >
    <SetupContent guide={guide} tools={state.mediaTools} busy={busy} onChoose={onChoose} onRecheck={onRecheck} onInstall={onInstall} />
  </Modal>;
}
