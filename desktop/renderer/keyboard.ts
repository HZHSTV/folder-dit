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
  const rule = context.rules.find((entry) => entry.shortcut === key);
  return rule ? { type: "apply_tag", id: rule.id } : null;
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
  // Shift+digits and macOS Option+letters produce symbols in event.key.
  // Preserve their base key for the configured modifier shortcuts.
  const character = /^[a-z0-9]$/i.test(event.key)
    ? event.key.toUpperCase()
    : /^Digit[0-9]$/.test(event.code)
      ? event.code.slice(-1)
      : event.altKey && /^Key[A-Z]$/.test(event.code)
        ? event.code.slice(-1)
        : null;
  if (character) {
    const key = `${event.ctrlKey ? "Ctrl+" : ""}${event.altKey ? "Alt+" : ""}${event.shiftKey ? "Shift+" : ""}${event.metaKey ? "Cmd+" : ""}${character}`;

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
