import { useEffect } from "react";
import type { AppState } from "../shared/protocol";
import type { Send } from "./useBackend";
import { guestCommand, keyboardAction } from "./keyboard";

export function useKeyboard(
  state: AppState | null,
  dialogOpen: boolean,
  send: Send,
  isHost = true,
) {
  useEffect(() => {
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
      const action = keyboardAction(event, {
        blocked: dialogOpen || textFocus,
        timeline,
        button:
          Boolean(target?.closest('button, [role="button"]')) &&
          !Boolean(target?.closest(".media-row")),
        video,
        tapePlayable: state.preferences.playbackMode === "source_tape" && state.sourceTape.segments.length > 0,
        playing: state.preview.playing,
        shortcuts: new Set(
          state.rules.flatMap((rule) => (rule.shortcut ? [rule.shortcut] : [])),
        ),
      });
      if (!action) return;
      event.preventDefault();
      if (action.command) {
        const command = isHost ? action.command : guestCommand(action.command, {
          video,
          duration: state.preview.duration,
          rules: state.rules,
        });
        if (command) void send(command);
      }
    };
    window.addEventListener("keydown", listener);
    return () => window.removeEventListener("keydown", listener);
  }, [state, dialogOpen, send, isHost]);
}
