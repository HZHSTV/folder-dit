import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import type { Dispatch, KeyboardEvent, ReactNode, SetStateAction } from "react";
import { Button, Empty, InputNumber, Modal, Splitter } from "antd";
import { useI18n } from "../i18n";
import {
  createWorkspaceLayout,
  moveWorkspaceDivider,
  resizeWorkspaceColumns,
  resizeWorkspaceRows,
  visibleWorkspaceRows,
  visibleWorkspaceSizes,
  visibleWorkspaceColumnSize,
  WORKSPACE_COLUMN_MIN,
  WORKSPACE_PANELS,
  WORKSPACE_ROW_MIN,
} from "../workspace";
import type { WorkspaceLayout, WorkspacePanel, WorkspacePreset, WorkspaceRow } from "../workspace";

export function useWorkspaceLayout() {
  const [layout, setLayout] = useState<WorkspaceLayout>(() => createWorkspaceLayout());
  const applyPreset = useCallback((preset: WorkspacePreset) => setLayout(createWorkspaceLayout(preset)), []);
  const togglePanel = useCallback((panel: WorkspacePanel) => setLayout((previous) => ({
    ...previous,
    visible: { ...previous.visible, [panel]: !previous.visible[panel] },
  })), []);
  return { layout, setLayout, applyPreset, togglePanel };
}

const names: Record<WorkspacePanel, string> = {
  preview: "预览", library: "素材管理", strip: "素材串", classification: "分类操作区", information: "素材信息",
};
const rowNames = ["预览与素材管理", "素材串", "分类与素材信息"];

function useCompactWorkspace() {
  const [compact, setCompact] = useState(() => typeof matchMedia === "function" && matchMedia("(max-width: 900px)").matches);
  useEffect(() => {
    const media = window.matchMedia("(max-width: 900px)");
    const update = () => setCompact(media.matches);
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);
  return compact;
}

interface Props {
  layout: WorkspaceLayout;
  setLayout: Dispatch<SetStateAction<WorkspaceLayout>>;
  panels: Record<WorkspacePanel, ReactNode>;
}

export function Workspace({ layout, setLayout, panels }: Props) {
  const { t } = useI18n();
  const root = useRef<HTMLDivElement>(null);
  const instructions = useId();
  const compact = useCompactWorkspace();
  const [width, setWidth] = useState(0);
  const rows = visibleWorkspaceRows(layout);
  const sizes = visibleWorkspaceSizes(layout);
  const visible = WORKSPACE_PANELS.filter((panel) => layout.visible[panel]);

  useEffect(() => {
    const node = root.current;
    if (!node || compact) return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry && entry.contentRect.width > 0) setWidth(entry.contentRect.width);
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, [compact, visible.length > 0]);

  // Add focus and keyboard resizing to this workspace's rendered divider
  // handles while preserving the library's dragging and separator ARIA values.
  useLayoutEffect(() => {
    if (compact || !root.current) return;
    for (const handle of root.current.querySelectorAll<HTMLElement>('[role="separator"]')) {
      const group = handle.closest<HTMLElement>("[data-workspace-split]");
      if (!group) continue;
      const siblings = [...group.querySelectorAll<HTMLElement>('[role="separator"]')]
        .filter((entry) => entry.closest("[data-workspace-split]") === group);
      const index = siblings.indexOf(handle);
      const labels = group.dataset.workspaceSplit === "top" ? [names.preview, names.library]
        : group.dataset.workspaceSplit === "bottom" ? [names.classification, names.information]
        : rows.map((row) => rowNames[row]);
      handle.tabIndex = 0;
      handle.dataset.workspaceDivider = String(index);
      handle.setAttribute("aria-label", t("调整{first}与{second}的大小", { first: t(labels[index]), second: t(labels[index + 1]) }));
      handle.setAttribute("aria-describedby", instructions);
    }
  }, [layout, compact, instructions, t]);

  function onDividerKey(event: KeyboardEvent<HTMLDivElement>) {
    const handle = event.target instanceof HTMLElement ? event.target.closest<HTMLElement>('[role="separator"]') : null;
    const group = handle?.closest<HTMLElement>("[data-workspace-split]");
    if (!handle || !group || event.altKey || event.ctrlKey || event.metaKey) return;
    const direction = group.dataset.workspaceSplit;
    const vertical = direction === "rows";
    const backward = vertical ? "ArrowUp" : "ArrowLeft";
    const forward = vertical ? "ArrowDown" : "ArrowRight";
    if (![backward, forward, "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    event.stopPropagation();
    const step = event.shiftKey ? 10 : 2;
    const delta = event.key === "Home" ? -Infinity : event.key === "End" ? Infinity : event.key === backward ? -step : step;
    const index = Number(handle.dataset.workspaceDivider);
    const width = group.clientWidth;
    setLayout((previous) => {
      if (direction === "rows") {
        const active = visibleWorkspaceRows(previous);
        const adjusted = moveWorkspaceDivider(visibleWorkspaceSizes(previous), index, delta, active.map((row) => WORKSPACE_ROW_MIN[row]));
        return resizeWorkspaceRows(previous, adjusted);
      }
      if (direction !== "top" && direction !== "bottom") return previous;
      const min = width > 0 ? Math.min(50, WORKSPACE_COLUMN_MIN / width * 100) : 25;
      // A narrower window may have clamped the rendered panels since the last drag.
      const current = visibleWorkspaceColumnSize(previous[direction], width);
      const adjusted = moveWorkspaceDivider([current, 100 - current], index, delta, [min, min]);
      return resizeWorkspaceColumns(previous, direction, adjusted);
    });
  }

  function slot(panel: WorkspacePanel) {
    return <div className={`workspace-slot workspace-slot-${panel}`} key={panel}>{panels[panel]}</div>;
  }

  function pair(group: "top" | "bottom", left: WorkspacePanel, right: WorkspacePanel) {
    if (!layout.visible[left]) return slot(right);
    if (!layout.visible[right]) return slot(left);
    const leftSize = visibleWorkspaceColumnSize(layout[group], width);
    return <div className="workspace-row" data-workspace-split={group} style={{ height: "100%", minHeight: 0 }}>
      <Splitter style={{ height: "100%" }} onResize={(next) => setLayout((previous) => resizeWorkspaceColumns(previous, group, next))}>
        <Splitter.Panel min={WORKSPACE_COLUMN_MIN} size={`${leftSize}%`}>{slot(left)}</Splitter.Panel>
        <Splitter.Panel min={WORKSPACE_COLUMN_MIN} size={`${100 - leftSize}%`}>{slot(right)}</Splitter.Panel>
      </Splitter>
    </div>;
  }

  function row(row: WorkspaceRow) {
    if (row === 0) return pair("top", "preview", "library");
    if (row === 1) return slot("strip");
    return pair("bottom", "classification", "information");
  }

  if (!visible.length) return <div className="workspace-layout workspace-empty"><Empty description={t("所有面板已隐藏")}>
    <Button onClick={() => setLayout(createWorkspaceLayout())}>{t("恢复默认布局")}</Button>
  </Empty></div>;

  if (compact) return <div className="workspace-layout workspace-compact">{visible.map(slot)}</div>;

  return <div className="workspace-layout" ref={root} data-workspace-split="rows" onKeyDownCapture={onDividerKey}>
    <span id={instructions} style={{ position: "absolute", width: 1, height: 1, overflow: "hidden", clipPath: "inset(50%)", whiteSpace: "nowrap" }}>
      {t("拖动分隔线调整面板。聚焦后使用方向键，Shift 加速；Home 或 End 调整到最小或最大。")}
    </span>
    <Splitter orientation="vertical" style={{ height: "100%" }} onResize={(next) => setLayout((previous) => resizeWorkspaceRows(previous, next))}>
      {rows.map((id, index) => <Splitter.Panel key={id} min={`${WORKSPACE_ROW_MIN[id]}%`} size={`${sizes[index]}%`}>{row(id)}</Splitter.Panel>)}
    </Splitter>
  </div>;
}

/** Pointer and keyboard alternative to dragging the workspace separators. */
export function WorkspaceSizes({ layout, setLayout, open, close, afterClose }: Omit<Props, "panels"> & { open: boolean; close: () => void; afterClose: () => void }) {
  const { t, locale } = useI18n();
  const id = useId();
  const compact = useCompactWorkspace();
  const [width, setWidth] = useState(0);
  useEffect(() => {
    if (!open) return;
    const preview = document.querySelector<HTMLElement>("#workspace-page-preview");
    const container = preview?.parentElement;
    if (!preview || !container) return;
    // Preview is display:none on other tabs. Its parent still has the width
    // it will receive on return, including the Preview panel's inner padding.
    const update = () => {
      const style = getComputedStyle(preview);
      setWidth(Math.max(0, container.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight)));
    };
    const observer = new ResizeObserver(update);
    observer.observe(container);
    update();
    return () => observer.disconnect();
  }, [open]);
  const minimum = width > 0 ? Math.min(50, WORKSPACE_COLUMN_MIN / width * 100) : 50;
  const rows = visibleWorkspaceRows(layout);
  const sizes = visibleWorkspaceSizes(layout);
  return <Modal title={locale === "en" ? "Panel sizes" : "面板大小"} open={open} onCancel={close}
    focusable={{ focusTriggerAfterClose: false }} afterClose={afterClose}
    wrapProps={{ onKeyDown: (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.nativeEvent.isComposing && !event.defaultPrevented) {
        event.stopPropagation();
        close();
      }
    } }}
    footer={<Button onClick={close}>{t("完成")}</Button>}>
    <div className="settings-form">
      {compact && <p>{locale === "en" ? "Panels are stacked at this window width. Widen the window to adjust panel sizes." : "当前窗口宽度下，面板已纵向排列。请加宽窗口后调整面板大小。"}</p>}
      {rows.slice(0, -1).map((row, index) => <label key={row} className="setting-row" htmlFor={`${id}-row-${row}`}><span>{t(rowNames[row])} (%)</span>
        <InputNumber id={`${id}-row-${row}`} disabled={compact} value={Math.round(sizes[index])} min={WORKSPACE_ROW_MIN[row]} max={sizes[index] + sizes[index + 1] - WORKSPACE_ROW_MIN[rows[index + 1]]} step={1}
          onChange={(value) => { if (value !== null) setLayout((previous) => {
            const current = visibleWorkspaceSizes(previous);
            return resizeWorkspaceRows(previous, moveWorkspaceDivider(current, index, value - current[index], rows.map((r) => WORKSPACE_ROW_MIN[r])));
          }); }} />
      </label>)}
      {(["top", "bottom"] as const).map((group) => <label key={group} className="setting-row" htmlFor={`${id}-${group}`}><span>{t(group === "top" ? "预览" : "分类操作区")} (%)</span>
        <InputNumber id={`${id}-${group}`} value={visibleWorkspaceColumnSize(layout[group], width)} min={minimum} max={100 - minimum} precision={2} step={1}
          disabled={compact || width <= 0 || !(group === "top" ? layout.visible.preview && layout.visible.library : layout.visible.classification && layout.visible.information)}
          onChange={(value) => { if (value !== null) setLayout((previous) => {
            const bounded = visibleWorkspaceColumnSize(value, width);
            return resizeWorkspaceColumns(previous, group, [bounded, 100 - bounded]);
          }); }} />
      </label>)}
    </div>
  </Modal>;
}
