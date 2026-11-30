import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import { transformSync } from "esbuild";
import * as format from "../renderer/format";
import * as tagDuplicates from "../renderer/tagDuplicates";
import * as keyboard from "../renderer/keyboard";
import type { TagRule } from "../shared/protocol";

const component = transformSync(readFileSync(new URL("../renderer/components/RulesDialog.tsx", import.meta.url), "utf8"), {
  loader: "tsx", format: "cjs", jsx: "automatic", target: "es2022",
}).code;
type Node = { type: string; props: Record<string, any> };

// Run the actual dialog handlers with controlled hook commits and native-picker
// completion, without opening a real system dialog in the test runner.
function mount(importPreset: () => Promise<boolean>, command: (value: unknown) => Promise<void> = async () => {}) {
  const slots: any[] = [];
  let index = 0;
  const react = {
    useId: () => "rules-test",
    useEffect() {},
    useState(initial: unknown) {
      const slot = index++;
      slots[slot] ??= { value: initial };
      return [slots[slot].value, (value: any) => {
        slots[slot].value = typeof value === "function" ? value(slots[slot].value) : value;
      }];
    },
    useRef(initial: unknown) { return slots[index++] ??= { current: initial }; },
  };
  const jsx = (type: string, props: Node["props"]) => ({ type, props });
  const module = { exports: {} as { RulesDialog: (props: unknown) => Node } };
  vm.runInNewContext(component, {
    module, exports: module.exports, Error, TextEncoder,
    window: { folder: { importPreset, command, getState: async () => state } },
    require(name: string) {
      const imports: Record<string, unknown> = {
        "./NamedSelect": { NamedSelect: "Select", namedListbox: () => undefined },
        react, "react/jsx-runtime": { jsx, jsxs: jsx },
        antd: Object.fromEntries(["Alert", "Button", "Input", "InputNumber", "Modal", "Select"].map((name) => [name, name])),
        "@ant-design/icons": {}, "../format": format, "../tagDuplicates": tagDuplicates,
        "../keyboard": keyboard,
        "../i18n": { useI18n: () => ({ t: (key: string) => key, locale: "en" }), translateBackend: (value: string) => value },
      };
      assert.ok(Object.hasOwn(imports, name), name);
      return imports[name];
    },
  });
  let tree: Node;
  function find(type: string, label?: string, node: Node = tree): Node | undefined {
    if (!node || typeof node !== "object") return;
    if (node.type === type && (!label || node.props.children === label || node.props.title === label || node.props["aria-label"] === label || node.props.id === label)) return node;
    for (const child of [node.props?.children, node.props?.footer].flat(Infinity)) {
      if (!child || typeof child !== "object") continue;
      const found = find(type, label, child); if (found) return found;
    }
  }
  let state = { dimensions: [{id:"category",name:"Category",order:0},{id:"shot",name:"Shot",order:1}], rules: [] as TagRule[], rulesRevision: "1", projectGeneration: 1 };
  function render(next?: Partial<typeof state>) {
    state = { ...state, ...next };
    index = 0;
    tree = module.exports.RulesDialog({
      state,
      nativeAction: <T>(action: () => Promise<T>) => action(), onModalChange() {},
    });
  }
  function type(value: string) { find("Input", "rules-test-name")!.props.onChange({ target: { value } }); render(); }
  render();
  return { type, render, find, name: () => find("Input", "rules-test-name")!.props.value,
    import: () => { find("Button", "导入标签预设…")!.props.onClick(); render(); } };
}

test("tag name limit counts UTF-8 bytes and preserves an oversized editable draft", () => {
  const view = mount(async () => false);
  for (const limit of ["A".repeat(512), "镜".repeat(170) + "AB", "🎥".repeat(128)]) {
    view.type(limit + "X");
    assert.equal(view.name(), limit + "X");
    assert.equal(view.find("Input", "rules-test-name")!.props["aria-invalid"], true);
    assert.equal(view.find("Button", "保存标签")!.props.disabled, true);
    view.type(limit);
    assert.equal(view.find("Input", "rules-test-name")!.props["aria-invalid"], undefined);
    assert.equal(view.find("Button", "保存标签")!.props.disabled, false);
  }
});

test("cancelled and failed preset pickers preserve unsaved tag edits; successful imports reset them", async () => {
  for (const outcome of [false, new Error("Invalid preset"), true]) {
    const view = mount(async () => { if (outcome instanceof Error) throw outcome; return outcome; });
    view.type("Unsaved category");
    view.import();
    await new Promise<void>((resolve) => setImmediate(resolve));
    view.render();
    assert.equal(view.name(), outcome === true ? "" : "Unsaved category");
    if (outcome instanceof Error) assert.equal(view.find("Alert")!.props.title, "Invalid preset");
  }
});

test("a preset import does not clear a newer edit made while the picker is pending", async () => {
  let complete!: (applied: boolean) => void;
  const view = mount(() => new Promise<boolean>((resolve) => { complete = resolve; }));
  view.type("Original draft");
  view.import();
  view.type("Newer draft");
  complete(true);
  await new Promise<void>((resolve) => setImmediate(resolve));
  view.render();
  assert.equal(view.name(), "Newer draft");
});

test("dimension rename keeps the revision from edit start and retains a rejected draft", async () => {
  const commands: any[] = [];
  const view = mount(async () => false, async (command) => {
    commands.push(command);
    throw new Error("Rules changed; reload before saving");
  });
  view.find("Select", "Edit dimension")!.props.onChange("category");
  view.render();
  view.find("Input", "Dimension name")!.props.onChange({ target: { value: "My sport" } });
  view.render({ rulesRevision: "2", dimensions: [{ id: "category", name: "Collaborator's sport", order: 5 }] });
  view.find("Button", "保存")!.props.onClick();
  await new Promise<void>((resolve) => setImmediate(resolve));
  view.render();
  assert.equal(commands.length, 1);
  assert.equal(commands[0].id, "category");
  assert.equal(commands[0].name, "My sport");
  assert.equal(commands[0].expectedRevision, "1");
  assert.equal(commands[0].order, 0);
  assert.equal(view.find("Input", "Dimension name")!.props.value, "My sport");
  assert.equal(view.find("Alert")!.props.title, "Rules changed; reload before saving");
});

test("retained tag edits and deletion confirmations keep their original rule revision", async () => {
  const commands: any[] = [];
  const view = mount(async () => false, async (command) => {
    commands.push(command);
    throw new Error("Rules changed; reload before saving");
  });
  const rule: TagRule = { id: 1, tree: "category", parent: null, name: "Original", shortcut: "A", order: 0, ignoreShortMedia: null };
  view.render({ rules: [rule] });
  view.find("button")!.props.onClick();
  view.render();
  view.type("Retained draft");
  view.render({ rulesRevision: "2", rules: [{ ...rule, name: "Changed elsewhere" }] });
  view.find("Button", "保存标签")!.props.onClick();
  await new Promise<void>((resolve) => setImmediate(resolve));
  view.render();
  assert.equal(commands[0].expectedRevision, "1");
  assert.equal(view.name(), "Retained draft");
  view.find("Button", "删除此标签及子级")!.props.onClick();
  view.render({ rulesRevision: "3" });
  view.find("Modal", "删除此标签及子级")!.props.onOk();
  await new Promise<void>((resolve) => setImmediate(resolve));
  view.render();
  assert.equal(commands[1].type, "delete_rule");
  assert.equal(commands[1].expectedRevision, "1");
  assert.equal(view.name(), "Retained draft");
  assert.equal(view.find("Modal", "删除此标签及子级")!.props.open, true);
});

test("shortcut capture records Cmd+A; Esc clears it without closing Tag Settings", () => {
  const view = mount(async () => false);
  const input = () => view.find("Input", "rules-test-shortcut")!;
  assert.equal(input().props.readOnly, true);
  const press = (key: string, code: string, metaKey = false) => {
    let prevented = false;
    let stopped = false;
    input().props.onKeyDown({
      key, repeat: false,
      nativeEvent: { key, code, metaKey, ctrlKey: false, altKey: false, shiftKey: false, isComposing: false, repeat: false, defaultPrevented: false },
      preventDefault() { prevented = true; }, stopPropagation() { stopped = true; },
    });
    view.render();
    assert.equal(prevented, true);
    assert.equal(stopped, true);
  };
  press("a", "KeyA", true);
  assert.equal(input().props.value, "Cmd+A");
  press("Escape", "Escape");
  assert.equal(input().props.value, "");
});

test("simultaneous ordinary keys form one chord and blur saves the valid tag", async () => {
  const commands: any[] = [];
  const view = mount(async () => false, async (value) => { commands.push(value); });
  view.type("Wedding");
  const input = () => view.find("Input", "rules-test-shortcut")!;
  const press = (key: string) => {
    input().props.onKeyDown({ key, repeat: false,
      nativeEvent: { key, code: `Key${key.toUpperCase()}`, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, isComposing: false, repeat: false },
      preventDefault() {}, stopPropagation() {},
    });
    view.render();
  };
  input().props.onFocus();
  press("b");
  press("a");
  assert.equal(input().props.value, "A+B");
  input().props.onBlur({ relatedTarget: null });
  await new Promise<void>((resolve) => setImmediate(resolve));
  assert.equal(commands.length, 1);
  assert.equal(commands[0].rule.shortcut, "A+B");
  assert.equal(commands[0].rule.name, "Wedding");
});

test("same-dimension conflicts block save; another dimension may share the key", () => {
  const view = mount(async () => false);
  const rule: TagRule = { id: 1, tree: "category", parent: null, name: "Wedding", shortcut: "A", order: 0, ignoreShortMedia: null };
  view.render({ rules: [rule] });
  view.type("Travel");
  const input = () => view.find("Input", "rules-test-shortcut")!;
  input().props.onKeyDown({ key: "a", repeat: false,
    nativeEvent: { key: "a", code: "KeyA", metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, isComposing: false, repeat: false, defaultPrevented: false },
    preventDefault() {}, stopPropagation() {},
  });
  view.render();
  assert.equal(input().props.status, "error");
  assert.equal(view.find("Button", "保存标签")!.props.disabled, true);
  view.find("Select", "rules-test-tree")!.props.onChange("shot");
  view.render();
  assert.equal(input().props.status, "error");
  assert.equal(view.find("Button", "保存标签")!.props.disabled, false);
});
