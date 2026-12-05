import { ReactNode, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

export interface TooltipState {
  x: number;
  y: number;
  content: ReactNode;
}

export function FloatingTooltip({ tip }: { tip: TooltipState | null }) {
  const ref = useRef<HTMLDivElement>(null);
  const wasVisibleRef = useRef(false);
  const [pos, setPos] = useState<{ left: number; top: number; smooth: boolean }>({
    left: -9999,
    top: -9999,
    smooth: false,
  });

  useLayoutEffect(() => {
    if (!tip) {
      wasVisibleRef.current = false;
      return;
    }
    if (!ref.current) return;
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
    const smooth = wasVisibleRef.current;
    wasVisibleRef.current = true;
    setPos({ left, top, smooth });
  }, [tip]);

  if (!tip) return null;
  return createPortal(
    <div
      ref={ref}
      className={`floating-tip-pos ${pos.smooth ? "smooth" : ""}`}
      style={{ transform: `translate3d(${pos.left}px, ${pos.top}px, 0)` }}
    >
      <div className="floating-tip">{tip.content}</div>
    </div>,
    document.body
  );
}
