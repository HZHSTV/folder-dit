import { useEffect, useId, useMemo, useRef, useState } from "react";
import { Alert, Button, Checkbox } from "antd";
import { NamedSelect } from "./NamedSelect";
import { SearchQueryField, type SearchQueryFieldHandle } from "./SearchQueryField";
import type { AppState, Command, MediaFilters, MediaItem, TagTree } from "../../shared/protocol";
import type { Send } from "../useBackend";
import { useMapPan } from "../useMapPan";
import { sortedRules, tagPath } from "../format";
import { groupMapVideos, mapFocusOffset, mapProjectionKey } from "../videoMap";
import { useI18n, translateBackend } from "../i18n";
import { parseMediaSearch } from "../mediaSearch";

interface Node {
  key: string;
  title: string;
  detail: string;
  video?: MediaItem;
  drop?: [TagTree, number | null][];
  children: Node[];
}
interface Placed { node: Node; x: number; y: number; parent?: number }
type Projection = { nodes: Placed[]; width: number; height: number } | { empty: string } | { error: string } | { notice: string };
interface MapQuery { projectGeneration: number; text: string; filters: MediaFilters }
interface MapMatches { query: MapQuery; revision: string; indices: ReadonlySet<number> }
interface MapSearchError { query: MapQuery; revision: string; message: string }

export function VideoMap({ state, send, active, isHost }: { state: AppState; send: Send; active: boolean; isHost: boolean }) {
  const { locale, t: translate } = useI18n();
  const english = locale === "en";
  const mapId = useId();
  const t = (en: string, zh: string) => english ? en : zh;
  const [order, setOrder] = useState<TagTree[]>([]);
  const [filteredProject, setFilteredProject] = useState<number | null>(null);
  const hideUnlabeled = filteredProject === state.projectGeneration;
  const fitAfterFilterChange = useRef(false);
  const [draft, setDraft] = useState("");
  const searchField = useRef<SearchQueryFieldHandle>(null);
  const [query, setQuery] = useState<MapQuery | null>(null);
  const [matches, setMatches] = useState<MapMatches | null>(null);
  const [searchError, setSearchError] = useState<MapSearchError | null>(null);
  const appliedQuery = query?.projectGeneration === state.projectGeneration ? query : null;
  const matchIndices = appliedQuery && matches?.query === appliedQuery && matches.revision === state.mapRevision ? matches.indices : null;
  const parsed = useMemo(() => parseMediaSearch(draft), [draft]);
  const syntaxError = parsed.error ? translate(parsed.error.key, parsed.error.values) : null;
  const draftError = syntaxError ?? (searchError?.query.projectGeneration === state.projectGeneration && searchError.query.text === draft.trim()
    ? translateBackend(searchError.message, locale) : null);
  const unavailable = searchError?.query === appliedQuery && searchError?.revision === state.mapRevision;
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [zoom, setZoom] = useState(0.9);
  const [dimension, setDimension] = useState<TagTree>("category");
  const pending = useRef(false);
  const [busy, setBusy] = useState(false);
  useEffect(() => { if (!state.dimensions.some((d) => d.id === dimension)) setDimension(state.dimensions[0]?.id ?? "category"); }, [state.dimensions, dimension]);
  useEffect(() => {
    setOrder(state.dimensions.slice(0, 2).map((d) => d.id));
    setCollapsed(new Set());
    setFilteredProject(null);
    searchField.current?.reset(0);
    setDraft("");
    setQuery(null);
    setMatches(null);
    setSearchError(null);
    fitAfterFilterChange.current = false;
  }, [state.projectGeneration]);
  useEffect(() => {
    if (!appliedQuery || matchIndices) return;
    let current = true;
    const revision = state.mapRevision;
    void window.folder.searchVideoMap(appliedQuery.filters, appliedQuery.projectGeneration, revision).then((indices) => {
      if (!current) return;
      if (matches?.query !== appliedQuery) fitAfterFilterChange.current = true;
      setMatches({ query: appliedQuery, revision, indices: new Set(indices) });
      setSearchError((previous) => previous?.query === appliedQuery ? null : previous);
    }, (failure: unknown) => {
      if (!current) return;
      const message = failure instanceof Error ? failure.message : String(failure);
      // The guarded read may observe an edit before the next poll delivers its map revision.
      if (message === "视频地图已更新，请等待界面刷新后重试") return;
      setSearchError({ query: appliedQuery, revision, message });
      // A rejected proposal keeps the last accepted search. Never reuse indices across revisions.
      const accepted = matches?.query.projectGeneration === state.projectGeneration ? matches.query : null;
      setQuery((latest) => latest === appliedQuery ? accepted : latest);
    });
    return () => { current = false; };
  }, [appliedQuery, state.mapRevision]);
  const project = state?.projectRoot?.replaceAll("\\", "/").split("/").at(-1) ?? t("No project", "尚未打开项目");
  const selectedItem = state.items[state.selected ?? -1];
  const selected = selectedItem?.mediaType === "video" ? selectedItem : undefined;
  const availableDimensions = state?.dimensions.filter((d) => !order.includes(d.id)) ?? [];
  const projectionKey = mapProjectionKey(state);
  const graph = useMemo<Projection>(() => {
    if (appliedQuery && !matchIndices) return { notice: unavailable ? t("Search results unavailable", "搜索结果不可用") : t("Searching Video Map…", "正在搜索视频地图…") };
    const videos = state.items.filter((item) => item.mediaType === "video" && (!matchIndices || matchIndices.has(item.index)) && (!hideUnlabeled ||
      state.dimensions.some(({ id }) => item.assignments[id]?.length)));
    if (!videos.length) {
      if (appliedQuery) return { empty: t("No videos match the current map filters", "没有视频符合当前地图筛选条件") };
      return { empty: hideUnlabeled && state.items.some((item) => item.mediaType === "video")
        ? t("No labeled videos to show", "没有可显示的已标记视频")
        : t("No videos to show", "没有可显示的视频") };
    }
    let budget = 2048;
    const branch = (videos: MediaItem[], remaining: TagTree[], key: string, title: string, drop: [TagTree, number | null][]): Node => {
      if (--budget < 0) throw new Error(t("Too many branches. Choose fewer dimensions.", "分支过多，请减少分组维度。"));
      const dim = remaining[0];
      const children: Node[] = [];
      if (dim) {
        const groups = groupMapVideos(videos, state.rules, dim);
        for (const [value, group] of groups) children.push(branch(group, remaining.slice(1), `${key}/${dim}:${value ?? "missing"}`, value === undefined ? t("Unassigned", "未分配") : tagPath(value, state.rules), [...drop, [dim, value ?? null]]));
      } else {
        for (const video of videos) {
          if (--budget < 0) throw new Error(t("Too many videos to draw. Choose fewer dimensions.", "视频节点过多，请减少分组维度。"));
          children.push({ key: `${key}/media:${video.mediaId ?? video.index}`, title: video.displayLabel ?? video.name, detail: video.path, video, children: [] });
        }
      }
      return { key, title, drop, detail: `${videos.length} ${t("videos", "个视频")}${dim ? ` · ${state.dimensions.find((d) => d.id === dim)?.name ?? dim}` : ""}`, children };
    };
    try {
      const root = branch(videos, order.filter((id) => state.dimensions.some((d) => d.id === id)), "root", project, []);
      const nodes: Placed[] = []; let row = 0;
      const visit = (node: Node, depth: number, parent?: number): number => {
        const index = nodes.length; nodes.push({ node, x: 24 + depth * 240, y: 0, parent });
        const children = collapsed.has(node.key) ? [] : node.children;
        const positions = children.map((n) => visit(n, depth + 1, index));
        const y = positions.length ? (positions[0]! + positions.at(-1)!) / 2 : 24 + row++ * 72;
        nodes[index]!.y = y; return y;
      };
      visit(root, 0);
      return { nodes, width: Math.max(...nodes.map((n) => n.x)) + 224, height: Math.max(1, row) * 72 + 40 };
    } catch (e) { return { error: String(e) }; }
  // Transient playback snapshots must not rebuild grouping or layout. Selection
  // and inspector controls still read the current state outside this memo.
  }, [projectionKey, order, collapsed, project, english, hideUnlabeled, appliedQuery, matchIndices, unavailable]);
  const canEdit = active && !state.tagError && !state.scanning && !state.organizing;
  const editable = canEdit && !busy;
  const canClear = canEdit && Boolean(selected?.assignments[dimension]?.length);
  const pan = useMapPan(state.projectGeneration, active, (node) => {
    const index = node.getAttribute("data-map-video");
    if (index === null || !editable) return;
    const video = state.items[Number(index)];
    if (!video || (!isHost && video.index !== state.selected)) return;
    // Keep the media identity, projection revision and target set from pointer-down.
    // Polls arriving during a gesture must never rebase its assignments.
    return (key) => {
      let assignments = "nodes" in graph ? graph.nodes.find((n) => n.node.key === key)?.node.drop : undefined;
      if (key === "inspector:clear") assignments = [[dimension, null]];
      else if (key.startsWith("inspector:")) {
        const id = Number(key.slice("inspector:".length));
        if (state.rules.some((rule) => rule.id === id && rule.tree === dimension)) assignments = [[dimension, id]];
      }
      if (assignments?.length) command({ type: "map_reclassify", index: video.index, mediaId: video.mediaId,
        projectGeneration: state.projectGeneration, expectedRevision: state.mapRevision, assignments });
    };
  });
  function command(value: Command) {
    // A ref closes the gap before React renders the disabled controls.
    if (!active || pending.current) return;
    pending.current = true;
    setBusy(true);
    void send(value).finally(() => { pending.current = false; setBusy(false); });
  }
  function activate(node: Node) {
    if (node.video) command({ type: "select", index: node.video.index, previewPaused: true });
    else setCollapsed((previous) => { const next = new Set(previous); if (!next.delete(node.key)) next.add(node.key); return next; });
  }
  function changeOrder(next: TagTree[]) {
    pan.cancelGesture();
    setOrder(next);
    setCollapsed(new Set());
  }
  function applySearch(filters: MediaFilters | null) {
    pan.cancelGesture();
    searchField.current?.reset(filters && draft.trim() ? undefined : 0);
    setSearchError(null);
    const trimmed = draft.trim();
    if (filters && trimmed) {
      if (trimmed === appliedQuery?.text && matchIndices) fitAfterFilterChange.current = !fitView();
      else setQuery({ projectGeneration: state.projectGeneration, text: trimmed, filters });
    } else {
      fitAfterFilterChange.current = Boolean(appliedQuery) || !fitView();
      setDraft("");
      setQuery(null);
      setMatches(null);
    }
  }
  function zoomBy(factor: number) {
    const viewport = pan.canvas.current;
    if (!viewport) return;
    const next = Math.max(.001, Math.min(1.5, zoom * factor));
    const x = viewport.clientWidth / 2, y = viewport.clientHeight / 2;
    pan.setPan({ x: x - (x - pan.offset.x) * next / zoom, y: y - (y - pan.offset.y) * next / zoom });
    setZoom(next);
  }
  function fitView() {
    const viewport = pan.canvas.current;
    if (!viewport || !viewport.clientWidth || !viewport.clientHeight || !("nodes" in graph)) return false;
    const controls = viewport.parentElement?.querySelector(".video-map-controls")?.getBoundingClientRect().height ?? 64;
    const width = viewport.clientWidth, height = Math.max(1, viewport.clientHeight - controls - 32);
    const next = Math.min(1.5, Math.max(1, width - 32) / graph.width, Math.max(1, height - 32) / graph.height);
    setZoom(next);
    pan.setPan({ x: (width - graph.width * next) / 2, y: (height - graph.height * next) / 2 });
    return true;
  }
  useEffect(() => {
    // An empty filtered graph may first gain a clip when the inspector assigns its first label.
    if ((hideUnlabeled || appliedQuery) && "empty" in graph) {
      fitAfterFilterChange.current = true;
      return;
    }
    const viewport = pan.canvas.current;
    if (!fitAfterFilterChange.current || !active || !viewport || !("nodes" in graph)) return;
    if (fitView()) {
      fitAfterFilterChange.current = false;
      return;
    }
    const observer = new ResizeObserver(() => {
      if (fitAfterFilterChange.current && fitView()) {
        fitAfterFilterChange.current = false;
        observer.disconnect();
      }
    });
    observer.observe(viewport);
    return () => observer.disconnect();
  }, [active, graph, hideUnlabeled, appliedQuery]);
  function revealNode(x: number, y: number) {
    const viewport = pan.canvas.current;
    if (!viewport) return;
    const controls = viewport.parentElement?.querySelector(".video-map-controls")?.getBoundingClientRect().height ?? 80;
    const next = Math.max(.9, zoom);
    const offset = mapFocusOffset(pan.offset, { x: x * next, y: y * next, width: 200 * next, height: 54 * next }, { width: viewport.clientWidth, height: Math.max(1, viewport.clientHeight - controls - 32) });
    if (next !== zoom) setZoom(next);
    if (offset.x !== pan.offset.x || offset.y !== pan.offset.y) pan.setPan(offset);
  }
  return <div className="video-map-page">
    <header className="video-map-header"><div><h1>{t("Video Map", "视频地图")}</h1><span>{project}</span></div>
      <div className="button-row">
        <Checkbox checked={hideUnlabeled} onChange={(event) => {
          pan.cancelGesture();
          fitAfterFilterChange.current = true;
          setFilteredProject(event.target.checked ? state.projectGeneration : null);
        }}>{t("Hide unlabeled videos", "隐藏未标记视频")}</Checkbox>
        <Button onClick={() => changeOrder([...order].reverse())}>{t("Reverse order", "反转顺序")}</Button><Button onClick={() => changeOrder([])}>{t("Ungroup videos", "取消视频分组")}</Button></div>
    </header>
    <form className="video-map-search" role="search" aria-label={t("Search Video Map", "搜索视频地图")} onSubmit={(event) => {
      event.preventDefault();
      if (!parsed.error) applySearch(parsed.filters);
    }}>
      <div className="button-row">
        <SearchQueryField key={state.projectGeneration} ref={searchField} value={draft}
          rules={state.rules} rulesRevision={state.rulesRevision} active={active}
          label={t("Search Video Map", "搜索视频地图")} placeholder={t("Search Video Map", "搜索视频地图")}
          invalid={Boolean(draftError)} errorId={`${mapId}-search-error`} onChange={setDraft}
          onApply={() => { if (!parsed.error) applySearch(parsed.filters); }} />
        <Button htmlType="submit" disabled={Boolean(parsed.error)}>{t("Search", "搜索")}</Button>
        <Button onClick={() => applySearch(null)}>{t("Clear search", "清除搜索")}</Button>
      </div>
      {draftError && <p id={`${mapId}-search-error`} className="inline-error" role="alert">{draftError}</p>}
      {matches?.query.projectGeneration === state.projectGeneration && matches.query.text !== draft.trim() &&
        <p className="video-map-applied-query">{t("Applied search", "已应用的搜索")} · <code>{matches.query.text}</code></p>}
      <details className="search-syntax"><summary>{t("Search syntax", "搜索语法")}</summary>
        <div className="search-syntax-help">
          <p>{translate("AND 同时匹配，OR 匹配任一条件，NOT 排除；可用括号分组。优先级为 NOT、AND、OR。")}</p>
          <code>{t('NOT tag:"Archive" AND (tag:"Interview" OR duration:>=60)', 'NOT tag:"存档" AND (tag:"采访" OR duration:>=60)')}</code>
          <p>{t("Search by path or display name, or use type, duration, fps, resolution, codec, audio, classified, tag, and date qualifiers.", "可搜索路径或显示名称，也可使用 type、duration、fps、resolution、codec、audio、classified、tag 和 date 条件。")}</p>
        </div>
      </details>
    </form>
    <div className="video-map-order"><span>{t("Group videos by", "视频分组顺序")}</span>{order.map((id, i) => <Button key={id} onClick={() => changeOrder(order.filter((_, n) => n !== i))}>{i + 1}. {state?.dimensions.find((d) => d.id === id)?.name} ×</Button>)}<NamedSelect aria-label={t("Add grouping dimension", "添加分组维度")} placeholder={t("Add dimension…", "添加维度…")} value={null} disabled={availableDimensions.length === 0} options={availableDimensions.map((d) => ({ value: d.id, label: d.name }))} onChange={(id: TagTree) => changeOrder([...order, id])} /></div>
    {state?.tagError && <Alert type="error" title={translateBackend(state.tagError, locale)} />}
    <main className="video-map-body"><div className="video-map-viewport"><div ref={pan.canvas} tabIndex={0} role="group" aria-label={t("Video tree navigation", "视频树导航")} aria-describedby={`${mapId}-help`}
      onKeyDown={(event) => {
        if (event.altKey || event.ctrlKey || event.metaKey) return;
        const step = event.shiftKey ? 160 : 60;
        const delta = ({ ArrowLeft: { x: step, y: 0 }, ArrowRight: { x: -step, y: 0 }, ArrowUp: { x: 0, y: step }, ArrowDown: { x: 0, y: -step } })[event.key];
        if (delta) { event.preventDefault(); event.stopPropagation(); pan.panBy(delta); }
      }} className={`video-map-canvas${pan.dragging ? " is-dragging" : ""}`}>
      {"notice" in graph ? <p className="video-map-empty" role="status">{graph.notice}</p> : "empty" in graph ? <p className="video-map-empty" role="status">{graph.empty}</p> : "error" in graph ? <Alert type="info" title={graph.error} /> : <svg role="group" style={{ transform: `translate(${pan.offset.x}px, ${pan.offset.y}px)` }} width={graph.width * zoom} height={graph.height * zoom} viewBox={`0 0 ${graph.width} ${graph.height}`} aria-label={t("Project video tree", "项目视频树")}>
        {graph.nodes.map((n) => n.parent === undefined ? null : <path key={`edge:${n.node.key}`} d={`M ${graph.nodes[n.parent]!.x + 200} ${graph.nodes[n.parent]!.y + 26} C ${n.x - 20} ${graph.nodes[n.parent]!.y + 26}, ${n.x - 20} ${n.y + 26}, ${n.x} ${n.y + 26}`} className="map-edge" />)}
        {graph.nodes.map(({ node, x, y }) => {
          const title = Array.from(node.title);
          const visibleTitle = title.length > 24 ? title.slice(0, 23).join("") + "…" : node.title;
          const detail = node.video ? `${node.video.index === selected?.index ? "✓ " : ""}${t("Video", "视频")}` : `${collapsed.has(node.key) ? "+ " : "− "}${node.detail}`;
          return <g key={node.key} data-map-node data-map-video={node.video?.index} data-map-drop={node.drop?.length ? node.key : undefined} transform={`translate(${x},${y})`} role="button" tabIndex={0} aria-label={`${visibleTitle} ${detail}`} aria-description={`${node.title} · ${node.detail}`} aria-pressed={node.video ? node.video.index === selected?.index : undefined} aria-expanded={node.video ? undefined : !collapsed.has(node.key)} aria-disabled={Boolean(node.video && busy)} onFocus={(event) => { if (event.currentTarget.matches(":focus-visible")) revealNode(x, y); }} onClick={() => activate(node)} onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); if (e.key === "Enter" && !e.repeat) activate(node); } }} onKeyUp={(e) => { if (e.key === " ") { e.preventDefault(); activate(node); } }} className={`map-node${pan.dropTarget === node.key ? " drop-target" : ""}${node.video?.index === selected?.index && node.video ? " selected" : ""}`}>
          <title>{node.title} · {node.detail}</title><rect width={200} height={54} rx={8} /><text x={12} y={22}>{visibleTitle}</text><text x={12} y={41} className="map-node-detail">{` ${detail}`}</text>
        </g>; })}
      </svg>}
    </div><div className="video-map-controls" role="group" aria-label={t("Map view controls", "地图视图控制")}>
      <div className="map-pan-buttons" role="group" aria-label={t("Pan map", "平移地图")}>
        <Button aria-label={t("Pan left", "向左平移")} onClick={() => pan.panBy({x:60,y:0})}>←</Button>
        <Button aria-label={t("Pan up", "向上平移")} onClick={() => pan.panBy({x:0,y:60})}>↑</Button>
        <Button aria-label={t("Pan down", "向下平移")} onClick={() => pan.panBy({x:0,y:-60})}>↓</Button>
        <Button aria-label={t("Pan right", "向右平移")} onClick={() => pan.panBy({x:-60,y:0})}>→</Button>
      </div>
      <Button aria-label={t("Zoom out", "缩小")} onClick={() => zoomBy(1 / 1.2)}>−</Button>
      <span className="video-map-zoom">{zoom < .01 ? (zoom * 100).toFixed(1) : Math.round(zoom * 100)}%</span>
      <Button aria-label={t("Zoom in", "放大")} onClick={() => zoomBy(1.2)}>+</Button>
      <Button onClick={fitView} disabled={!("nodes" in graph)}>{t("Fit", "适应")}</Button>
      <Button onClick={() => { setCollapsed(new Set()); setZoom(.9); pan.resetPan(); }}>{t("Reset view", "重置视图")}</Button>
    </div></div><aside className="video-map-inspector"><h2>{selected?.displayLabel ?? selected?.name ?? t("Select a video", "选择视频")}</h2><p className="muted">{selected?.path}</p><p className="muted">{t("Switch to Preview to play the selected video.", "切换到预览页面播放所选视频。")}</p><NamedSelect aria-label={t("Assignment dimension", "标记维度")} value={dimension} options={state?.dimensions.map((d) => ({ value: d.id, label: d.name }))} onChange={(id: TagTree) => { pan.cancelGesture(); setDimension(id); }} />
      <div className="map-value-list">
        {sortedRules(state.rules, dimension).map((rule) => {
          const path = tagPath(rule.id, state.rules);
          const assigned = selected?.assignments[dimension]?.at(-1) === rule.id;
          const dropKey = `inspector:${rule.id}`;
          return <Button key={rule.id} data-map-drop={dropKey} className={pan.dropTarget === dropKey ? "drop-target" : ""}
            title={path} type={assigned ? "primary" : "default"} aria-pressed={assigned}
            aria-disabled={busy || !canEdit || !selected} disabled={!canEdit || !selected}
            onClick={() => command({ type: "apply_tag", id: rule.id })}>
            {assigned && <span aria-hidden="true">✓ </span>}<span className="tag-choice-name">{path}</span>
          </Button>;
        })}
      </div>
      <span data-map-drop="inspector:clear" className={pan.dropTarget === "inspector:clear" ? "drop-target" : ""}><Button aria-disabled={busy || !canClear} tabIndex={canClear ? 0 : -1} onClick={() => { if (canClear) command({ type: "clear_tag", tree: dimension }); }}>{t("Clear dimension", "清除该维度")}</Button></span><p className="muted">{t("Edit dimensions and label shortcuts in the Tag Settings tab.", "在标签设置页面中编辑维度和标签快捷键。")}</p>
    </aside></main>
    <footer id={`${mapId}-help`} className="video-map-footer">{t("Select a video and choose its labels in the inspector, or drag it to a branch or label. Drag the background to pan.", "选择视频后可在右侧面板中选择标签，也可将视频拖到分支或标签上。拖动背景可平移地图。")}</footer>
  </div>;
}
