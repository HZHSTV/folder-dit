import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import { transformSync } from "esbuild";
import * as format from "../renderer/format";
import * as tagDuplicates from "../renderer/tagDuplicates";

const component = transformSync(readFileSync(new URL("../renderer/components/RulesDialog.tsx", import.meta.url), "utf8"), {
  loader: "tsx", format: "cjs", jsx: "automatic", target: "es2022",
}).code;
type Node = { type: string; props: Record<string, any> };

// Run the actual dialog handlers with controlled hook commits and native-picker
// completion, without opening a real system dialog in the test runner.
function mount(importPreset: () => Promise<boolean>) {
  const slots: any[] = [];
  let index = 0;
  const react = {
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
    module, exports: module.exports, Error,
    window: { folder: { importPreset } },
    require(name: string) {
      const imports: Record<string, unknown> = {
        react, "react/jsx-runtime": { jsx, jsxs: jsx },
        antd: Object.fromEntries(["Alert", "Button", "Input", "InputNumber", "Modal", "Select"].map((name) => [name, name])),
        "@ant-design/icons": {}, "../format": format, "../tagDuplicates": tagDuplicates,
        "../i18n": { useI18n: () => ({ t: (key: string) => key, locale: "en" }), translateBackend: (value: string) => value },
      };
      assert.ok(Object.hasOwn(imports, name), name);
      return imports[name];
    },
  });
  let tree: Node;
  function find(type: string, label?: string, node: Node = tree): Node | undefined {
    if (!node || typeof node !== "object") return;
    if (node.type === type && (!label || node.props.children === label || node.props["aria-label"] === label)) return node;
    for (const child of [node.props?.children, node.props?.footer].flat(Infinity)) {
      if (!child || typeof child !== "object") continue;
      const found = find(type, label, child); if (found) return found;
    }
  }
  function render() {
    index = 0;
    tree = module.exports.RulesDialog({
      state: { dimensions: [{id:"category",name:"Category",order:0},{id:"shot",name:"Shot",order:1}], rules: [], rulesRevision: "1", projectGeneration: 1 },
      nativeAction: <T>(action: () => Promise<T>) => action(), close() {},
    });
  }
  function type(value: string) { find("Input", "Label name")!.props.onChange({ target: { value } }); render(); }
  render();
  return { type, render, find, name: () => find("Input", "Label name")!.props.value,
    import: () => { find("Button", "导入标签预设…")!.props.onClick(); render(); } };
}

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
