import { useRef, useState } from "react";
import { InputNumber } from "antd";
import type { Run } from "../useBackend";

/** A number being typed is a draft, not a sequence of project mutations. */
export function IdleDelayInput({ label, disabled, seconds, run }: {
  label: string;
  disabled: boolean;
  seconds: number;
  run: Run;
}) {
  const [draft, setDraft] = useState<{ value: number | null } | null>(null);
  const [saving, setSaving] = useState(false);
  const pending = useRef(false);

  function commit() {
    if (pending.current) return;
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
        await window.folder.command({ type: "idle_delay", seconds: value });
      } finally {
        pending.current = false;
        setSaving(false);
        setDraft(null);
      }
    });
  }

  return <InputNumber aria-label={label} min={5} max={3600} precision={0} step={1}
    disabled={disabled || saving} value={draft ? draft.value : seconds}
    onChange={(value) => setDraft({ value })}
    onBlur={commit}
    onPressEnter={(event) => { event.preventDefault(); commit(); }} />;
}
