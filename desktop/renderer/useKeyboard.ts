import { useEffect, useRef } from "react";
import type { Classification } from "./classification";
import type { AppState } from "../shared/protocol";
import type { Send } from "./useBackend";
import { guestCommand, keyboardAction, shortcutCharacter, shortcutFromKeys, shortcutIsChordPrefix } from "./keyboard";

export function useKeyboard(
  state: AppState | null,
  dialogOpen: boolean,
  send: Send,
  isHost: boolean,
  classification: Classification,
  characterTagShortcuts = true,
) {
  const chordState = useRef({ held: new Set<string>(), pending: null as string | null, fired: false });
  const paneIds = classification.panes.map((pane) => pane.id).join(",");
  useEffect(() => {
    chordState.current = { held: new Set(), pending: null, fired: false };
  }, [state?.projectGeneration, state?.selected, state?.rulesRevision, dialogOpen, classification.active, paneIds, characterTagShortcuts]);
  useEffect(() => {
    // Polling can replace the state snapshot between the two keys of a chord.
    const chord = chordState.current;
    const held = chord.held;
    const enabled = (shortcut: string) => characterTagShortcuts || /(?:^|\+)(?:Ctrl|Alt|Cmd)\+/.test(shortcut);
    const activeShortcuts = new Set(state?.rules.filter((rule) => rule.tree === classification.active)
      .flatMap((rule) => rule.shortcut && enabled(rule.shortcut) ? [rule.shortcut] : []) ?? []);
    if (classification.repeat && enabled(classification.repeat.key)) activeShortcuts.add(classification.repeat.key);
    const sendShortcut = (shortcut: string) => {
      const tree = classification.repeat?.key === shortcut ? classification.repeat.tree : classification.active;
      if (!state || !tree) return;
      const ids = state.rules.filter((rule) => rule.shortcut === shortcut
        && classification.panes.some((pane) => pane.id === rule.tree)).map((rule) => rule.id);
      if (ids.length) classification.toggleLabels(ids, tree, shortcut);
    };
    const listener = (event: KeyboardEvent) => {
      if (!state) return;
      const target = event.target instanceof HTMLElement ? event.target : null;
      const timeline = target?.dataset.timeline === "true";
      const video = state.items.find((item) => item.index === state.selected)?.mediaType === "video";
      const textFocus = Boolean(
        target?.closest(
          // Native disclosures own Space/Enter as well as form/menu controls.
          'a[href], [role="tab"], [role="separator"], .ant-splitter-bar, summary, textarea, select, [contenteditable="true"], .ant-select, [role="dialog"], [role="menu"]',
        ) ||
          (target instanceof HTMLInputElement && !timeline),
      );
      const blocked = dialogOpen || textFocus;
      if (blocked) { reset(); return; }
      const character = shortcutCharacter(event);
      if (!event.isComposing && !event.defaultPrevented && character && !event.repeat) {
        held.add(character);
        const candidate = shortcutFromKeys(event, held);
        if (candidate && !/^(Ctrl|Cmd)\+[RDIO]$/.test(candidate)) {
          const longer = [...activeShortcuts].some((key) => shortcutIsChordPrefix(candidate, key));
          if (longer || (held.size > 1 && activeShortcuts.has(candidate))) {
            event.preventDefault();
            if (!chord.fired) {
              if (longer) chord.pending = activeShortcuts.has(candidate) ? candidate : null;
              else { chord.pending = null; chord.fired = true; sendShortcut(candidate); }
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
        if (active && actionCommand.type === "shortcut") {
          sendShortcut(actionCommand.key);
          return;
        }
        const command = isHost ? actionCommand : guestCommand(actionCommand, {
          video,
          duration: state.preview.duration,
          rules: [],
        });
        if (command) void send(command);
      }
    };
    const release = (event: KeyboardEvent) => {
      const character = shortcutCharacter(event);
      if (!character) return;
      if (held.has(character) && chord.pending && !chord.fired) sendShortcut(chord.pending);
      held.delete(character);
      chord.pending = null;
      if (held.size === 0) chord.fired = false;
    };
    const reset = () => { held.clear(); chord.pending = null; chord.fired = false; };
    window.addEventListener("keydown", listener);
    window.addEventListener("keyup", release);
    window.addEventListener("blur", reset);
    window.addEventListener("focusin", reset);
    return () => { window.removeEventListener("keydown", listener); window.removeEventListener("keyup", release); window.removeEventListener("blur", reset); window.removeEventListener("focusin", reset); };
  }, [state, dialogOpen, send, isHost, classification, characterTagShortcuts]);
}
