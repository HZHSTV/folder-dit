import assert from "node:assert/strict";
import test from "node:test";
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
