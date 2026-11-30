import { Select, type SelectProps } from "antd";
import { useLayoutEffect, useRef, type ReactNode } from "react";

function ListboxPopup({ label, children }: { label: string; children: ReactNode }) {
  const popup = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const root = popup.current;
    if (!root) return;
    // Ant renders a separate accessibility listbox for virtual options and
    // replaces it when the results become empty. Its input label stays on the input.
    const labelListbox = () => root.querySelector('[role="listbox"]')?.setAttribute("aria-label", label);
    labelListbox();
    const observer = new MutationObserver(labelListbox);
    observer.observe(root, { childList: true, subtree: true });
    return () => observer.disconnect();
  }, [label]);
  return <div ref={popup}>{children}</div>;
}

export function namedListbox(label: string) {
  return (options: ReactNode) => <ListboxPopup label={label}>{options}</ListboxPopup>;
}

export function NamedSelect<Value>(props: SelectProps<Value> & { "aria-label": string }) {
  return <Select {...props} popupRender={namedListbox(props["aria-label"])} />;
}
