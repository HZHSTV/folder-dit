import type { Command, TagRule } from "../shared/protocol";

type KeyInput = Pick<
  KeyboardEvent,
  | "key"
  | "code"
  | "altKey"
  | "ctrlKey"
  | "metaKey"
  | "shiftKey"
  | "repeat"
  | "isComposing"
  | "defaultPrevented"
>;
export interface KeyboardContext {
  blocked: boolean;
  timeline: boolean;
  button: boolean;
  video: boolean;
  tapePlayable?: boolean;
  playing: boolean;
  shortcuts: ReadonlySet<string>;
}
export interface KeyboardAction {
  /** Null consumes a browser key without issuing an app command (e.g. held Space). */
  command: Command | null;
}

/** Match captured shortcuts to the spelling used by keyboard dispatch. */
export function shortcutCharacter(event: Pick<KeyInput, "key" | "code">): string | null {
  const character = /^[a-z0-9]$/i.test(event.key)
    ? event.key.toUpperCase()
    : /^Digit[0-9]$/.test(event.code)
      ? event.code.slice(-1)
      : /^Key[A-Z]$/.test(event.code)
        ? event.code.slice(-1)
        : null;
  return character;
}

/** Ordinary keys are unordered within one simultaneous chord. */
export function shortcutFromKeys(event: KeyInput, keys: ReadonlySet<string>): string | null {
  if (keys.size === 0) return null;
  const shortcut = `${event.ctrlKey ? "Ctrl+" : ""}${event.altKey ? "Alt+" : ""}${event.shiftKey ? "Shift+" : ""}${event.metaKey ? "Cmd+" : ""}${[...keys].sort().join("+")}`;
  return shortcut.length <= 32 ? shortcut : null;
}

export function shortcutFromKey(event: KeyInput): string | null {
  const character = shortcutCharacter(event);
  return character ? shortcutFromKeys(event, new Set([character])) : null;
}

/** Check whether more ordinary keys can complete a configured chord. */
export function shortcutIsChordPrefix(candidate: string, configured: string): boolean {
  const split = (value: string) => {
    const parts = value.split("+");
    const first = parts.findIndex((part) => /^[A-Z0-9]$/.test(part));
    return { modifiers: parts.slice(0, first).join("+"), keys: parts.slice(first) };
  };
  const current = split(candidate);
  const full = split(configured);
  return current.modifiers === full.modifiers && current.keys.length < full.keys.length
    && current.keys.every((key) => full.keys.includes(key));
}

/** Guests send only explicit permitted actions; generic shortcuts can invoke
 * host-only file operations. Match the controller's built-in key precedence. */
export function guestCommand(
  command: Command,
  context: {
    video: boolean;
    duration: number | null;
    rules: readonly Pick<TagRule, "id" | "shortcut">[];
  },
): Command | null {
  if (command.type === "trash") return null;
  if (command.type !== "shortcut") return command;
  const key = command.key;
  if (
    context.video &&
    context.duration !== null &&
    Number.isFinite(context.duration) &&
    context.duration > 0 &&
    /^(Ctrl|Cmd)\+[IO]$/.test(key)
  ) return { type: "mark", markIn: key.endsWith("+I") };
  if (/^(Ctrl|Cmd)\+R$/.test(key)) return { type: "generate_label" };
  if (/^(Ctrl|Cmd)\+D$/.test(key)) return null;
  const ids = context.rules.filter((entry) => entry.shortcut === key).map((entry) => entry.id);
  if (ids.length === 1) return { type: "apply_tag", id: ids[0]! };
  return ids.length > 1 ? { type: "apply_tags", ids } : null;
}

/** Browser defaults are consumed only for keys owned by the selected media/app. */
export function keyboardAction(
  event: KeyInput,
  context: KeyboardContext,
): KeyboardAction | null {
  if (context.blocked || event.isComposing || event.defaultPrevented)
    return null;
  const unmodified =
    !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey;
  if (context.button && unmodified && (event.code === "Space" || event.key === "Enter")) return null;
  if ((context.video || context.tapePlayable) && unmodified && event.code === "Space") {
    return { command: event.repeat ? null : { type: "toggle_playback" } };
  }
  if (
    context.video &&
    unmodified &&
    ["ArrowLeft", "ArrowRight"].includes(event.key)
  ) {
    return {
      command: context.playing
        ? null
        : { type: "step", forward: event.key === "ArrowRight" },
    };
  }
  if (event.repeat) return null;
  const key = shortcutFromKey(event);
  if (key) {
    return /^(Ctrl|Cmd)\+[RDIO]$/.test(key) || context.shortcuts.has(key)
      ? { command: { type: "shortcut", key } }
      : null;
  }
  if (
    context.timeline ||
    event.altKey ||
    event.ctrlKey ||
    event.metaKey ||
    (context.button && event.key === "Enter")
  )
    return null;
  if (["ArrowDown", "ArrowUp", "Enter"].includes(event.key)) {
    return {
      command: {
        type: "navigate",
        forward:
          event.key === "ArrowDown" ||
          (event.key === "Enter" && !event.shiftKey),
      },
    };
  }
  return null;
}
