import { useEffect, useId, useMemo, useRef, useState } from "react";
import { Alert, Button } from "antd";
import { CloseOutlined, QuestionCircleOutlined, SearchOutlined } from "@ant-design/icons";
import type { AppState } from "../../shared/protocol";
import { activeFilterCount } from "../mediaFilters";
import { formatMediaSearch, parseMediaSearch } from "../mediaSearch";
import { useI18n, translateBackend } from "../i18n";
import { SearchQueryField, type SearchQueryFieldHandle } from "./SearchQueryField";

/** The compact search draft keeps the filter version that it was based on;
 * a newer search from a colleague cannot be overwritten by an older draft. */
export function MediaFilters({ state }: { state: AppState }) {
  const { t, locale } = useI18n();
  const errorId = useId();
  const searchLabel = t("搜索素材或输入筛选语法");
  const [draft, setDraft] = useState(() => formatMediaSearch(state.filters));
  const [baseRevision, setBaseRevision] = useState(state.filterRevision);
  const [dirty, setDirty] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const field = useRef<SearchQueryFieldHandle>(null);
  const searchButton = useRef<HTMLButtonElement>(null);
  const conflict = dirty && baseRevision !== state.filterRevision;
  const parsed = useMemo(() => parseMediaSearch(draft), [draft]);
  const active = activeFilterCount(state.filters);
  useEffect(() => {
    if (!dirty) {
      const value = formatMediaSearch(state.filters);
      field.current?.reset(value.length, value !== draft);
      setDraft(value);
      setBaseRevision(state.filterRevision);
    }
    // Filter identity, rather than playback polls, synchronizes untouched text.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [state.filterRevision, dirty]);
  function reload() {
    const value = formatMediaSearch(state.filters);
    field.current?.reset(value.length);
    setDraft(value);
    setBaseRevision(state.filterRevision);
    setDirty(false);
    setError(null);
  }
  async function apply(query = draft, expectedRevision = baseRevision) {
    const result = parseMediaSearch(query);
    if (busy || result.error) return;
    field.current?.reset();
    setBusy(true);
    setError(null);
    try {
      await window.folder.command({ type: "filters", ...result.filters, expectedRevision });
      setDirty(false);
      // Keep focus on a control after Enter, so a following Space cannot start
      // playback. Failed requests keep the native query editor focused.
      if (field.current?.hasFocus()) searchButton.current?.focus({ preventScroll: true });
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    } finally { setBusy(false); }
  }

  return <div className="media-filter-controls">
    <div className="media-search-row" onKeyDown={(event) => event.stopPropagation()}>
      <SearchQueryField ref={field} value={draft} rules={state.rules} rulesRevision={state.rulesRevision} label={searchLabel}
        placeholder={t("搜索素材… type:video duration:>=10")} invalid={Boolean(parsed.error)} errorId={errorId} busy={busy}
        onChange={(value) => { setDirty(true); setError(null); setDraft(value); }}
        onApply={() => { if (!conflict) void apply(); }} />
      <Button ref={searchButton} icon={<SearchOutlined />} aria-label={t("应用搜索")} title={t("应用搜索")}
        loading={busy} disabled={conflict || Boolean(parsed.error)} onClick={() => { void apply(); }} />
      <Button type="text" icon={<CloseOutlined />} aria-label={t("清除所有筛选")} title={t("清除所有筛选")}
        disabled={busy || (!active && !draft)} onClick={() => {
          setDraft(""); setBaseRevision(state.filterRevision); setDirty(true);
          void apply("", state.filterRevision);
        }} />
    </div>
    <div className="search-meta">
      <details className="search-syntax">
        <summary><QuestionCircleOutlined /> {t("搜索语法")}</summary>
        <div className="search-syntax-help">
          <p>{t("组合条件并按 Enter 搜索；普通文字匹配文件路径或显示名称。输入条件名称可补全筛选，冒号后提示常用值；tag: 可补全标签。")}</p>
          <code>{"type:video duration:10..60 fps:>=50"}</code>
          <code>codec:h264 audio:yes tag:"Interview"</code>
          <code>{'type:video AND (tag:"采访" OR fps:>=50)'}</code>
          <p>{t("AND 同时匹配，OR 匹配任一条件，NOT 排除；可用括号分组。优先级为 NOT、AND、OR。")}</p>
          <dl>
            <dt>type:</dt><dd>video · image</dd>
            <dt>duration: / fps:</dt><dd>{t("支持 >、>=、<、<= 和范围；时长可用 s、m、h。")}</dd>
            <dt>resolution:</dt><dd>sd · 720p · 1080p · 4k</dd>
            <dt>codec:</dt><dd>h264 · hevc · prores …</dd>
            <dt>audio: / classified:</dt><dd>yes · no</dd>
            <dt>tag:</dt><dd>{t("标签名称，可用双引号包含空格")}</dd>
            <dt>date:</dt><dd>2026-01-01..2026-12-31</dd>
          </dl>
          <p className="muted">{t("省略运算符表示 AND。未知元数据不匹配正向条件，但可能匹配 NOT；结果同步到素材串和源磁带。")}</p>
        </div>
      </details>
      {active > 0 && <span className="filter-count">{t("已启用 {count} 项", { count: active })}</span>}
      {dirty && <span className="filter-draft-label">{t("待应用")}</span>}
    </div>
    {conflict && <Alert type="warning" title={t("筛选条件已在其他窗口更新，请重新加载后再应用")}
      action={<Button size="small" disabled={busy} onClick={reload}>{t("重新加载筛选")}</Button>} />}
    {parsed.error && <p id={errorId} className="inline-error" role="alert">{t(parsed.error.key, parsed.error.values)}</p>}
    {error && <Alert type="error" title={translateBackend(error, locale)} />}
  </div>;
}
