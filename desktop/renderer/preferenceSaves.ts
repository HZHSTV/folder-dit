import type { Command } from "../shared/protocol";

export type PreferenceCommand = Extract<Command, {
  type: "language" | "appearance" | "fullscreen_default" | "autoplay" | "idle_render" | "idle_delay";
}>;
export type SavePreference = (command: PreferenceCommand) => Promise<boolean>;

/** Refuse overlapping preference edits before React can disable the controls.
 * The caller keeps a refused draft and may explicitly retry after the reply.
 * Commands retain the transport's original project, selection and revision. */
export function createPreferenceSaver(
  send: (command: PreferenceCommand) => Promise<void>,
  onPending: (pending: boolean) => void,
): SavePreference {
  let pending = false;
  return async (command) => {
    if (pending) return false;
    pending = true;
    onPending(true);
    try {
      await send(command);
      return true;
    } finally {
      pending = false;
      onPending(false);
    }
  };
}
