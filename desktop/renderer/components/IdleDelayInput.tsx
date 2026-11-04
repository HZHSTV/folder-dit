import { useRef, useState } from "react";
import { InputNumber } from "antd";
import type { Run } from "../useBackend";
import type { SavePreference } from "../preferenceSaves";

/** A number being typed is a draft, not a sequence of project mutations. */
export function IdleDelayInput({ label, disabled, busy, seconds, run, save }: {
  label: string;
  disabled: boolean;
  busy: boolean;
  seconds: number;
  run: Run;
  save: SavePreference;
}) {
  const [draft, setDraft] = useState<{ value: number | null } | null>(null);
  const [saving, setSaving] = useState(false);
  const pending = useRef(false);

  function commit() {
    if (pending.current || busy) return;
    const value = draft?.value;
    if (disabled || typeof value !== "number" || !Number.isInteger(value)
      || value < 5 || value > 3600 || value === seconds) {
      setDraft(null);
      return;
    }
    // Guard synchronously: Enter and the following blur must save only once.
    pending.current = true;
    setSaving(true);
    void run(async () => {
      try {
        if (await save({ type: "idle_delay", seconds: value })) setDraft(null);
      } finally {
        pending.current = false;
        setSaving(false);
      }
    });
  }

  return <InputNumber aria-label={label} min={5} max={3600} precision={0} step={1}
    disabled={disabled || busy || saving} value={draft ? draft.value : seconds}
    onChange={(value) => setDraft({ value })}
    onBlur={commit}
    onPressEnter={(event) => { event.preventDefault(); commit(); }} />;
}
