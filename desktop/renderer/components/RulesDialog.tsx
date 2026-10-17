import { useState } from "react";
import { Alert, Button, Input, InputNumber, Modal, Select } from "antd";
import { PlusOutlined } from "@ant-design/icons";
import type { AppState, TagRule, TagTree } from "../../shared/protocol";
import type { Send } from "../useBackend";
import { sortedRules, tagPath } from "../format";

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
  send,
  close,
}: {
  state: AppState;
  send: Send;
  close: () => void;
}) {
  const [draft, setDraft] = useState<TagRule>(blank());
  const reserved = ["R", "D", "I", "O"].includes(draft.shortcut?.trim() || "");
  const shortcutValid =
    !draft.shortcut?.trim() ||
    /^(Ctrl\+)?(Alt\+)?(Shift\+)?(Cmd\+)?[A-Z0-9]$/.test(draft.shortcut.trim());
  function update(change: Partial<TagRule>) {
    setDraft((previous) => ({ ...previous, ...change }));
  }
  function group(tree: TagTree, title: string) {
    return (
      <section className="rules-tree" key={tree}>
        <div className="section-label">
          <h3>{title}</h3>
          <Button
            size="small"
            icon={<PlusOutlined />}
            onClick={() => setDraft(blank(tree))}
          >
            根标签
          </Button>
        </div>
        {sortedRules(state.rules, tree).map((rule) => (
          <div
            className={`rule-list-row ${draft.id === rule.id ? "active" : ""}`}
            key={rule.id}
          >
            <button
              className="rule-select"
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
              {rule.shortcut && <kbd>{rule.shortcut}</kbd>}
            </button>
            <Button
              size="small"
              type="text"
              aria-label={`在 ${rule.name} 下添加子标签`}
              icon={<PlusOutlined />}
              onClick={() => setDraft(blank(rule.tree, rule.id))}
            />
          </div>
        ))}
      </section>
    );
  }
  return (
    <Modal
      title="标签规则与快捷键"
      open
      width={900}
      onCancel={close}
      footer={<Button onClick={close}>完成</Button>}
      styles={{ body: { maxHeight: "72vh", overflow: "auto" } }}
    >
      <p className="dialog-help">
        分类和镜头类别使用独立标签树。选择标签进行编辑，或新增根标签和子标签。
      </p>
      <div className="rules-layout">
        <div className="rules-list">
          {group("category", "分类")}
          {group("shot", "镜头类别")}
        </div>
        <div className="rule-editor">
          <h3>{draft.id ? "编辑标签" : "新建标签"}</h3>
          <label>
            所属树
            <Select
              value={draft.tree}
              disabled={draft.id !== 0}
              options={[
                { value: "category", label: "分类" },
                { value: "shot", label: "镜头类别" },
              ]}
              onChange={(tree: TagTree) => update({ tree, parent: null })}
            />
          </label>
          <label>
            名称
            <Input
              value={draft.name}
              onChange={(event) => update({ name: event.target.value })}
            />
          </label>
          <label>
            上级标签
            <Select
              value={draft.parent ?? 0}
              options={[
                { value: 0, label: "根标签" },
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
          <label>
            快捷键
            <Input
              placeholder="例如 A、Ctrl+1、Shift+Cmd+A"
              value={draft.shortcut || ""}
              onChange={(event) =>
                update({ shortcut: event.target.value || null })
              }
            />
          </label>
          <p className="muted">
            支持 A–Z、0–9 及 Ctrl / Alt / Shift / Cmd
            组合，按此顺序填写。R、D、I、O 为保留快捷键。
          </p>
          {(reserved || !shortcutValid) && (
            <Alert
              type="error"
              title={
                reserved
                  ? "R / D / I / O 为应用保留快捷键"
                  : "请使用有效的快捷键格式"
              }
              showIcon
            />
          )}
          <label>
            排序顺序
            <InputNumber
              value={draft.order}
              precision={0}
              onChange={(value) => update({ order: value ?? 0 })}
            />
          </label>
          <div className="rule-actions">
            <Button
              type="primary"
              disabled={
                !draft.name.trim() ||
                reserved ||
                !shortcutValid ||
                Boolean(state.tagError)
              }
              onClick={() => {
                void send({
                  type: "save_rule",
                  rule: {
                    ...draft,
                    name: draft.name.trim(),
                    shortcut: draft.shortcut?.trim() || null,
                  },
                });
              }}
            >
              保存标签
            </Button>
            {draft.id !== 0 && (
              <Button
                danger
                onClick={() => {
                  void send({ type: "delete_rule", id: draft.id });
                  setDraft(blank(draft.tree));
                }}
              >
                删除此标签及子级
              </Button>
            )}
          </div>
          {draft.id !== 0 && (
            <p className="muted">删除会同时移除子标签及素材上的对应标记。</p>
          )}
        </div>
      </div>
      <p className="rules-status" role="status">
        {state.message}
      </p>
    </Modal>
  );
}
