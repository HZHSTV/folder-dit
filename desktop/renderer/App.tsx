import { useEffect, useRef, useState } from "react";
import {
  Alert,
  Button,
  Checkbox,
  ConfigProvider,
  Dropdown,
  Modal,
  Spin,
  Tooltip,
} from "antd";
import { NamedSelect } from "./components/NamedSelect";
import zhCN from "antd/locale/zh_CN";
import enUS from "antd/locale/en_US";
import { workspacePanelMenuItems } from "./workspaceMenu";
import { I18nProvider, useI18n, resolveLocale, translateBackend } from "./i18n";
import { Workspace, WorkspaceSizes, useWorkspaceLayout } from "./components/Workspace";
import { WorkspaceTabs, type WorkspacePage } from "./components/WorkspaceTabs";
import { VideoMap } from "./components/VideoMap";
import type { WorkspacePanel, WorkspacePreset } from "./workspace";
import type { AccelerationMode, AppearanceMode } from "../shared/protocol";
import {
  CheckOutlined,
  FolderOpenOutlined,
  PoweroffOutlined,
  FullscreenOutlined,
  FullscreenExitOutlined,
} from "@ant-design/icons";
import { useBackend } from "./useBackend";
import { useKeyboard } from "./useKeyboard";
import { useClassification } from "./classification";
import { Library } from "./components/Library";
import { Preview } from "./components/Preview";
import { Details } from "./components/Details";
import { MediaStrip } from "./components/MediaStrip";
import { SessionDialog, useBrowserSession } from "./components/SessionDialog";
import { RulesDialog } from "./components/RulesDialog";
import { IdleDelayInput } from "./components/IdleDelayInput";
import { useAppearance } from "./useAppearance";
import { useFullscreen } from "./useFullscreen";
import { duplicateGroups } from "./tagDuplicates";
import { createPreferenceSaver, type PreferenceCommand } from "./preferenceSaves";

type LanguagePreference = "auto" | "zh-CN" | "en";
type AppMenu = "file" | "project" | "settings" | "workspace";
export function App() {
  const [language, setLanguage] = useState<LanguagePreference>(() => {
    const saved = sessionStorage.getItem("folder-dit-language");
    return saved === "en" || saved === "zh-CN" ? saved : "auto";
  });
  const [browserLanguages, setBrowserLanguages] = useState(() => [...navigator.languages]);
  useEffect(() => {
    const update = () => setBrowserLanguages([...navigator.languages]);
    window.addEventListener("languagechange", update);
    return () => window.removeEventListener("languagechange", update);
  }, []);
  const locale = resolveLocale(language, browserLanguages);
  return <I18nProvider locale={locale}><AppContent language={language} setLanguage={(value) => {
    sessionStorage.setItem("folder-dit-language", value);
    setLanguage(value);
  }} /></I18nProvider>;
}

function AppContent({ language, setLanguage }: { language: LanguagePreference; setLanguage: (value: LanguagePreference) => void }) {
  const { locale, t } = useI18n();
  const { layout, setLayout, applyPreset, togglePanel } = useWorkspaceLayout();
  const [page, setPage] = useState<WorkspacePage>(() => new URLSearchParams(location.search).get("view") === "map" ? "map" : "preview");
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
  const [rulesModalOpen, setRulesModalOpen] = useState(false);
  const [nativeBusy, setNativeBusy] = useState(false);
  const [menuOpen, setMenuOpen] = useState<AppMenu | null>(null);
  function changeMenu(menu: AppMenu, open: boolean) {
    // Closing a previous dropdown must not dismiss the newly hovered menu.
    setMenuOpen((current) => open ? menu : current === menu ? null : current);
  }
  function hoverMenu(menu: AppMenu) {
    setMenuOpen((current) => current === null ? null : menu);
  }
  const [layoutOpen, setLayoutOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const settingsFocusTarget = useRef("settings-menu-trigger");
  const [characterTagShortcuts, setCharacterTagShortcuts] = useState(() =>
    sessionStorage.getItem("folder-dit-character-tag-shortcuts") !== "off");
  const [sharingOpen, setSharingOpen] = useState(false);
  const session = useBrowserSession(run);
  const isHost = session?.role === "host";
  const fullscreen = useFullscreen(isHost ? state?.appearance.fullscreen : undefined);
  const [preferenceSaving, setPreferenceSaving] = useState(false);
  const [savePreference] = useState(() => createPreferenceSaver(
    (command) => window.folder.command(command), setPreferenceSaving,
  ));
  function sendPreference(command: PreferenceCommand) {
    void run(async () => { await savePreference(command); });
  }
  useEffect(() => {
    if (isHost && state?.appearance.language && state.appearance.language !== language) setLanguage(state.appearance.language);
  }, [isHost, state?.appearance.language, language, setLanguage]);
  const [appearanceOpen, setAppearanceOpen] = useState(false);
  const [videoOpen, setVideoOpen] = useState(false);
  const [toolsOpen, setToolsOpen] = useState(false);
  const [toolsDismissed, setToolsDismissed] = useState(false);
  const [videoDraft, setVideoDraft] = useState<{ decode: AccelerationMode; encode: AccelerationMode }>({ decode: "software", encode: "hardware" });
  const [closed, setClosed] = useState(false);
  const [copySettingsBusy, setCopySettingsBusy] = useState(false);
  const appearance = state?.appearance.mode ?? "auto";
  const appearanceTheme = useAppearance(appearance);
  const proxyOpen = isHost && Boolean(state?.proxyLocationNeeded);
  const organizeOpen = isHost && state?.organizePlan !== null && state?.organizePlan !== undefined;
  const toolsVisible = isHost && (toolsOpen || Boolean(state?.mediaTools.error && !toolsDismissed));
  const localDialogOpen =
    layoutOpen || rulesModalOpen || proxyOpen || organizeOpen || settingsOpen || sharingOpen || appearanceOpen || videoOpen || toolsVisible;
  const dialogOpen = localDialogOpen || menuOpen !== null || nativeBusy || closed || Boolean(state?.organizing);
  const selected = state?.items.find((item) => item.index === state.selected);
  const classification = useClassification(state, selected, run);
  useKeyboard(state, dialogOpen || page !== "preview", send, isHost, classification, characterTagShortcuts);
  useEffect(() => {
    // Native pickers own their backend dialog guard; restore local modal state
    // after they close, and never queue work after shutdown.
    if (isHost && state && !nativeBusy && !closed) {
      void send({ type: "dialog", open: localDialogOpen });
    }
  }, [localDialogOpen, nativeBusy, closed, Boolean(state), send, isHost]);
  useEffect(() => {
    setRulesModalOpen(false);
    setVideoOpen(false);
  }, [state?.projectGeneration]);
  async function nativeAction<T>(action: () => Promise<T>): Promise<T> {
    setNativeBusy(true);
    try {
      return await action();
    } finally {
      setNativeBusy(false);
    }
  }
  async function native(action: () => Promise<void>) {
    await run(() => nativeAction(action));
  }
  const workspaceMounted = Boolean(state?.projectRoot && !closed);
  const projectReady = workspaceMounted && !nativeBusy && !state?.organizing;
  // Entering the map (including a direct map link or a newly scanned project)
  // pauses the shared preview once. Other clients can still explicitly play it.
  const mapGeneration = page === "map" && state?.projectRoot && !state.scanning
    ? state.projectGeneration : null;
  useEffect(() => {
    if (mapGeneration !== null) void send({ type: "pause_preview" });
  }, [mapGeneration, send]);
  const tagReady = projectReady && !state?.tagError;
  const configReady = isHost && projectReady && !state?.configError;
  const tagSettingsTitle = locale === "en" ? "Tag Settings" : "标签设置";
  const settingsItems = [
    { key: "preferences", label: t("偏好设置…"), disabled: !state || nativeBusy || closed },
    ...(isHost ? [{ key: "tags", label: tagSettingsTitle, disabled: !projectReady }] : []),
    { key: "video", label: t("视频处理…"), disabled: !configReady || state?.exporting },
    { key: "proxy", label: t("代理位置…"), disabled: !isHost || !projectReady },
    { key: "tools", label: t("FFmpeg 工具…"), disabled: !isHost || !state || nativeBusy || closed || state.exporting || state.organizing },
  ];
  function openSetting(key: string) {
    setMenuOpen(null);
    setSettingsOpen(key === "preferences");
    if (key === "preferences") settingsFocusTarget.current = "settings-menu-trigger";
    if (key === "tags" && isHost && projectReady) {
      setPage("tags");
      settingsFocusTarget.current = "workspace-tab-tags";
      if (!settingsOpen) requestAnimationFrame(() => document.getElementById("workspace-tab-tags")?.focus());
    }
    if (key === "video" && state) { setVideoDraft(state.preferences.video); setVideoOpen(true); }
    if (key === "proxy") void send({ type: "open_proxy_dialog" });
    if (key === "tools") setToolsOpen(true);
  }
  const projectName = state?.projectRoot
    ?.replaceAll("\\", "/")
    .split("/")
    .at(-1);
  useEffect(() => {
    document.title = `${page === "tags" ? (locale === "en" ? "Tag Settings" : "标签设置") : page === "map" ? t("视频地图") : t("预览")} · ${projectName ?? "Folder DIT"}`;
  }, [page, projectName, t, locale]);
  const organizePlan = state?.organizePlan ?? [];
  const movable = organizePlan.filter(
    (entry) => !entry.error && entry.source !== entry.destination,
  ).length;
  const blocked = organizePlan.filter((entry) => entry.error).length;
  return (
    <ConfigProvider locale={locale === "en" ? enUS : zhCN} theme={appearanceTheme}>
      <div className="application" inert={localDialogOpen}>
        {workspaceMounted && <a className="skip-link" href={`#workspace-page-${page}`}>{locale === "en" ? "Skip to workspace" : "跳到工作区"}</a>}
        <header className="app-header">
          <div className="project-heading">
            <strong title={state?.projectRoot || undefined}>{projectName || t("尚未打开项目")}</strong>
          </div>
          <nav className="app-menu" aria-label={t("应用菜单")} onKeyDownCapture={(event) => {
            // Menu items activate on keydown. A newly focused dialog button must not receive a second browser click.
            if (event.key === "Enter" && event.target instanceof Element && event.target.closest('[role="menuitem"]')) event.preventDefault();
          }}>
            <Dropdown autoFocus open={menuOpen === "file"} onOpenChange={(open) => changeMenu("file", open)} trigger={["click"]} menu={{
              items: [
                { key: "open", label: t("选择项目文件夹…"), disabled: !isHost || nativeBusy || closed || state?.organizing },
                { key: "refresh", label: t("刷新扫描"), disabled: !isHost || !projectReady || state?.scanning },
                { type: "divider" },
                { key: "import", label: (locale === "en" ? "Import project database…" : "导入项目数据库…"), disabled: !isHost || !tagReady },
                { key: "export", label: (locale === "en" ? "Export project database…" : "导出项目数据库…"), disabled: !isHost || !tagReady },
                { type: "divider" },
                { key: "close", label: t("关闭应用"), disabled: !isHost || closed },
              ],
              onClick: ({ key }) => {
                setMenuOpen(null);
                if (key === "open") void native(() => window.folder.chooseProject());
                if (key === "refresh") void send({ type: "refresh" });
                if (key === "import") void native(() => window.folder.importDatabase());
                if (key === "export") void native(() => window.folder.exportDatabase());
                if (key === "close") void run(async () => { await window.folder.shutdown(); setClosed(true); });
              },
            }}><Button type="text" aria-haspopup="menu" aria-expanded={menuOpen === "file"} onMouseEnter={() => hoverMenu("file")}>{t("文件")}</Button></Dropdown>
            <Dropdown autoFocus open={menuOpen === "project"} onOpenChange={(open) => changeMenu("project", open)} trigger={["click"]} menu={{
              items: [
                { key: "labels", label: t("批量生成名称"), disabled: !isHost || !tagReady || state?.scanning },
                { key: "organize", label: t("按分类整理媒体文件…"), disabled: !isHost || !tagReady || state?.scanning },
              ],
              onClick: ({ key }) => {
                setMenuOpen(null);
                if (key === "labels") void send({ type: "generate_all_labels" });
                if (key === "organize") void send({ type: "prepare_organization" });
              },
            }}><Button type="text" aria-haspopup="menu" aria-expanded={menuOpen === "project"} onMouseEnter={() => hoverMenu("project")}>{t("项目")}</Button></Dropdown>
            <Dropdown autoFocus open={menuOpen === "settings"} onOpenChange={(open) => changeMenu("settings", open)} trigger={["click"]} menu={{
              items: settingsItems,
              onClick: ({ key }) => openSetting(key),
            }}><Button id="settings-menu-trigger" type="text" aria-haspopup="menu" aria-expanded={menuOpen === "settings"} onMouseEnter={() => hoverMenu("settings")}>{t("设置")}</Button></Dropdown>
            <Dropdown autoFocus open={menuOpen === "workspace"} onOpenChange={(open) => changeMenu("workspace", open)} trigger={["click"]} menu={{
              items: [
                { key: "panel-sizes", label: locale === "en" ? "Panel sizes…" : "面板大小…" },
                { key: "preset:balanced", label: t("均衡布局") },
                { key: "preset:preview", label: t("预览优先") },
                { key: "preset:classification", label: t("分类优先") },
                { type: "divider" },
                ...(isHost ? [{ key: "workspace-tags", label: locale === "en" ? "Tag Settings" : "标签设置" }] : []),
                { key: "workspace-preview", label: t("预览") },
                { key: "video-map", label: t("视频地图") },
                ...workspacePanelMenuItems(layout, t).map((item) => ({
                  ...item, icon: <CheckOutlined aria-hidden="true" style={{ opacity: item["aria-checked"] ? 1 : 0 }} />,
                })),
                { type: "divider" },
                { key: "reset", label: t("重置工作区布局") },
              ],
              onClick: ({ key }) => {
                setMenuOpen(null);
                if (key === "workspace-tags" || key === "video-map" || key === "workspace-preview") {
                  const next = key === "workspace-tags" ? "tags" : key === "video-map" ? "map" : "preview";
                  setPage(next);
                  requestAnimationFrame(() => document.getElementById(`workspace-tab-${next}`)?.focus());
                }
                else if (key === "panel-sizes") setLayoutOpen(true);
                else if (key.startsWith("preset:")) applyPreset(key.slice(7) as WorkspacePreset);
                else if (key.startsWith("panel:")) togglePanel(key.slice(6) as WorkspacePanel);
                else applyPreset("balanced");
              },
            }}><Button id="workspace-menu-trigger" type="text" aria-haspopup="menu" aria-expanded={menuOpen === "workspace"} onMouseEnter={() => { if (state?.projectRoot && !closed) hoverMenu("workspace"); }} disabled={!state?.projectRoot || closed}>{t("工作区")}</Button></Dropdown>
            <Button type={session?.sharing ? "primary" : "text"} disabled={!session || closed || nativeBusy} onClick={() => setSharingOpen(true)}>
              {isHost ? session?.sharing ? t("正在共享") : t("局域网协作") : t("协作成员")}
            </Button>
            <Tooltip title={fullscreen.supported ? (fullscreen.active ? t("退出全屏") : t("全屏")) : t("此浏览器不支持全屏，请使用浏览器的全屏菜单")}>
              <Button type="text" aria-label={fullscreen.active ? t("退出全屏") : t("全屏")}
                data-fullscreen-toggle
                disabled={!fullscreen.supported} icon={fullscreen.active ? <FullscreenExitOutlined /> : <FullscreenOutlined />}
                onClick={() => { void fullscreen.toggle(); }} />
            </Tooltip>
          </nav>
        </header>
        {isHost && page !== "tags" && duplicateGroups(state?.rules ?? []).length > 0 && <Alert className="app-alert" type="warning"
          title={t("项目中存在重复标签")}
          action={<Button disabled={!tagReady} onClick={() => setPage("tags")}>{t("查看并合并")}</Button>} />}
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
            <h2>{isHost ? t("从一个素材文件夹开始") : t("等待主机打开项目")}</h2>
            <p>{t("预览、分类与命名，让素材井然有序。")}<br />{t("所有代理、标签和显示名称都保存在本地。")}</p>
            <Button
              disabled={!isHost}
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
          <>
          {isHost && <section id="workspace-page-tags" role="tabpanel" tabIndex={-1} aria-labelledby="workspace-tab-tags" hidden={page !== "tags"} className="workspace-tabpanel" inert={state.organizing} aria-busy={state.organizing}>
            <RulesDialog key={state.projectGeneration} state={state} nativeAction={nativeAction} onModalChange={setRulesModalOpen} />
          </section>}
          <main id="workspace-page-preview" role="tabpanel" tabIndex={-1} aria-labelledby="workspace-tab-preview" hidden={page !== "preview"} className="workspace workspace-tabpanel" inert={state.organizing} aria-busy={state.organizing}>
            <Workspace layout={layout} setLayout={setLayout} panels={{
              preview: <Preview active={page === "preview" && !dialogOpen} state={state} item={selected} image={preview} send={send} run={native} isHost={isHost} />,
              library: <Library key={state.projectGeneration} state={state} send={send} thumbnails={thumbnails} requestThumbnail={requestThumbnail} isHost={isHost} />,
              strip: <MediaStrip state={state} send={send} thumbnails={thumbnails} requestThumbnail={requestThumbnail} />,
              classification: <Details classification={classification} key={`tags:${state.projectGeneration}`} state={state} item={selected} send={send} mode="classification" isHost={isHost} />,
              information: <Details key={`info:${state.projectGeneration}:${state.selected}`} state={state} item={selected} send={send} mode="information" isHost={isHost} />,
            }} />
          </main>
          <section id="workspace-page-map" role="tabpanel" tabIndex={-1} aria-labelledby="workspace-tab-map" hidden={page !== "map"} className="workspace-tabpanel" inert={state.organizing} aria-busy={state.organizing}>
            <VideoMap isHost={isHost} state={state} send={send} active={page === "map" && !dialogOpen} />
          </section>
          </>
        )}
        {workspaceMounted && <WorkspaceTabs isHost={isHost} active={page} disabled={!projectReady} onChange={setPage} />}
        <footer className="status-bar" role="status">
          <span className={`status-dot ${error || closed ? "inactive" : ""}`} />
          <span className="status-message">
            {closed ? t("本地服务已停止") : (state?.message ? translateBackend(state.message, locale) : t("正在连接…"))}
          </span>
          {state?.scanning && <Spin size="small" />}
          {isHost && state?.organizing && (
            <>
              <Spin size="small" />
              <Button size="small" danger onClick={() => { void send({ type: "cancel_organization" }); }}>{t("取消整理")}</Button>
            </>
          )}
          {isHost && state?.exporting && (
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
          <span className="status-local">{session?.sharing ? t("局域网 · 共享选择与播放") : t("本地 · 无云端上传")}</span>
        </footer>
        <WorkspaceSizes layout={layout} setLayout={setLayout} open={layoutOpen} close={() => setLayoutOpen(false)}
          afterClose={() => document.getElementById("workspace-menu-trigger")?.focus()} />
        <SessionDialog session={session} open={sharingOpen} close={() => setSharingOpen(false)} run={run} projectReady={projectReady} />
        <Modal title={t("偏好设置")} open={settingsOpen} onCancel={() => setSettingsOpen(false)}
          focusable={{ focusTriggerAfterClose: false }} afterClose={() => document.getElementById(settingsFocusTarget.current)?.focus()}
          footer={<Button onClick={() => setSettingsOpen(false)}>{t("完成")}</Button>}>
          <div className="settings-form">
            <label className="setting-row"><span>{t("语言 / Language")}</span>
              <NamedSelect<LanguagePreference> aria-label={t("语言 / Language")} loading={preferenceSaving} disabled={preferenceSaving} value={language}
                options={[{ value: "auto", label: t("跟随浏览器") }, { value: "zh-CN", label: t("简体中文") }, { value: "en", label: "English" }]}
                onChange={(value) => { void run(async () => {
                  if (isHost && !await savePreference({ type: "language", language: value })) return;
                  setLanguage(value);
                }); }} />
            </label>
            <Checkbox checked={characterTagShortcuts} onChange={(event) => {
              setCharacterTagShortcuts(event.target.checked);
              sessionStorage.setItem("folder-dit-character-tag-shortcuts", event.target.checked ? "on" : "off");
            }}>{t("在此浏览器标签页中启用无需 Ctrl、Alt 或 Command 的标签快捷键")}</Checkbox>
            {isHost && <>
            <div className="settings-destinations">
              {settingsItems.filter((item) => item.key !== "preferences").map((item) =>
                <Button key={item.key} disabled={item.disabled} onClick={() => openSetting(item.key)}>{item.label}</Button>)}
            </div>
            <label className="setting-row"><span>{t("外观")}</span>
              <NamedSelect<AppearanceMode> aria-label={t("外观")} disabled={preferenceSaving} value={appearance} open={appearanceOpen} onOpenChange={setAppearanceOpen}
                options={[{ value: "auto", label: t("跟随系统") }, { value: "light", label: t("浅色") }, { value: "dark", label: t("深色") }]}
                onChange={(mode) => { setAppearanceOpen(false); sendPreference({ type: "appearance", mode }); }} />
            </label>
            <Checkbox disabled={preferenceSaving || Boolean(state?.appearance.error)} checked={state?.appearance.fullscreen ?? false}
              onChange={(event) => { sendPreference({ type: "fullscreen_default", enabled: event.target.checked }); }}>
              {t("默认使用全屏")}
            </Checkbox>
            <p className="muted">{t("浏览器可能在首次点击或按键后才允许全屏。按 Esc 可退出。")}</p>
            <Checkbox disabled={!configReady || preferenceSaving} checked={state?.preferences.autoplay ?? true} onChange={(event) => { sendPreference({ type: "autoplay", enabled: event.target.checked }); }}>{t("自动播放视频")}</Checkbox>
            <Checkbox disabled={!configReady || preferenceSaving} checked={state?.preferences.idleRender ?? true} onChange={(event) => { sendPreference({ type: "idle_render", enabled: event.target.checked }); }}>{t("闲时准备代理")}</Checkbox>
            <label className="setting-row"><span>{t("后台准备延迟（秒）")}</span>
              <IdleDelayInput key={`${state?.projectGeneration}:${settingsOpen}`} label={t("后台准备延迟（秒）")}
                disabled={!configReady} busy={preferenceSaving} seconds={state?.preferences.idleSeconds ?? 15}
                run={run} save={savePreference} />
            </label>
            <p className="muted">{t("当前视频持续缓冲；其他视频在电脑闲置 {seconds} 秒后逐个准备。自动播放与代理设置保存在当前项目，外观和预览声音应用于本机所有项目。", { seconds: state?.preferences.idleSeconds ?? 15 })}</p>
            </>}
          </div>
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
                  {entry.error ? translateBackend(entry.error, locale) : (entry.source === entry.destination ? t("无需移动") : t("待整理"))}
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
              <NamedSelect<AccelerationMode>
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
