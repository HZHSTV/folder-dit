import { useI18n, translateBackend } from "../i18n";
import { useEffect, useId, useRef, useState } from "react";
import { Alert, Button, Input, InputNumber, Modal } from "antd";
import { NamedSelect } from "./NamedSelect";
import { PlusOutlined } from "@ant-design/icons";
import type { AppState, TagRule, TagTree } from "../../shared/protocol";
import { sortedRules, tagPath } from "../format";
import { duplicateGroups, duplicateRule } from "../tagDuplicates";
import { shortcutCharacter, shortcutFromKeys } from "../keyboard";

const blank = (
  tree: TagTree = "category",
  parent: number | null = null,
): TagRule => ({
  id: 0,
  tree,
  parent,
  name: "",
  shortcut: null,
  order: 0,
  ignoreShortMedia: null,
});

function isDescendant(id: number, ancestor: number, rules: TagRule[]): boolean {
  const visited = new Set<number>();
  let current = rules.find((rule) => rule.id === id);
  while (current && !visited.has(current.id)) {
    if (current.id === ancestor) return true;
    visited.add(current.id);
    current = rules.find((rule) => rule.id === current?.parent);
  }
  return false;
}

export function RulesDialog({
  state,
  nativeAction,
  onModalChange,
}: {
  state: AppState;
  nativeAction: <T>(action: () => Promise<T>) => Promise<T>;
  onModalChange: (open: boolean) => void;
}) {
  const { t, locale } = useI18n();
  const fields = useId();
  const [dimensionName, setDimensionName] = useState("");
  const [dimensionEdit, setDimensionEdit] = useState<{ id: TagTree; order: number; revision: string } | null>(null);
  const [edit, setEdit] = useState<{ rule: TagRule; revision: string | null }>({ rule: blank(), revision: null });
  const draft = edit.rule;
  function setDraft(rule: TagRule) { setEdit({ rule, revision: state.rulesRevision }); }
  const [saving, setSaving] = useState(false);
  const [captureFocused, setCaptureFocused] = useState(false);
  const busy = useRef(false);
  const pressedShortcutKeys = useRef(new Set<string>());
  const captureModifiers = useRef({ ctrlKey: false, altKey: false, shiftKey: false, metaKey: false });
  const [error, setError] = useState<string | null>(null);
  const [deleteDraft, setDeleteDraft] = useState<{ rule: TagRule; revision: string } | null>(null);
  const [mergeRevision, setMergeRevision] = useState<string | null>(null);
  useEffect(() => {
    onModalChange(mergeRevision !== null || deleteDraft !== null);
    return () => onModalChange(false);
  }, [mergeRevision, deleteDraft, onModalChange]);
  const duplicates = duplicateGroups(state.rules);
  const duplicate = duplicateRule(draft, state.rules);
  const matchingRules = draft.shortcut
    ? state.rules.filter((rule) => rule.id !== draft.id && rule.shortcut === draft.shortcut)
    : [];
  const conflictingRules = matchingRules.filter((rule) => rule.tree === draft.tree);
  const shortcutCounts = new Map<string, number>();
  for (const rule of state.rules) {
    if (rule.shortcut) shortcutCounts.set(rule.shortcut, (shortcutCounts.get(rule.shortcut) ?? 0) + 1);
  }
  async function perform(action: () => Promise<void>) {
    if (busy.current) return;
    busy.current = true;
    setSaving(true);
    setError(null);
    try { await action(); }
    catch (failure) { setError(failure instanceof Error ? failure.message : String(failure)); }
    finally { busy.current = false; setSaving(false); }
  }
  const reserved = /^(Ctrl|Cmd)\+[RDIO]$/.test(draft.shortcut?.trim() || "");
  const shortcutValid =
    !draft.shortcut?.trim() ||
    (draft.shortcut.length <= 32 && /^(Ctrl\+)?(Alt\+)?(Shift\+)?(Cmd\+)?[A-Z0-9](\+[A-Z0-9])*$/.test(draft.shortcut.trim()));
  const trimmedName = draft.name.trim();
  const nameTooLong = trimmedName.length > 512 || new TextEncoder().encode(trimmedName).length > 512;
  const canSave = !saving && !duplicate && Boolean(trimmedName) && !nameTooLong && !reserved
    && shortcutValid && conflictingRules.length === 0 && !state.tagError;
  async function saveRule(ruleDraft: TagRule = draft) {
    const rule = { ...ruleDraft, name: ruleDraft.name.trim(), shortcut: ruleDraft.shortcut?.trim() || null };
    await window.folder.command({ type: "save_rule", rule, expectedRevision: edit.revision ?? state.rulesRevision });
    const latest = await window.folder.getState();
    if (latest?.projectGeneration === state.projectGeneration) {
      const saved = latest.rules.find((entry) => entry.id === rule.id) ?? duplicateRule(rule, latest.rules);
      if (saved) setEdit((current) => JSON.stringify(current.rule) === JSON.stringify(ruleDraft)
        ? { rule: { ...saved }, revision: latest.rulesRevision } : current);
    }
  }
  function update(change: Partial<TagRule>) {
    setEdit((previous) => ({ rule: { ...previous.rule, ...change }, revision: previous.revision ?? state.rulesRevision }));
  }
  function group(tree: TagTree, title: string) {
    return (
      <section className="rules-tree" key={tree}>
        <div className="section-label">
          <h2>{title}</h2>
          <Button
            size="small"
            icon={<PlusOutlined />}
            onClick={() => setDraft(blank(tree))}
          >{t("根标签")}</Button>
        </div>
        {sortedRules(state.rules, tree).map((rule) => (
          <div
            className={`rule-list-row ${draft.id === rule.id ? "active" : ""} ${rule.shortcut && ((shortcutCounts.get(rule.shortcut) ?? 0) > 1 || (rule.id !== draft.id && rule.shortcut === draft.shortcut)) ? "shortcut-conflict" : ""}`}
            key={rule.id}
          >
            <button
              className="rule-select"
              title={tagPath(rule.id, state.rules)}
              aria-pressed={draft.id === rule.id}
              style={{
                paddingLeft:
                  10 +
                  Math.max(
                    0,
                    tagPath(rule.id, state.rules).split(" / ").length - 1,
                  ) *
                    14,
              }}
              onClick={() => setDraft({ ...rule })}
            >
              <span>{rule.name}</span>
              {rule.shortcut && <kbd>({rule.shortcut})</kbd>}
            </button>
            <Button
              size="small"
              type="text"
              aria-label={t("在 {value0} 下添加子标签", { value0: rule.name })}
              icon={<PlusOutlined />}
              onClick={() => setDraft(blank(rule.tree, rule.id))}
            />
          </div>
        ))}
      </section>
    );
  }
  return (
    <div className="tag-settings-page">
      <h1>{locale === "en" ? "Tag Settings" : "标签设置"}</h1>
      <p className="dialog-help">{locale === "en" ? "Focus a dimension pane to use its shortcuts. Shared shortcuts toggle matching labels in open panes. App commands use Ctrl/Command." : "激活维度面板以使用其快捷键。共用快捷键会切换已打开面板中的对应标签。应用操作使用 Ctrl/Command。"}</p>
      <div className="dimension-editor">
        <NamedSelect disabled={saving} aria-label={locale === "en" ? "Edit dimension" : "编辑维度"} value={dimensionEdit?.id ?? "new"} options={[{ value: "new", label: locale === "en" ? "New dimension" : "新建维度" }, ...state.dimensions.map((d) => ({ value: d.id, label: d.name }))]} onChange={(value) => { const d = state.dimensions.find((d) => d.id === value); setDimensionEdit(d ? { id: d.id, order: d.order, revision: state.rulesRevision } : null); setDimensionName(d?.name ?? ""); }} />
        <Input disabled={saving} aria-label={locale === "en" ? "Dimension name" : "维度名称"} placeholder={locale === "en" ? "Day, Sport, Athlete…" : "日期、运动、运动员…"} value={dimensionName} onChange={(e) => setDimensionName(e.target.value)} maxLength={128} />
        <Button disabled={saving || !dimensionName.trim()} onClick={() => { void perform(async () => {
          await window.folder.command({ type: "save_dimension", id: dimensionEdit?.id ?? null, name: dimensionName, order: dimensionEdit?.order ?? state.dimensions.length, expectedRevision: dimensionEdit?.revision ?? state.rulesRevision });
          setDimensionName(""); setDimensionEdit(null);
        }); }}>{dimensionEdit ? t("保存") : (locale === "en" ? "Add dimension" : "添加维度")}</Button>
      </div>
      {error && <Alert type="error" showIcon title={translateBackend(error, locale)} />}
      {duplicates.length > 0 && <Alert type="warning" showIcon
        title={t("发现 {count} 组重复标签", { count: duplicates.length })}
        description={t("同一上级下的标签名称不能重复（忽略首尾空格及英文字母大小写）。")}
        action={<Button disabled={saving} onClick={() => setMergeRevision(state.rulesRevision)}>{t("合并重复标签…")}</Button>} />}
      <div className="rules-layout">
        <div className="rules-list">
          {state.dimensions.map((d) => group(d.id, d.name))}
        </div>
        <div className="rule-editor">
          <h2>{draft.id ? t("编辑标签") : t("新建标签")}</h2>
          <label htmlFor={`${fields}-tree`}>{t("所属树")}<NamedSelect id={`${fields}-tree`} aria-label={t("所属树")}
              value={draft.tree}
              disabled={draft.id !== 0}
              options={state.dimensions.map((d) => ({ value: d.id, label: d.name }))}
              onChange={(tree: TagTree) => update({ tree, parent: null })}
            />
          </label>
          <label htmlFor={`${fields}-name`}>{t("名称")}<Input id={`${fields}-name`} required
              status={nameTooLong ? "error" : undefined}
              aria-invalid={nameTooLong || undefined}
              aria-describedby={nameTooLong ? `${fields}-name-error` : undefined}
              value={draft.name}
              onChange={(event) => update({ name: event.target.value })}
            />
          </label>
          {nameTooLong && <p id={`${fields}-name-error`} className="inline-error" role="alert">
            {translateBackend("标签名称不能超过 512 个 UTF-8 字节", locale)}
          </p>}
          {duplicate && <Alert type="warning" title={t("该位置已存在同名标签")}
            action={<Button size="small" onClick={() => setDraft({ ...duplicate })}>{t("编辑已有标签")}</Button>} />}
          <label htmlFor={`${fields}-parent`}>{t("上级标签")}<NamedSelect id={`${fields}-parent`} aria-label={t("上级标签")}
              value={draft.parent ?? 0}
              options={[
                { value: 0, label: t("根标签") },
                ...sortedRules(state.rules, draft.tree)
                  .filter(
                    (rule) =>
                      !draft.id ||
                      !isDescendant(rule.id, draft.id, state.rules),
                  )
                  .map((rule) => ({
                    value: rule.id,
                    label: tagPath(rule.id, state.rules),
                  })),
              ]}
              onChange={(parent: number) => update({ parent: parent || null })}
            />
          </label>
          <label htmlFor={`${fields}-shortcut`}>{t("快捷键")}<div className={`shortcut-capture${captureFocused ? " recording" : ""}`}>
              <Input id={`${fields}-shortcut`}
                readOnly
                prefix={captureFocused ? <span className="shortcut-recording-indicator">● {t("正在录入")}</span> : undefined}
                status={matchingRules.length ? "error" : undefined}
                placeholder={t("点击后按下快捷键")}
                aria-invalid={reserved || !shortcutValid || conflictingRules.length > 0}
                aria-describedby={`${reserved || !shortcutValid ? `${fields}-shortcut-error` : ""}${matchingRules.length ? ` ${fields}-shortcut-conflict` : ""}`.trim() || undefined}
                value={draft.shortcut || ""}
                onFocus={() => { setCaptureFocused(true); pressedShortcutKeys.current.clear(); captureModifiers.current = { ctrlKey: false, altKey: false, shiftKey: false, metaKey: false }; }}
                onKeyDown={(event) => {
                  if (event.nativeEvent.isComposing || event.key === "Tab") return;
                  event.preventDefault();
                  event.stopPropagation();
                  if (["Escape", "Backspace", "Delete"].includes(event.key)) {
                    pressedShortcutKeys.current.clear();
                    captureModifiers.current = { ctrlKey: false, altKey: false, shiftKey: false, metaKey: false };
                    update({ shortcut: null });
                  } else if (!event.repeat) {
                    for (const modifier of ["ctrlKey", "altKey", "shiftKey", "metaKey"] as const) {
                      captureModifiers.current[modifier] ||= event.nativeEvent[modifier];
                    }
                    const character = shortcutCharacter(event.nativeEvent);
                    if (character) pressedShortcutKeys.current.add(character);
                    const shortcut = shortcutFromKeys({
                      key: event.key, code: event.code, repeat: event.repeat,
                      isComposing: event.nativeEvent.isComposing, defaultPrevented: event.defaultPrevented,
                      ...captureModifiers.current,
                    }, pressedShortcutKeys.current);
                    if (shortcut) update({ shortcut });
                    else if (character) pressedShortcutKeys.current.delete(character);
                  }
                }}
                onBlur={(event) => {
                  setCaptureFocused(false);
                  pressedShortcutKeys.current.clear();
                  captureModifiers.current = { ctrlKey: false, altKey: false, shiftKey: false, metaKey: false };
                  if ((event.relatedTarget as HTMLElement | null)?.id === `${fields}-clear-shortcut`) return;
                  const saved = state.rules.find((rule) => rule.id === draft.id);
                  if (canSave && (!saved || JSON.stringify(saved) !== JSON.stringify(draft))) {
                    void perform(saveRule);
                  }
                }}
              />
              <Button id={`${fields}-clear-shortcut`}
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => {
                  const cleared = { ...draft, shortcut: null };
                  update({ shortcut: null });
                  if (draft.shortcut && trimmedName && !nameTooLong && !duplicate && !state.tagError) {
                    void perform(() => saveRule(cleared));
                  }
                }}>{t("清除快捷键")}</Button>
            </div>
          </label>
          {matchingRules.length > 0 && <Alert id={`${fields}-shortcut-conflict`} type="warning" showIcon
            title={t("快捷键 {key} 已用于：{names}", {
              key: draft.shortcut!, names: matchingRules.map((rule) => tagPath(rule.id, state.rules)).join("、"),
            })}
            description={conflictingRules.length
              ? t("同一维度只能有一个标签使用此快捷键，请更换按键。")
              : t("按一次会切换已打开维度中共用此快捷键的标签。")}
          />}
          {(reserved || !shortcutValid) && (
            <Alert id={`${fields}-shortcut-error`}
              type="error"
              title={
                reserved
                  ? t("Ctrl/Command+R / D / I / O 为应用保留快捷键")
                  : t("请使用有效的快捷键格式")
              }
              showIcon
            />
          )}
          <label htmlFor={`${fields}-order`}>{t("排序顺序")}<InputNumber id={`${fields}-order`}
              value={draft.order}
              precision={0}
              onChange={(value) => update({ order: value ?? 0 })}
            />
          </label>
          <div className="rule-actions">
            <Button
              type="primary"
              disabled={!canSave}
              loading={saving}
              onClick={() => { void perform(saveRule); }}
            >{t("保存标签")}</Button>
            {draft.id !== 0 && (
              <Button
                danger
                disabled={saving}
                onClick={() => setDeleteDraft({ rule: { ...draft }, revision: edit.revision ?? state.rulesRevision })}
              >{t("删除此标签及子级")}</Button>
            )}
          </div>
          {draft.id !== 0 && (
            <p className="muted">{t("删除会同时移除子标签及素材上的对应标记。")}</p>
          )}
        </div>
      </div>
      <div className="rules-footer">
        <Button disabled={saving || state.scanning || Boolean(state.tagError)}
          onClick={() => { void perform(async () => {
            if (await nativeAction(() => window.folder.importPreset())) {
              setEdit((current) => current.rule === draft ? { rule: blank(), revision: null } : current);
            }
          }); }}>{t("导入标签预设…")}</Button>
        <Button disabled={saving || state.scanning || Boolean(state.tagError)}
          onClick={() => { void perform(() => nativeAction(() => window.folder.exportPreset())); }}>{t("导出标签预设…")}</Button>
      </div>
      <p className="rules-status" role="status">
        {translateBackend(state.message, locale)}
      </p>
      <Modal title={t("删除此标签及子级")} open={deleteDraft !== null}
        onCancel={() => { if (!saving) setDeleteDraft(null); }}
        okText={t("删除此标签及子级")} cancelText={t("取消")} confirmLoading={saving} okButtonProps={{ danger: true }}
        onOk={() => { if (deleteDraft) void perform(async () => {
          await window.folder.command({ type: "delete_rule", id: deleteDraft.rule.id, expectedRevision: deleteDraft.revision });
          setEdit({ rule: blank(deleteDraft.rule.tree), revision: null }); setDeleteDraft(null);
        }); }}>
        <p>{deleteDraft?.rule.name}</p><p>{t("删除会同时移除子标签及素材上的对应标记。")}</p>
        {error && <Alert type="error" title={translateBackend(error, locale)} />}
      </Modal>
      <Modal title={t("合并重复标签")} open={mergeRevision !== null}
        onCancel={() => { if (!saving) setMergeRevision(null); }}
        okText={t("合并")} cancelText={t("取消")} confirmLoading={saving}
        onOk={() => { void perform(async () => {
          await window.folder.command({ type: "merge_duplicate_rules", expectedRevision: mergeRevision! });
          setEdit({ rule: blank(), revision: null }); setMergeRevision(null);
        }); }}>
        <p>{t("同名标签将保留最早创建的标签及其快捷键和设置。子标签及素材标记会合并保留；合并后产生的重复子标签也会处理。")}</p>
        <ul>{duplicates.map((group) => <li key={group[0]!.id}>{tagPath(group[0]!.id, state.rules)} × {group.length}</li>)}</ul>
        {error && <Alert type="error" title={translateBackend(error, locale)} />}
      </Modal>
    </div>
  );
}
