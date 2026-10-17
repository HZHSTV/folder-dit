import type { MediaItem } from "../shared/protocol";

export interface MediaDirectory {
  name: string;
  path: string;
  directories: Map<string, MediaDirectory>;
  files: MediaItem[];
}
export type MediaTreeRow =
  | { kind: "directory"; directory: MediaDirectory; depth: number }
  | { kind: "file"; item: MediaItem; depth: number };

/** The backend owns filtering and navigation order for both tree and list views. */
export function visibleMediaItems(
  items: readonly MediaItem[],
  visibleIndices: readonly number[],
): MediaItem[] {
  const byIndex = new Map(items.map((item) => [item.index, item]));
  return visibleIndices.flatMap((index) => {
    const item = byIndex.get(index);
    return item ? [item] : [];
  });
}

/** Preserve backend order, original indices, and source paths, never display labels. */
export function buildMediaTree(items: MediaItem[]): MediaDirectory {
  const root: MediaDirectory = {
    name: "",
    path: "",
    directories: new Map(),
    files: [],
  };
  for (const item of items) {
    const parts = item.pathComponents;
    if (!parts.length || parts.some((part) => !part || part === "..")) continue;
    let current = root;
    for (const name of parts.slice(0, -1)) {
      let next = current.directories.get(name);
      if (!next) {
        next = {
          name,
          path: current.path ? `${current.path}/${name}` : name,
          directories: new Map(),
          files: [],
        };
        current.directories.set(name, next);
      }
      current = next;
    }
    current.files.push(item);
  }
  return root;
}

/** Traverse directories in backend insertion order, followed by their files. */
export function mediaTreeRows(
  root: MediaDirectory,
  collapsed: ReadonlySet<string>,
): MediaTreeRow[] {
  const rows: MediaTreeRow[] = [];
  function append(directory: MediaDirectory, depth: number) {
    if (directory.path)
      rows.push({ kind: "directory", directory, depth: depth - 1 });
    if (collapsed.has(directory.path)) return;
    for (const child of directory.directories.values()) append(child, depth + 1);
    for (const item of directory.files)
      rows.push({ kind: "file", item, depth });
  }
  append(root, 0);
  return rows;
}
