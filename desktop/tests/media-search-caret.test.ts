import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import { transformSync } from "esbuild";
import * as mediaSearch from "../renderer/mediaSearch";
import * as mediaFilters from "../renderer/mediaFilters";
import * as searchSuggestions from "../renderer/searchSuggestions";

// Exercise the real component handlers with controlled hook commits and animation
// frames. Controls are inert JSX nodes; no browser or additional DOM dependency is
// needed to reproduce input arriving between selection and its deferred callback.
const component = transformSync(readFileSync(new URL("../renderer/components/MediaFilters.tsx", import.meta.url), "utf8"), {
  loader: "tsx", format: "cjs", jsx: "automatic", target: "es2022",
}).code;
type Callback = () => void;
type Node = { type: string; props: Record<string, any> };
function mount() {
  const slots: any[] = [];
  const layout: Callback[] = [], passive: Callback[] = [];
  const frames = new Map<number, Callback>();
  let index = 0, frameId = 0;
  const state = { filters: mediaFilters.emptyMediaFilters(), filterRevision: "baseline", rules: [] };
  const native = { value: "", selectionStart: 0, selectionEnd: 0,
    setSelectionRange(start: number, end: number) { this.selectionStart = start; this.selectionEnd = end; } };
  const ref = { input: native, focus() {}, blur() {} };
  const effect = (queue: Callback[]) => (callback: () => void | Callback, deps: unknown[]) => {
    const slot = index++, previous = slots[slot];
    if (!previous || deps.some((value, item) => value !== previous.deps[item])) {
      slots[slot] = { deps, cleanup: previous?.cleanup };
      queue.push(() => { slots[slot].cleanup?.(); slots[slot].cleanup = callback(); });
    }
  };
  const react = {
    useId: () => "search-error",
    useState(initial: any) {
      const slot = index++;
      slots[slot] ??= { value: typeof initial === "function" ? initial() : initial };
      return [slots[slot].value, (value: any) => { slots[slot].value = typeof value === "function" ? value(slots[slot].value) : value; }];
    },
    useRef(initial: unknown) { return slots[index++] ??= { current: initial }; },
    useMemo(factory: () => unknown) { index++; return factory(); },
    useEffect: effect(passive), useLayoutEffect: effect(layout),
  };
  const jsx = (type: string, props: Node["props"]) => ({ type, props });
  const module = { exports: {} as { MediaFilters: (props: { state: unknown }) => Node } };
  vm.runInNewContext(component, {
    module, exports: module.exports,
    require(name: string) {
      const imports: Record<string, unknown> = {
        "./NamedSelect": { NamedSelect: "Select", namedListbox: () => undefined },
        react, "react/jsx-runtime": { jsx, jsxs: jsx },
        antd: Object.fromEntries(["Alert", "AutoComplete", "Button", "Input"].map((name) => [name, name])),
        "@ant-design/icons": {}, "../mediaFilters": mediaFilters, "../mediaSearch": mediaSearch,
        "../searchSuggestions": searchSuggestions, "./SearchChips": { SearchChips: "SearchChips" },
        "../i18n": { useI18n: () => ({ t: (key: string) => key, locale: "en" }), translateBackend: (value: string) => value },
      };
      assert.ok(Object.hasOwn(imports, name), name);
      return imports[name];
    },
    requestAnimationFrame(callback: Callback) { frames.set(++frameId, callback); return frameId; },
    cancelAnimationFrame(id: number) { frames.delete(id); }, document: { activeElement: native },
  });
  let tree: Node;
  function find(type: string, node: Node = tree): Node | undefined {
    if (!node || typeof node !== "object") return;
    if (node.type === type) return node;
    for (const child of [node.props?.children].flat(Infinity)) {
      if (!child || typeof child !== "object") continue;
      const found = find(type, child); if (found) return found;
    }
  }
  function render() {
    index = 0; tree = module.exports.MediaFilters({ state });
    find("Input")!.props.ref.current = ref;
    for (const callback of layout.splice(0)) callback();
    for (const callback of passive.splice(0)) callback();
  }
  function type(value: string) {
    native.value = value; native.setSelectionRange(value.length, value.length);
    find("AutoComplete")!.props.onChange(value); render();
  }
  function choose(label: string) {
    const completion = searchSuggestions.suggestSearch(native.value, native.selectionStart, []).find((item) => item.label === label)!;
    assert.ok(completion, label);
    native.value = completion.value;
    native.setSelectionRange(completion.value.length, completion.value.length);
    // Select calls onChange before onSelect, then restores its input afterward.
    find("AutoComplete")!.props.onChange(completion.value);
    find("AutoComplete")!.props.onSelect(completion.value, { completion }); render();
  }
  function flush() { for (const [id, callback] of [...frames]) { frames.delete(id); callback(); } render(); }
  render();
  return { native, type, choose, render, flush, find, callbacks: () => [...frames.values()] };
}

test("typing before the completion frame keeps the new caret and cancels the old callback", () => {
  const view = mount(); view.type("ty"); view.choose("type:");
  const [oldCallback] = view.callbacks();
  view.type("type:v"); oldCallback(); view.flush();
  assert.equal(view.native.value, "type:v");
  assert.equal(view.native.selectionStart, 6);
});

test("typing before Ant's deferred close preserves the updated qualifier value menu", () => {
  const view = mount(); view.type("ty"); view.choose("type:");
  view.type("type:v");
  view.find("AutoComplete")!.props.onOpenChange(false); view.render(); view.flush();
  assert.equal(view.find("AutoComplete")!.props.open, true);
  assert.equal(view.native.selectionStart, 6);
  view.find("Input")!.props.onKeyDown({ key: "Escape" }); view.render();
  view.find("AutoComplete")!.props.onOpenChange(false); view.render();
  assert.equal(view.find("AutoComplete")!.props.open, false);
});

test("keyboard and pointer caret movement supersede a queued completion", () => {
  for (const intent of ["keyboard", "pointer"]) {
    const view = mount(); view.type("ty"); view.choose("type:");
    const [oldCallback] = view.callbacks();
    const input = view.find("Input")!.props;
    if (intent === "keyboard") input.onKeyDown({ key: "ArrowLeft" });
    else input.onPointerDown?.();
    view.native.setSelectionRange(0, 0); input.onSelect({ currentTarget: view.native });
    view.render(); oldCallback(); view.flush();
    assert.equal(view.native.selectionStart, 0, intent);
  }
});

test("a canceled old frame cannot replace a newer suggestion selection", () => {
  const view = mount(); view.type("ty"); view.choose("type:");
  const [oldCallback] = view.callbacks();
  view.type("dur"); view.choose("duration:");
  oldCallback(); view.flush();
  assert.equal(view.native.value, "duration:");
  assert.equal(view.native.selectionStart, "duration:".length);
  // The expected programmatic select event must not close the next value menu.
  view.find("Input")!.props.onSelect({ currentTarget: view.native }); view.render();
  view.find("AutoComplete")!.props.onOpenChange(false); view.render();
  assert.equal(view.find("AutoComplete")!.props.open, true);
});

test("normal mid-query completion and chip selection still restore their exact ranges", () => {
  const view = mount(); view.type("ty fps:30");
  view.native.setSelectionRange(2, 2);
  view.find("Input")!.props.onSelect({ currentTarget: view.native }); view.render();
  view.choose("type:"); view.flush();
  assert.equal(view.native.value, "type: fps:30");
  assert.equal(view.native.selectionStart, "type:".length);
  view.find("AutoComplete")!.props.onBlur(); view.render();
  view.find("SearchChips")!.props.onEdit(6, 12); view.render(); view.flush();
  assert.equal(view.native.selectionStart, 6);
  assert.equal(view.native.selectionEnd, 12);
});

test("invalid media searches expose the parser error as the field description", () => {
  const view = mount();
  view.type("duration:banana");
  assert.equal(view.find("Input")!.props["aria-invalid"], true);
  assert.equal(view.find("Input")!.props["aria-describedby"], "search-error");
  view.type("duration:10");
  assert.equal(view.find("Input")!.props["aria-describedby"], undefined);
});
