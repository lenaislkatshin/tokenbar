import { ReactNode, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

export interface TooltipState {
  x: number;
  y: number;
  content: ReactNode;
}

export function FloatingTooltip({ tip }: { tip: TooltipState | null }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number }>({ left: -9999, top: -9999 });

  useLayoutEffect(() => {
    if (!tip || !ref.current) return;
    const rect = ref.current.getBoundingClientRect();
    const pad = 12;
    let left = tip.x + 14;
    let top = tip.y - rect.height - 12;
    if (left + rect.width > window.innerWidth - pad) {
      left = Math.max(pad, tip.x - rect.width - 14);
    }
    if (top < pad) {
      top = Math.min(window.innerHeight - rect.height - pad, tip.y + 18);
    }
    setPos({ left, top });
  }, [tip]);

  if (!tip) return null;
  return createPortal(
    <div
      ref={ref}
      className="floating-tip"
      style={{ left: pos.left, top: pos.top }}
    >
      {tip.content}
    </div>,
    document.body
  );
}
