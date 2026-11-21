import { useEffect } from "react";
import type { AppState, TagTree } from "../shared/protocol";
import type { Send } from "./useBackend";
import { guestCommand, keyboardAction, shortcutCharacter, shortcutFromKeys, shortcutIsChordPrefix } from "./keyboard";

export function useKeyboard(
  state: AppState | null,
  dialogOpen: boolean,
  send: Send,
  isHost = true,
  activeDimension: TagTree = "category",
) {
  useEffect(() => {
    const held = new Set<string>();
    let pending: string | null = null;
    let chordFired = false;
    const activeShortcuts = new Set(state?.rules.filter((rule) => rule.tree === activeDimension)
      .flatMap((rule) => rule.shortcut ? [rule.shortcut] : []) ?? []);
    const sendShortcut = (shortcut: string) => {
      if (!state) return;
      const ids = state.rules.filter((rule) => rule.shortcut === shortcut).map((rule) => rule.id);
      const resolved = ids.length > 1
        ? { type: "apply_tags" as const, ids }
        : { type: "apply_tag" as const, id: ids[0]! };
      if (ids.length) void send(resolved);
    };
    const listener = (event: KeyboardEvent) => {
      if (!state) return;
      const target = event.target instanceof HTMLElement ? event.target : null;
      const timeline = target?.dataset.timeline === "true";
      const video = state.items.find((item) => item.index === state.selected)?.mediaType === "video";
      const textFocus = Boolean(
        target?.closest(
          // Native disclosures own Space/Enter as well as form/menu controls.
          '[role="separator"], .ant-splitter-bar, summary, textarea, select, [contenteditable="true"], .ant-select, [role="dialog"], [role="menu"]',
        ) ||
          (target instanceof HTMLInputElement && !timeline),
      );
      const blocked = dialogOpen || textFocus;
      const character = shortcutCharacter(event);
      if (!blocked && !event.isComposing && !event.defaultPrevented && character && !event.repeat) {
        held.add(character);
        const candidate = shortcutFromKeys(event, held);
        if (candidate && !/^(Ctrl|Cmd)\+[RDIO]$/.test(candidate)) {
          const longer = [...activeShortcuts].some((key) => shortcutIsChordPrefix(candidate, key));
          if (longer || (held.size > 1 && activeShortcuts.has(candidate))) {
            event.preventDefault();
            if (!chordFired) {
              if (longer) pending = activeShortcuts.has(candidate) ? candidate : null;
              else { pending = null; chordFired = true; sendShortcut(candidate); }
            }
            return;
          }
        }
      }
      const action = keyboardAction(event, {
        blocked,
        timeline,
        button:
          Boolean(target?.closest('button, [role="button"]')) &&
          !Boolean(target?.closest(".media-row")),
        video,
        tapePlayable: state.preferences.playbackMode === "source_tape" && state.sourceTape.segments.length > 0,
        playing: state.preview.playing,
        shortcuts: activeShortcuts,
      });
      if (!action) return;
      event.preventDefault();
      if (action.command) {
        const actionCommand = action.command;
        const active = actionCommand.type === "shortcut" && !/^(Ctrl|Cmd)\+[RDIO]$/.test(actionCommand.key)
          && activeShortcuts.has(actionCommand.key);
        const ids = active && actionCommand.type === "shortcut"
          ? state.rules.filter((r) => r.shortcut === actionCommand.key).map((r) => r.id) : [];
        const resolved = ids.length > 1 ? { type: "apply_tags" as const, ids }
          : ids.length === 1 ? { type: "apply_tag" as const, id: ids[0]! } : action.command;
        const command = isHost ? resolved : guestCommand(resolved, {
          video,
          duration: state.preview.duration,
          rules: state.rules.filter((r) => r.tree === activeDimension),
        });
        if (command) void send(command);
      }
    };
    const release = (event: KeyboardEvent) => {
      const character = shortcutCharacter(event);
      if (!character) return;
      if (held.has(character) && pending && !chordFired) sendShortcut(pending);
      held.delete(character);
      pending = null;
      if (held.size === 0) chordFired = false;
    };
    const reset = () => { held.clear(); pending = null; chordFired = false; };
    window.addEventListener("keydown", listener);
    window.addEventListener("keyup", release);
    window.addEventListener("blur", reset);
    return () => { window.removeEventListener("keydown", listener); window.removeEventListener("keyup", release); window.removeEventListener("blur", reset); };
  }, [state, dialogOpen, send, isHost, activeDimension]);
}
