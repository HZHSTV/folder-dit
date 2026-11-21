import assert from "node:assert/strict";
import test from "node:test";
import { guestCommand, keyboardAction, shortcutFromKey, shortcutFromKeys, shortcutIsChordPrefix, type KeyboardContext } from "../renderer/keyboard";

const context: KeyboardContext = {
  blocked: false,
  timeline: false,
  button: false,
  video: true,
  playing: false,
  shortcuts: new Set(["Shift+1", "Alt+A", "Ctrl+Alt+Shift+Cmd+A", "A", "I"]),
};
const key = (value: string, changes: Partial<KeyboardEvent> = {}) => ({
  key: value,
  code:
    value === " "
      ? "Space"
      : /^[a-z]$/i.test(value)
        ? `Key${value.toUpperCase()}`
        : value,
  altKey: false,
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  repeat: false,
  isComposing: false,
  defaultPrevented: false,
  ...changes,
});

test("captured modifier shortcuts match dispatched key spelling", () => {
  assert.equal(shortcutFromKey(key("a", { metaKey: true })), "Cmd+A");
  assert.equal(shortcutFromKey(key("!", { code: "Digit1", shiftKey: true })), "Shift+1");
  assert.equal(shortcutFromKey(key("å", { code: "KeyA", altKey: true })), "Alt+A");
  assert.equal(shortcutFromKey(key("Shift")), null);
  assert.equal(shortcutFromKeys(key("b", { ctrlKey: true }), new Set(["B", "A"])), "Ctrl+A+B");
  assert.equal(shortcutFromKeys(key("a"), new Set("ABCDEFGHIJKLMNOPQ")), null);
  assert.equal(shortcutIsChordPrefix("B", "A+B"), true);
  assert.equal(shortcutIsChordPrefix("Ctrl+B", "Ctrl+A+B"), true);
  assert.equal(shortcutIsChordPrefix("Alt+B", "Ctrl+A+B"), false);
});

test("Space toggles once including timeline focus; buttons retain native activation", () => {
  assert.deepEqual(keyboardAction(key(" "), { ...context, timeline: true }), {
    command: { type: "toggle_playback" },
  });
  assert.deepEqual(
    keyboardAction(key(" ", { repeat: true }), context),
    { command: null },
  );
  assert.equal(keyboardAction(key(" "), { ...context, button: true }), null);
  assert.equal(keyboardAction(key(" ", { repeat: true }), { ...context, button: true }), null);
  assert.equal(keyboardAction(key(" ", { ctrlKey: true }), context), null);
  assert.equal(keyboardAction(key(" "), { ...context, video: false }), null);
});

test("paused arrows repeat exact backend steps; playing arrows cannot trigger native slider seeks", () => {
  assert.deepEqual(
    keyboardAction(key("ArrowLeft", { repeat: true }), {
      ...context,
      timeline: true,
    }),
    { command: { type: "step", forward: false } },
  );
  assert.deepEqual(keyboardAction(key("ArrowRight"), context), {
    command: { type: "step", forward: true },
  });
  assert.deepEqual(
    keyboardAction(key("ArrowRight"), {
      ...context,
      timeline: true,
      playing: true,
    }),
    { command: null },
  );
  assert.equal(
    keyboardAction(key("ArrowRight", { shiftKey: true }), context),
    null,
  );
});

test("Source Tape can start from a non-video selection without sending invalid frame steps", () => {
  const tape = { ...context, video: false, tapePlayable: true, timeline: true };
  assert.deepEqual(keyboardAction(key(" "), tape), { command: { type: "toggle_playback" } });
  assert.equal(keyboardAction(key("ArrowRight"), tape), null);
  assert.equal(keyboardAction(key("ArrowLeft"), tape), null);
});

test("text fields, dialogs, IME composition, and already-handled events retain their input", () => {
  for (const value of [" ", "ArrowLeft", "r", "d", "i", "a", "Enter"]) {
    assert.equal(
      keyboardAction(key(value), { ...context, blocked: true }),
      null,
      value,
    );
    assert.equal(
      keyboardAction(key(value, { isComposing: true }), context),
      null,
      value,
    );
    assert.equal(
      keyboardAction(key(value, { defaultPrevented: true }), context),
      null,
      value,
    );
  }
});

test("timeline supports modified range commands and scoped labels without navigation", () => {
  const focused = { ...context, timeline: true };
  for (const letter of ["i", "o"]) {
    assert.deepEqual(keyboardAction(key(letter, { ctrlKey: true }), focused), { command: { type: "shortcut", key: `Ctrl+${letter.toUpperCase()}` } });
    if (letter === "i") assert.deepEqual(keyboardAction(key(letter), focused), { command: { type: "shortcut", key: "I" } });
    else assert.equal(keyboardAction(key(letter), focused), null);
  }
  assert.deepEqual(keyboardAction(key("a"), focused), { command: { type: "shortcut", key: "A" } });
  for (const value of ["r", "d", "ArrowDown", "ArrowUp", "Enter"]) assert.equal(keyboardAction(key(value), focused), null, value);
  assert.equal(keyboardAction(key("i", { ctrlKey: true, repeat: true }), focused), null);
});

test("tag shortcuts preserve shifted digits and the established modifier order", () => {
  assert.deepEqual(
    keyboardAction(key("!", { code: "Digit1", shiftKey: true }), context),
    { command: { type: "shortcut", key: "Shift+1" } },
  );
  assert.deepEqual(
    keyboardAction(
      key("A", { ctrlKey: true, altKey: true, shiftKey: true, metaKey: true }),
      context,
    ),
    { command: { type: "shortcut", key: "Ctrl+Alt+Shift+Cmd+A" } },
  );
  assert.deepEqual(
    keyboardAction(key("å", { code: "KeyA", altKey: true }), context),
    { command: { type: "shortcut", key: "Alt+A" } },
  );
  assert.equal(keyboardAction(key("a", { repeat: true }), context), null);
  assert.equal(keyboardAction(key("z"), context), null);
});

test("navigation retains Shift+Enter and leaves focused button activation alone", () => {
  assert.deepEqual(keyboardAction(key("Enter"), context), {
    command: { type: "navigate", forward: true },
  });
  assert.deepEqual(keyboardAction(key("Enter", { shiftKey: true }), context), {
    command: { type: "navigate", forward: false },
  });
  assert.deepEqual(keyboardAction(key("ArrowUp"), context), {
    command: { type: "navigate", forward: false },
  });
  assert.deepEqual(
    keyboardAction(key("ArrowDown"), { ...context, button: true }),
    { command: { type: "navigate", forward: true } },
  );
  assert.equal(
    keyboardAction(key("Enter"), { ...context, button: true }),
    null,
  );
});

test("guest built-in shortcuts preserve video range precedence and never invoke Trash", () => {
  const guest = {
    video: true,
    duration: 12,
    rules: [{ id: 1, shortcut: "I" }, { id: 2, shortcut: "O" }, { id: 3, shortcut: "R" }, { id: 4, shortcut: "D" }],
  };
  for (const [key, markIn] of [["Ctrl+I", true], ["Cmd+O", false]] as const) {
    assert.deepEqual(guestCommand({ type: "shortcut", key }, guest), { type: "mark", markIn });
  }
  assert.deepEqual(guestCommand({ type: "shortcut", key: "Cmd+R" }, guest), { type: "generate_label" });
  assert.equal(guestCommand({ type: "shortcut", key: "Ctrl+D" }, guest), null);
  for (const [index, key] of ["I", "O", "R", "D"].entries()) assert.deepEqual(guestCommand({ type: "shortcut", key }, guest), { type: "apply_tag", id: index + 1 });
  assert.equal(guestCommand({ type: "trash" }, guest), null);
  assert.deepEqual(guestCommand({ type: "toggle_playback" }, guest), { type: "toggle_playback" });
  assert.deepEqual(guestCommand({ type: "step", forward: true }, guest), { type: "step", forward: true });
});

test("guest legacy I/O tags remain available when a valid video range is unavailable", () => {
  const guest = { video: true, duration: null as number | null, rules: [{ id: 1, shortcut: "I" }] };
  for (const duration of [null, 0, -1, Number.NaN, Number.POSITIVE_INFINITY]) {
    assert.deepEqual(guestCommand({ type: "shortcut", key: "I" }, { ...guest, duration }), { type: "apply_tag", id: 1 });
  }
  assert.deepEqual(guestCommand({ type: "shortcut", key: "I" }, { ...guest, video: false, duration: 12 }), { type: "apply_tag", id: 1 });
  assert.equal(guestCommand({ type: "shortcut", key: "O" }, guest), null);
});

test("guest tag dispatch uses canonical modifier shortcuts instead of raw browser characters", () => {
  const guest = { video: false, duration: null, rules: [
    { id: 1, shortcut: "Shift+1" },
    { id: 2, shortcut: "Alt+A" },
    { id: 3, shortcut: "Ctrl+Alt+Shift+Cmd+A" },
  ] };
  const events = [
    key("!", { code: "Digit1", shiftKey: true }),
    key("å", { code: "KeyA", altKey: true }),
    key("A", { ctrlKey: true, altKey: true, shiftKey: true, metaKey: true }),
  ];
  events.forEach((event, index) => {
    const action = keyboardAction(event, context);
    assert.ok(action?.command);
    assert.deepEqual(guestCommand(action.command, guest), { type: "apply_tag", id: index + 1 });
  });
});

test("guest shared shortcut sends all matching labels together", () => {
  assert.deepEqual(guestCommand({ type: "shortcut", key: "Cmd+A" }, {
    video: false, duration: null,
    rules: [{ id: 4, shortcut: "Cmd+A" }, { id: 9, shortcut: "Cmd+A" }],
  }), { type: "apply_tags", ids: [4, 9] });
});
