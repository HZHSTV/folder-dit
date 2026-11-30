import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import { transformSync } from "esbuild";
import * as keyboard from "../renderer/keyboard";

test("chords survive playback snapshots, stay in visible panes and can repeat after focus advances", () => {
  const source = readFileSync(new URL("../renderer/useKeyboard.ts", import.meta.url), "utf8");
  const compiled = transformSync(source, { loader: "ts", format: "cjs", target: "es2022" }).code;
  const listeners = new Map<string, (event: any) => void>();
  const sent: unknown[] = [];
  const module = { exports: {} as { useKeyboard: (...args: any[]) => void } };
  let chordRef: { current: unknown } | undefined;
  let effectIndex = 0;
  const previousDeps: unknown[][] = [];
  class TestElement {
    dataset = {};
    constructor(private selector: string) {}
    closest(selectors: string) { return selectors.split(", ").includes(this.selector) ? this : null; }
  }
  vm.runInNewContext(compiled, {
    module, exports: module.exports,
    window: {
      addEventListener(name: string, listener: (event: any) => void) { listeners.set(name, listener); },
      removeEventListener() {},
    },
    HTMLElement: TestElement, HTMLInputElement: class extends TestElement {},
    require(name: string) {
      if (name === "react") return {
        useRef: (initial: unknown) => chordRef ??= { current: initial },
        useEffect(effect: () => void, deps: unknown[]) {
          const previous = previousDeps[effectIndex];
          previousDeps[effectIndex++] = deps;
          if (!previous || deps.some((dep, index) => dep !== previous[index])) effect();
        },
      };
      if (name === "./keyboard") return keyboard;
      throw new Error(name);
    },
  });
  const rule = (id: number, shortcut: string, tree = "category") => ({ id, tree, shortcut });
  const state = {
    rules: [rule(1, "A"), rule(2, "B"), rule(3, "A+B"), rule(4, "A+B", "shot"), rule(5, "A+B", "hidden"), rule(6, "Shift+F"), rule(7, "Ctrl+G")],
    items: [], selected: null, preferences: { playbackMode: "clip" },
    sourceTape: { segments: [] }, preview: { playing: false, duration: null },
  };
  const render = (active: string, repeat?: {key: string; tree: string}, characterTagShortcuts = true) => {
    effectIndex = 0;
    module.exports.useKeyboard({...state}, false, (command: unknown) => { sent.push(command); }, true, {
      active, repeat, panes: [{id: "category"}, {id: "shot"}, {id: "dimension:3"}],
      toggleLabels: (ids: number[], tree: string, key: string) => sent.push({ids, tree, key}),
    }, characterTagShortcuts);
  };
  render("category");
  const event = (key: string) => ({
    key: key.toLowerCase(), code: `Key${key}`, target: null,
    ctrlKey: false, altKey: false, shiftKey: false, metaKey: false,
    repeat: false, isComposing: false, defaultPrevented: false,
    preventDefault() {},
  });
  const down = (evt: any) => listeners.get("keydown")!(evt);
  const up = (evt: any) => listeners.get("keyup")!(evt);
  down(event("B"));
  assert.deepEqual(sent, []);
  render("category"); // a playback poll between chord keys
  down(event("A"));
  assert.deepEqual(JSON.parse(JSON.stringify(sent)), [{ ids: [3, 4], tree: "category", key: "A+B" }]);
  up(event("B")); up(event("A"));
  down(event("B")); up(event("B"));
  assert.deepEqual(JSON.parse(JSON.stringify(sent)), [{ ids: [3, 4], tree: "category", key: "A+B" }, { ids: [2], tree: "category", key: "B" }]);
  render("dimension:3", {key: "A+B", tree: "category"});
  down(event("A")); down(event("B"));
  assert.deepEqual(JSON.parse(JSON.stringify(sent.at(-1))), { ids: [3, 4], tree: "category", key: "A+B" });
  up(event("A")); up(event("B"));
  render("dimension:3"); // a deliberate pane change drops the repeat binding
  const count = sent.length;
  down(event("A")); down(event("B"));
  assert.equal(sent.length, count);
  render("category", {key: "A+B", tree: "shot"}, false);
  down(event("A")); down(event("B")); up(event("A")); up(event("B"));
  down({...event("F"), shiftKey: true}); up(event("F"));
  assert.equal(sent.length, count);
  down({...event("G"), ctrlKey: true}); up(event("G"));
  assert.deepEqual(JSON.parse(JSON.stringify(sent.at(-1))), { ids: [7], tree: "category", key: "Ctrl+G" });

  // Enter belongs to workspace links and tabs, including inside the Preview page.
  for (const selector of ['a[href]', '[role="tab"]']) {
    down({...event("Enter"), key: "Enter", code: "Enter", target: new TestElement(selector)});
  }
  assert.equal(sent.length, count + 1);
});
