import { useEffect, useRef, useState } from "react";

interface Point { x: number; y: number }
interface Drag {
  id: number;
  start: Point;
  origin: Point;
  target: Element;
  moved: boolean;
  drop?: (key: string) => void;
}

/** A view-local camera: offsets are screen pixels and have no content bounds. */
export function useMapPan(projectGeneration?: number, active = true, startVideoDrag?: (node: Element) => ((key: string) => void) | undefined) {
  const startDrag = useRef(startVideoDrag);
  startDrag.current = startVideoDrag;
  const [dropTarget, setDropTarget] = useState<string | null>(null);
  const canvas = useRef<HTMLDivElement>(null);
  const [offset, setOffset] = useState<Point>({ x: 0, y: 0 });
  const [dragging, setDragging] = useState(false);
  const reset = useRef(() => {});
  const place = useRef((_offset: Point) => {});
  const shift = useRef((_delta: Point) => {});
  const cancel = useRef(() => {});

  useEffect(() => {
    const element = canvas.current;
    if (!element) return;
    let position: Point = { x: 0, y: 0 };
    let drag: Drag | undefined;
    let suppressClick = false;
    function moveTo(next: Point) { position = next; setOffset(next); }
    function finish() {
      const previous = drag;
      drag = undefined;
      setDragging(false);
      setDropTarget(null);
      if (previous?.target.hasPointerCapture(previous.id)) previous.target.releasePointerCapture(previous.id);
    }
    reset.current = () => { finish(); moveTo({ x: 0, y: 0 }); };
    place.current = (next) => { finish(); moveTo(next); };
    shift.current = (delta) => { finish(); moveTo({ x: position.x + delta.x, y: position.y + delta.y }); };
    cancel.current = finish;
    function down(event: PointerEvent) {
      if (!event.isPrimary || event.button !== 0 || drag) return;
      suppressClick = false;
      // Capture on the node when pressed there, so a stationary click still
      // reaches that node. Capture also keeps drags alive outside the canvas.
      const target = (event.target as Element).closest("[data-map-node]") ?? element!;
      drag = { id: event.pointerId, start: { x: event.clientX, y: event.clientY }, origin: position, target, moved: false, drop: startDrag.current?.(target) };
      target.setPointerCapture(event.pointerId);
    }
    function targetAt(event: PointerEvent) {
      const hit = element!.ownerDocument.elementFromPoint(event.clientX, event.clientY)?.closest("[data-map-drop]");
      return hit && element!.closest(".video-map-page")?.contains(hit) ? hit.getAttribute("data-map-drop") : null;
    }
    function move(event: PointerEvent) {
      if (!drag || event.pointerId !== drag.id) return;
      if (!(event.buttons & 1)) { finish(); return; }
      const x = event.clientX - drag.start.x;
      const y = event.clientY - drag.start.y;
      if (!drag.moved && x * x + y * y < 16) return;
      drag.moved = true;
      suppressClick = true;
      setDragging(true);
      if (drag.drop) setDropTarget(targetAt(event));
      else moveTo({ x: drag.origin.x + x, y: drag.origin.y + y });
    }
    function up(event: PointerEvent) {
      if (event.pointerId !== drag?.id) return;
      const drop = drag?.moved && drag.drop;
      const key = drop ? targetAt(event) : null;
      finish();
      if (drop && key !== null) drop(key);
    }
    function cancelPointer(event: PointerEvent) {
      if (event.pointerId === drag?.id) finish();
    }
    function click(event: MouseEvent) {
      // Preserve keyboard and accessibility activation after a drag.
      if (suppressClick && event.detail > 0) {
        event.preventDefault();
        event.stopPropagation();
      }
      suppressClick = false;
    }
    function wheel(event: WheelEvent) {
      if (event.ctrlKey || event.metaKey) return;
      // Let narrow/zoomed layouts scroll past the graph to the inspector.
      if (!event.shiftKey && window.matchMedia("(max-width: 900px)").matches) return;
      event.preventDefault();
      if (drag) return;
      const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? element!.clientHeight : 1;
      const horizontal = event.shiftKey && event.deltaX === 0;
      moveTo({ x: position.x - (horizontal ? event.deltaY : event.deltaX) * unit, y: position.y - (horizontal ? 0 : event.deltaY) * unit });
    }
    element.addEventListener("pointerdown", down);
    element.addEventListener("pointermove", move);
    element.addEventListener("pointerup", up);
    element.addEventListener("pointercancel", cancelPointer);
    element.addEventListener("lostpointercapture", cancelPointer);
    element.addEventListener("click", click, true);
    element.addEventListener("wheel", wheel, { passive: false });
    window.addEventListener("blur", finish);
    return () => {
      element.removeEventListener("pointerdown", down);
      element.removeEventListener("pointermove", move);
      element.removeEventListener("pointerup", up);
      element.removeEventListener("pointercancel", cancelPointer);
      element.removeEventListener("lostpointercapture", cancelPointer);
      element.removeEventListener("click", click, true);
      element.removeEventListener("wheel", wheel);
      window.removeEventListener("blur", finish);
      finish();
    };
  }, []);
  useEffect(() => { reset.current(); }, [projectGeneration]);
  useEffect(() => { if (!active) cancel.current(); }, [active]);

  return { canvas, offset, dragging, dropTarget, cancelGesture: () => cancel.current(), resetPan: () => reset.current(), setPan: (next: Point) => place.current(next), panBy: (delta: Point) => shift.current(delta) };
}
