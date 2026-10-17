import type { MediaItem, TagRule, TagTree } from "../shared/protocol";

export function duration(value: number | null, precise = false): string {
  if (value === null || !Number.isFinite(value) || value < 0) return "--:--";
  const milliseconds = precise
    ? Math.round(value * 1000)
    : Math.floor(value) * 1000;
  const whole = Math.floor(milliseconds / 1000);
  const hours = Math.floor(whole / 3600);
  const minutes = Math.floor((whole % 3600) / 60);
  const seconds = whole % 60;
  const base = `${hours ? `${hours}:` : ""}${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
  return precise
    ? `${base}.${String(milliseconds % 1000).padStart(3, "0")}`
    : base;
}

export function badgeDuration(item: MediaItem): string {
  return item.durationState === "loading" ? "…" : duration(item.duration);
}

export function size(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const unit = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), 4);
  return `${(bytes / 1024 ** unit).toFixed(1)} ${["B", "KiB", "MiB", "GiB", "TiB"][unit]}`;
}

export function tagPath(id: number, rules: TagRule[]): string {
  const names: string[] = [];
  const visited = new Set<number>();
  let current = rules.find((rule) => rule.id === id);
  while (current && !visited.has(current.id)) {
    visited.add(current.id);
    names.unshift(current.name);
    current = rules.find((rule) => rule.id === current?.parent);
  }
  return names.join(" / ");
}

export function sortedRules(rules: TagRule[], tree: TagTree): TagRule[] {
  const output: TagRule[] = [];
  const visited = new Set<number>();
  function append(parent: number | null) {
    for (const rule of rules
      .filter(
        (candidate) => candidate.tree === tree && candidate.parent === parent,
      )
      .sort((a, b) => a.order - b.order || a.id - b.id)) {
      if (visited.has(rule.id)) continue;
      visited.add(rule.id);
      output.push(rule);
      append(rule.id);
    }
  }
  append(null);
  return output;
}

export function validDate(value: string): boolean {
  if (!/^\d{8}$/.test(value)) return false;
  const year = Number(value.slice(0, 4));
  const month = Number(value.slice(4, 6));
  const day = Number(value.slice(6, 8));
  const date = new Date(0);
  date.setUTCFullYear(year, month - 1, day);
  return (
    date.getUTCFullYear() === year &&
    date.getUTCMonth() === month - 1 &&
    date.getUTCDate() === day
  );
}
