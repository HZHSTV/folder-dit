import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import { transformSync } from "esbuild";
import * as keyboard from "../renderer/keyboard";

test("a chord waits for both ordinary keys in either order without firing singles", () => {
  const source = readFileSync(new URL("../renderer/useKeyboard.ts", import.meta.url), "utf8");
  const compiled = transformSync(source, { loader: "ts", format: "cjs", target: "es2022" }).code;
  const listeners = new Map<string, (event: any) => void>();
  const sent: unknown[] = [];
  const module = { exports: {} as { useKeyboard: (...args: any[]) => void } };
  vm.runInNewContext(compiled, {
    module, exports: module.exports,
    window: {
      addEventListener(name: string, listener: (event: any) => void) { listeners.set(name, listener); },
      removeEventListener() {},
    },
    HTMLElement: class {}, HTMLInputElement: class {},
    require(name: string) {
      if (name === "react") return { useEffect: (effect: () => void) => effect() };
      if (name === "./keyboard") return keyboard;
      throw new Error(name);
    },
  });
  const rule = (id: number, shortcut: string) => ({ id, tree: "category", shortcut });
  const state = {
    rules: [rule(1, "A"), rule(2, "B"), rule(3, "A+B")],
    items: [], selected: null, preferences: { playbackMode: "clip" },
    sourceTape: { segments: [] }, preview: { playing: false, duration: null },
  };
  module.exports.useKeyboard(state, false, (command: unknown) => { sent.push(command); }, true, "category");
  const event = (key: string) => ({
    key: key.toLowerCase(), code: `Key${key}`, target: null,
    ctrlKey: false, altKey: false, shiftKey: false, metaKey: false,
    repeat: false, isComposing: false, defaultPrevented: false,
    preventDefault() {},
  });
  const down = listeners.get("keydown")!;
  const up = listeners.get("keyup")!;
  down(event("B"));
  assert.deepEqual(sent, []);
  down(event("A"));
  assert.deepEqual(JSON.parse(JSON.stringify(sent)), [{ type: "apply_tag", id: 3 }]);
  up(event("B")); up(event("A"));
  down(event("B")); up(event("B"));
  assert.deepEqual(JSON.parse(JSON.stringify(sent)), [{ type: "apply_tag", id: 3 }, { type: "apply_tag", id: 2 }]);
});
