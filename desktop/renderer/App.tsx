import { I18nProvider, resolveLocale, useI18n, translateBackend, type LanguagePreference } from "./i18n";
import { useEffect, useState } from "react";
import {
  Alert,
  Button,
  Checkbox,
  ConfigProvider,
  Dropdown,
  Modal,
  Select,
  Spin,
  Tooltip,
} from "antd";
import zhCN from "antd/locale/zh_CN";
import enUS from "antd/locale/en_US";
import type { AccelerationMode, AppearanceMode } from "../shared/protocol";
import {
  DatabaseOutlined,
  FolderOpenOutlined,
  MoreOutlined,
  ReloadOutlined,
  SettingOutlined,
  PoweroffOutlined,
} from "@ant-design/icons";
import { useBackend } from "./useBackend";
import { useKeyboard } from "./useKeyboard";
import { Library } from "./components/Library";
import { Preview } from "./components/Preview";
import { Details } from "./components/Details";
import { RulesDialog } from "./components/RulesDialog";
import { useAppearance } from "./useAppearance";

export function App() {
  const [language, setLanguage] = useState<LanguagePreference>("auto");
  const [browserLanguages, setBrowserLanguages] = useState(() => [...navigator.languages]);
  useEffect(() => {
    const update = () => setBrowserLanguages([...navigator.languages]);
    window.addEventListener("languagechange", update);
    return () => window.removeEventListener("languagechange", update);
  }, []);
  return <I18nProvider locale={resolveLocale(language, browserLanguages)}>
    <AppContent language={language} setLanguage={setLanguage} />
  </I18nProvider>;
}

function AppContent({ language, setLanguage }: { language: LanguagePreference; setLanguage: (value: LanguagePreference) => void }) {
  const { t, locale } = useI18n();
  const {
    state,
    error,
    clearError,
    preview,
    thumbnails,
    send,
    run,
    requestThumbnail,
  } = useBackend();
  useEffect(() => {
    if (state?.appearance.language && state.appearance.language !== language) setLanguage(state.appearance.language);
  }, [state?.appearance.language, language, setLanguage]);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [languageSaving, setLanguageSaving] = useState(false);
  const [rulesOpen, setRulesOpen] = useState(false);
  const [nativeBusy, setNativeBusy] = useState(false);
  const [databaseMenuOpen, setDatabaseMenuOpen] = useState(false);
  const [appearanceOpen, setAppearanceOpen] = useState(false);
  const [videoOpen, setVideoOpen] = useState(false);
  const [toolsOpen, setToolsOpen] = useState(false);
  const [toolsDismissed, setToolsDismissed] = useState(false);
  const [videoDraft, setVideoDraft] = useState<{ decode: AccelerationMode; encode: AccelerationMode }>({ decode: "software", encode: "hardware" });
  const [closed, setClosed] = useState(false);
  const [copySettingsBusy, setCopySettingsBusy] = useState(false);
  const appearance = state?.appearance.mode ?? "auto";
  const appearanceTheme = useAppearance(appearance);
  const proxyOpen = Boolean(state?.proxyLocationNeeded);
  const organizeOpen = state?.organizePlan !== null && state?.organizePlan !== undefined;
  const toolsVisible = toolsOpen || Boolean(state?.mediaTools.error && !toolsDismissed);
  const localDialogOpen =
    settingsOpen || rulesOpen || proxyOpen || organizeOpen || databaseMenuOpen || appearanceOpen || videoOpen || toolsVisible;
  const dialogOpen = localDialogOpen || nativeBusy || closed || Boolean(state?.organizing);
  useKeyboard(state, dialogOpen, send);
  useEffect(() => {
    // Native pickers own their backend dialog guard; restore local modal state
    // after they close, and never queue work after shutdown.
    if (state && !nativeBusy && !closed) {
      void send({ type: "dialog", open: localDialogOpen });
    }
  }, [localDialogOpen, nativeBusy, closed, Boolean(state), send]);
  useEffect(() => {
    setRulesOpen(false);
    setVideoOpen(false);
  }, [state?.projectGeneration]);
  async function native(action: () => Promise<void>) {
    setNativeBusy(true);
    try {
      await run(action);
    } finally {
      setNativeBusy(false);
    }
  }
  const projectReady = Boolean(state?.projectRoot && !nativeBusy && !closed && !state.organizing);
  const tagReady = projectReady && !state?.tagError;
  const configReady = projectReady && !state?.configError;
  const selected = state?.items.find((item) => item.index === state.selected);
  const projectName = state?.projectRoot
    ?.replaceAll("\\", "/")
    .split("/")
    .at(-1);
  const organizePlan = state?.organizePlan ?? [];
  const movable = organizePlan.filter(
    (entry) => !entry.error && entry.source !== entry.destination,
  ).length;
  const blocked = organizePlan.filter((entry) => entry.error).length;
  return (
    <ConfigProvider locale={locale === "en" ? enUS : zhCN} theme={appearanceTheme}>
      <div className="application">
        <header className="app-header">
          <div className="brand">
            <span className="brand-mark">
              <FolderOpenOutlined />
            </span>
            <div>
              <h1>Folder DIT</h1>
              <span>{t("素材整理工作台")}</span>
            </div>
          </div>
          <div className="project-heading">
            <span className="project-eyebrow">{t("当前项目")}</span>
            <strong title={state?.projectRoot || undefined}>
              {projectName || t("尚未打开项目")}
            </strong>
            {state?.projectRoot && (
              <span className="project-location" title={state.projectRoot}>
                {state.projectRoot}
              </span>
            )}
          </div>
          <div className="header-actions">
            <Button disabled={!state || nativeBusy || closed} onClick={() => setSettingsOpen(true)}>{t("偏好设置")}</Button>
            <label className="appearance-setting">
              <span>{t("外观")}</span>
              <Select<AppearanceMode>
                aria-label={t("外观")}
                value={appearance}
                open={appearanceOpen}
                onOpenChange={setAppearanceOpen}
                disabled={!state || nativeBusy || closed}
                options={[
                  { value: "auto", label: t("跟随系统") },
                  { value: "light", label: t("浅色") },
                  { value: "dark", label: t("深色") },
                ]}
                onChange={(mode) => {
                  setAppearanceOpen(false);
                  void send({ type: "appearance", mode });
                }}
              />
            </label>
            <Button
              icon={<FolderOpenOutlined />}
              disabled={nativeBusy || closed || state?.organizing}
              onClick={() => {
                void native(() => window.folder.chooseProject());
              }}
            >{t("选择项目文件夹")}</Button>
            <Tooltip title={t("刷新扫描")}>
              <Button
                aria-label={t("刷新扫描")}
                icon={<ReloadOutlined spin={state?.scanning} />}
                disabled={!projectReady || state?.scanning}
                onClick={() => {
                  void send({ type: "refresh" });
                }}
              />
            </Tooltip>
            <Tooltip title={t("停止本地应用并释放后台进程")}>
              <Button
                aria-label={t("关闭应用")}
                icon={<PoweroffOutlined />}
                disabled={closed}
                onClick={() => {
                  void run(async () => {
                    await window.folder.shutdown();
                    setClosed(true);
                  });
                }}
              />
            </Tooltip>
          </div>
        </header>
        <div className="app-toolbar">
          <div className="button-row">
            <Button
              icon={<SettingOutlined />}
              disabled={!tagReady}
              onClick={() => setRulesOpen(true)}
            >{t("标签规则")}</Button>
            <Button
              disabled={!tagReady || state?.scanning}
              onClick={() => {
                void send({ type: "generate_all_labels" });
              }}
            >{t("批量生成名称")}</Button>
            <Button
              disabled={!tagReady || state?.scanning}
              onClick={() => {
                void send({ type: "prepare_organization" });
              }}
            >{t("按分类整理媒体文件")}</Button>
            <Dropdown
              open={databaseMenuOpen}
              onOpenChange={setDatabaseMenuOpen}
              menu={{
                items: [
                  { key: "import", label: t("导入 SQLite"), disabled: !tagReady },
                  { key: "export", label: t("导出 SQLite"), disabled: !tagReady },
                ],
                onClick: ({ key }) => {
                  setDatabaseMenuOpen(false);
                  void native(() =>
                    key === "import"
                      ? window.folder.importDatabase()
                      : window.folder.exportDatabase(),
                  );
                },
              }}
              trigger={["click"]}
            >
              <Button icon={<DatabaseOutlined />} disabled={!tagReady}>{t("项目数据库")}{" "}<MoreOutlined />
              </Button>
            </Dropdown>
          </div>
          <div className="preferences">
            <Button disabled={!state || nativeBusy || closed || state.exporting || state.organizing} onClick={() => setToolsOpen(true)}>{t("FFmpeg 工具")}</Button>
            <Button
              disabled={!configReady || state?.exporting}
              onClick={() => {
                if (state) setVideoDraft(state.preferences.video);
                setVideoOpen(true);
              }}
            >{t("视频处理")}</Button>
            <Checkbox
              disabled={!configReady}
              checked={state?.preferences.autoplay ?? true}
              onChange={(event) => {
                void send({ type: "autoplay", enabled: event.target.checked });
              }}
            >{t("自动播放视频")}</Checkbox>
            <Tooltip title={t("当前视频持续缓冲；其他视频在电脑闲置 60 秒后逐个准备")}>
              <Checkbox
                disabled={!configReady}
                checked={state?.preferences.idleRender ?? true}
                onChange={(event) => {
                  void send({
                    type: "idle_render",
                    enabled: event.target.checked,
                  });
                }}
              >{t("闲时准备代理")}</Checkbox>
            </Tooltip>
            <Button
              disabled={!projectReady}
              onClick={() => {
                void send({ type: "open_proxy_dialog" });
              }}
            >{t("代理位置")}</Button>
          </div>
        </div>
        {error && (
          <Alert
            className="app-alert"
            type="error"
            showIcon
            title={t("操作或连接失败")}
            description={translateBackend(error, locale)}
            closable={{ onClose: clearError }}
          />
        )}
        {state?.tagError && (
          <Alert
            className="app-alert"
            type="error"
            showIcon
            title={t("项目数据库无法读取")}
            description={translateBackend(state.tagError, locale)}
          />
        )}
        {state?.configError && (
          <Alert
            className="app-alert"
            type="error"
            showIcon
            title={t("项目配置无法读取")}
            description={translateBackend(state.configError, locale)}
          />
        )}
        {state?.appearance.error && (
          <Alert
            className="app-alert"
            type="error"
            showIcon
            title={t("外观设置无法保存或读取")}
            description={translateBackend(state.appearance.error, locale)}
          />
        )}
        {state?.organizationReport && (
          <Alert
            key={state.organizationReport}
            className="app-alert"
            type="info"
            showIcon
            closable
            title={t("目录整理结果")}
            description={translateBackend(state.organizationReport, locale)}
          />
        )}
        {closed ? (
          <main className="welcome">
            <span className="welcome-icon">
              <PoweroffOutlined />
            </span>
            <h2>{t("应用已关闭")}</h2>
            <p>{t("可以关闭此页面。重新启动 Folder DIT 后继续工作。")}</p>
          </main>
        ) : !state ? (
          <main className="welcome">
            <Spin size="large" />
            <h2>{t("正在连接本地应用")}</h2>
            <p>{t("Folder DIT 正在准备素材工作台。")}</p>
          </main>
        ) : !state.projectRoot ? (
          <main className="welcome">
            <span className="welcome-icon">
              <FolderOpenOutlined />
            </span>
            <span className="welcome-eyebrow">FOLDER DIT</span>
            <h2>{t("从一个素材文件夹开始")}</h2>
            <p>{t("预览、分类与命名，让素材井然有序。")}<br />{t("所有代理、标签和显示名称都保存在本地。")}</p>
            <Button
              type="primary"
              size="large"
              icon={<FolderOpenOutlined />}
              loading={nativeBusy}
              onClick={() => {
                void native(() => window.folder.chooseProject());
              }}
            >{t("选择项目文件夹")}</Button>
            <div className="welcome-features">
              <span>{t("目录浏览")}</span>
              <span>{t("标签与快捷键")}</span>
              <span>{t("视频范围导出")}</span>
            </div>
          </main>
        ) : (
          <main className="workspace" inert={state.organizing} aria-busy={state.organizing}>
            <Library
              key={state.projectGeneration}
              state={state}
              send={send}
              thumbnails={thumbnails}
              requestThumbnail={requestThumbnail}
            />
            <div className="center-scroll">
              <Preview
                state={state}
                item={selected}
                image={preview}
                send={send}
                run={native}
              />
            </div>
            <Details
              key={`${state.projectGeneration}:${state.selected}`}
              state={state}
              item={selected}
              send={send}
            />
          </main>
        )}
        <footer className="status-bar" role="status">
          <span className={`status-dot ${error || closed ? "inactive" : ""}`} />
          <span className="status-message">
            {closed ? t("本地服务已停止") : translateBackend(state?.message, locale) || t("正在连接…")}
          </span>
          {state?.scanning && <Spin size="small" />}
          {state?.organizing && (
            <>
              <Spin size="small" />
              <Button size="small" danger onClick={() => { void send({ type: "cancel_organization" }); }}>{t("取消整理")}</Button>
            </>
          )}
          {state?.exporting && (
            <>
              <Spin size="small" />
              <Button
                size="small"
                danger
                onClick={() => {
                  void send({ type: "cancel_export" });
                }}
              >{t("取消导出")}</Button>
            </>
          )}
          {state?.proxyStatus && (
            <span className="proxy-status" title={translateBackend(state.proxyStatus, locale)}>
              {translateBackend(state.proxyStatus, locale)}
            </span>
          )}
          <span className="status-local">{t("本地 · 无云端上传")}</span>
        </footer>
        {state && rulesOpen && (
          <RulesDialog
            state={state}
            send={send}
            close={() => setRulesOpen(false)}
          />
        )}
        <Modal title={t("偏好设置")} open={settingsOpen} onCancel={() => setSettingsOpen(false)}
          footer={<Button onClick={() => setSettingsOpen(false)}>{t("关闭")}</Button>}>
          <label>{t("语言 / Language")}
            <Select<LanguagePreference> aria-label={t("语言 / Language")} loading={languageSaving} disabled={languageSaving} value={language} style={{ width: "100%", marginTop: 8 }}
              options={[{ value: "auto", label: t("跟随浏览器") }, { value: "zh-CN", label: "简体中文" }, { value: "en", label: "English" }]}
              onChange={(value) => {
                setLanguageSaving(true);
                void send({ type: "language", language: value }).finally(() => setLanguageSaving(false));
              }} />
          </label>
        </Modal>
        <Modal
          title={t("按分类与镜头整理目录")}
          open={organizeOpen}
          width={900}
          onCancel={() => { void send({ type: "close_organization" }); }}
          footer={[
            <Button key="refresh" onClick={() => { void send({ type: "prepare_organization" }); }}>{t("重新生成计划")}</Button>,
            <Button key="close" onClick={() => { void send({ type: "close_organization" }); }}>{t("关闭")}</Button>,
            <Button
              key="execute"
              type="primary"
              disabled={movable === 0 || Boolean(state?.scanning || state?.organizing) || copySettingsBusy}
              onClick={() => { void send({ type: "execute_organization" }); }}
            >{t("执行可移动项")}</Button>,
          ]}
        >
          <p>{t("目标目录按分类层级、镜头类别层级依次生成；未分类素材保留在原位置。同名文件会追加序号，不会覆盖。整理在后台执行，可在状态栏取消；已完成的移动会保留。")}</p>
          <p>{t("计划 {total} 项：可移动 {movable}，预检受阻 {blocked}，无需移动 {unchanged}。", { total: organizePlan.length, movable, blocked, unchanged: organizePlan.length - movable - blocked })}</p>
          <p>
            <Checkbox
              checked={state?.preferences.copyVerifyHash ?? true}
              disabled={!configReady || copySettingsBusy}
              onChange={async (event) => {
                setCopySettingsBusy(true);
                try {
                  await send({ type: "copy_verification", enabled: event.target.checked });
                } finally {
                  setCopySettingsBusy(false);
                }
              }}
            >{t("复制后校验文件内容（哈希）")}</Checkbox>
            <br />
            <span>{t("需要复制文件数据时生效。校验会增加读取时间；关闭后仍检查文件大小。此设置保存在当前项目。")}</span>
          </p>
          <div className="organize-plan-list" role="table" aria-label={t("目录整理计划")}>
            <div className="organize-plan-row organize-plan-heading" role="row">
              <span role="columnheader">{t("当前路径")}</span><span role="columnheader">{t("目标路径")}</span><span role="columnheader">{t("状态")}</span>
            </div>
            {organizePlan.map((entry) => (
              <div className="organize-plan-row" role="row" key={entry.source}>
                <span role="cell" title={entry.source}>{entry.source}</span>
                <span role="cell" title={entry.destination}>{entry.destination}</span>
                <span role="cell" className={entry.error ? "organize-plan-error" : ""}>
                  {translateBackend(entry.error, locale) || (entry.source === entry.destination ? t("无需移动") : t("待整理"))}
                </span>
              </div>
            ))}
          </div>
        </Modal>
        <Modal
          title={t("FFmpeg 视频工具")}
          open={toolsVisible}
          onCancel={() => { setToolsOpen(false); setToolsDismissed(true); }}
          footer={<Button onClick={() => { setToolsOpen(false); setToolsDismissed(true); }}>{t("关闭")}</Button>}
        >
          <p>{t("视频预览、导出和音频播放需要 FFmpeg、ffprobe 与 ffplay。")}</p>
          {state?.mediaTools.checking ? <Spin tip={t("正在检查视频工具…")}><div style={{ height: 48 }} /></Spin> : state?.mediaTools.error ? <Alert type="warning" title={t("视频工具尚未就绪")} description={<span style={{ whiteSpace: "pre-wrap" }}>{translateBackend(state.mediaTools.error, locale)}</span>} /> : <Alert type="success" title={t("视频工具已就绪")} />}
          <p>{t("已安装？选择 ffmpeg 可执行文件。它所在的目录需同时包含 ffprobe 和 ffplay；位置会保存到本机。")}</p>
          <div className="button-row">
            <Button disabled={nativeBusy || state?.mediaTools.checking || state?.exporting} onClick={() => { void native(() => window.folder.chooseMediaTools()); }}>{t("选择 ffmpeg…")}</Button>
            <Button disabled={nativeBusy || state?.mediaTools.checking || state?.exporting} onClick={() => { void send({ type: "check_media_tools" }); }}>{t("重新检测")}</Button>
          </div>
          <p>{t("尚未安装？下载安装脚本，运行后点击“重新检测”。脚本会安装工具并保存位置。")}</p>
          <Button href={state?.mediaTools.platform === "windows" ? "/install-ffmpeg.ps1" : "/install-ffmpeg.sh"} download>{t("下载安装脚本")}</Button>
          <p className="muted">{state?.mediaTools.platform === "windows" ? t("Windows：在下载目录打开 PowerShell，运行 powershell -ExecutionPolicy Bypass -File .\\install-ffmpeg.ps1。优先使用已安装的 winget、Scoop 或 Chocolatey，再尝试发布者下载。") : t("macOS：在下载目录打开终端，运行 bash ./install-ffmpeg.sh。优先使用 Homebrew 或 MacPorts；Intel Mac 可回退到发布者下载，Apple Silicon 需要原生安装。")}</p>
        </Modal>
        <Modal
          title={t("视频处理")}
          open={videoOpen}
          onCancel={() => setVideoOpen(false)}
          okText={t("保存")}
          cancelText={t("取消")}
          okButtonProps={{ disabled: !configReady || state?.exporting }}
          onOk={() => {
            void run(async () => {
              await window.folder.command({ type: "video_acceleration", ...videoDraft });
              setVideoOpen(false);
            });
          }}
        >
          <p>{t("分别选择视频解码与编码方式，设置保存在当前项目。")}</p>
          {([ ["decode", t("视频解码")], ["encode", t("视频编码方式")] ] as const).map(([key, label]) => (
            <label key={key} style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginBlock: 16 }}>
              <span>{label}</span>
              <Select<AccelerationMode>
                aria-label={label}
                style={{ width: 200 }}
                value={videoDraft[key]}
                options={[{ value: "software", label: t("软件") }, { value: "hardware", label: t("硬件优先") }]}
                onChange={(value) => setVideoDraft((previous) => ({ ...previous, [key]: value }))}
              />
            </label>
          ))}
          <p className="muted">{t("Windows 硬件解码使用 D3D11VA，硬件编码支持 NVIDIA、Intel 和 AMD；macOS 使用 VideoToolbox。硬件不可用或繁忙时自动回退到软件。")}</p>
          <p className="muted">{t("适用于缩略图、预览、代理与范围导出。切换时会重新准备预览；硬件导出的画质与文件大小可能和软件不同。")}</p>
        </Modal>
        <Modal
          title={t("代理缓存位置")}
          open={proxyOpen && !toolsVisible}
          onCancel={() => {
            void send({ type: "close_proxy_dialog" });
          }}
          footer={
            <Button
              onClick={() => {
                void send({ type: "close_proxy_dialog" });
              }}
            >{t("取消")}</Button>
          }
        >
          {state?.configError ? (
            <>
              <Alert
                type="error"
                title={t("项目 config.json 无法读取")}
                description={translateBackend(state.configError, locale)}
              />
              <p>{t("请修复配置文件后重新读取，原文件不会被覆盖。")}</p>
              <Button
                onClick={() => {
                  void send({ type: "refresh" });
                }}
              >{t("重新读取配置")}</Button>
            </>
          ) : (
            <>
              <p className="dialog-help">{t("选择此项目的预览代理存储位置。")}</p>
              <div className="proxy-options">
                <Button
                  block
                  size="large"
                  icon={<FolderOpenOutlined />}
                  loading={nativeBusy}
                  onClick={() => {
                    void native(() => window.folder.chooseProxyLocation(true));
                  }}
                >{t("项目文件夹内")}</Button>
                <p>{t("保存在项目的 .dit-folder/proxies 中")}</p>
                <Button
                  block
                  size="large"
                  disabled={nativeBusy}
                  onClick={() => {
                    void native(() => window.folder.chooseProxyLocation(false));
                  }}
                >{t("选择其他位置…")}</Button>
                <p>{t("保存在所选位置的 .folder-dit-proxies 子文件夹中")}</p>
              </div>
              <p className="muted">{t("代理按需生成，所有媒体处理均在本机完成。")}</p>
            </>
          )}
        </Modal>
      </div>
    </ConfigProvider>
  );
}
