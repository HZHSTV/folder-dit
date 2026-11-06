import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import { transformSync } from "esbuild";
import { armDefaultFullscreen } from "../renderer/useFullscreen";

test("default fullscreen retries silently on one gesture and never after an exit", async () => {
  const target = new EventTarget() as Document;
  let requests = 0;
  let completed = 0;
  const stop = armDefaultFullscreen(target, async () => ++requests > 1, () => { completed++; });
  await Promise.resolve();
  assert.equal(requests, 1);
  target.dispatchEvent(Object.assign(new Event("keydown"), { key: "Escape" }));
  assert.equal(requests, 1);
  target.dispatchEvent(new Event("pointerup"));
  assert.equal(requests, 2);
  assert.equal(completed, 1);
  target.dispatchEvent(new Event("pointerup"));
  assert.equal(requests, 2);
  stop();
});

test("disabling default fullscreen cancels retries even with a pending initial request", async () => {
  const target = new EventTarget() as Document;
  let resolve!: (value: boolean) => void;
  let requests = 0;
  const stop = armDefaultFullscreen(target, () => { requests++; return new Promise<boolean>((done) => { resolve = done; }); }, () => {});
  stop();
  resolve(false);
  await Promise.resolve();
  target.dispatchEvent(new Event("pointerup"));
  assert.equal(requests, 1);
});

test("a manual fullscreen button owns its gesture without an automatic toggle", async () => {
  const target = new EventTarget() as Document;
  let requests = 0;
  let complete = 0;
  const stop = armDefaultFullscreen(target, async () => { requests++; return false; }, () => { complete++; });
  await Promise.resolve();
  const event = new Event("pointerup");
  Object.defineProperty(event, "target", { value: { closest: () => ({}) } });
  target.dispatchEvent(event);
  assert.equal(requests, 1);
  assert.equal(complete, 1);
  stop();
});

test("a successful startup request disarms the fallback gesture", async () => {
  const target = new EventTarget() as Document;
  let requests = 0;
  let complete = 0;
  const stop = armDefaultFullscreen(target, async () => { requests++; return true; }, () => { complete++; });
  await Promise.resolve();
  target.dispatchEvent(new Event("pointerup"));
  assert.equal(requests, 1);
  assert.equal(complete, 1);
  stop();
});

test("first gestures and manual toggles can enter while the startup request is pending", async () => {
  const code = transformSync(readFileSync(new URL("../renderer/useFullscreen.ts", import.meta.url), "utf8"), {
    loader: "ts", format: "cjs", target: "es2022",
  }).code;
  for (const manual of [false, true]) {
    const effects: (() => void | (() => void))[] = [];
    let requests = 0;
    let rejectStartup!: (error: Error) => void;
    const target = Object.assign(new EventTarget(), {
      fullscreenEnabled: true, fullscreenElement: null as object | null,
      documentElement: { requestFullscreen: async () => {
        requests++;
        if (requests === 1) return new Promise<void>((_, reject) => { rejectStartup = reject; });
        target.fullscreenElement = target.documentElement;
        target.dispatchEvent(new Event("fullscreenchange"));
      } },
      exitFullscreen: async () => { target.fullscreenElement = null; },
    });
    const module = { exports: {} as { useFullscreen: (enabled: boolean) => { toggle: () => Promise<void> } } };
    vm.runInNewContext(code, {
      module, exports: module.exports, document: target,
      require(name: string) {
        assert.equal(name, "react");
        return {
          useRef: (current: unknown) => ({ current }),
          useState: (value: unknown) => [value, () => {}],
          useEffect: (callback: () => void) => { effects.push(callback); },
        };
      },
    });
    const hook = module.exports.useFullscreen(true);
    const cleanups = effects.map((effect) => effect());
    assert.equal(requests, 1);
    const gesture = new Event("pointerup");
    if (manual) Object.defineProperty(gesture, "target", { value: { closest: () => ({}) } });
    target.dispatchEvent(gesture);
    if (manual) await hook.toggle();
    assert.equal(requests, 2, `manual = ${manual}`);
    assert.equal(target.fullscreenElement, target.documentElement);
    rejectStartup(new Error("No startup activation"));
    await new Promise<void>((resolve) => setImmediate(resolve));
    await hook.toggle();
    target.dispatchEvent(new Event("pointerup"));
    assert.equal(target.fullscreenElement, null);
    assert.equal(requests, 2);
    cleanups.forEach((cleanup) => cleanup?.());
  }
});
