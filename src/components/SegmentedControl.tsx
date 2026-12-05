import { CSSProperties, ReactNode, useCallback, useLayoutEffect, useRef, useState } from "react";

export type SegVariant = "soft" | "tabs";

export interface SegOption<T extends string> {
  value: T;
  label: ReactNode;
  accentColor?: string;
  icon?: ReactNode;
}

interface SegmentedControlProps<T extends string> {
  options: SegOption<T>[];
  value: T;
  onChange: (value: T) => void;
  ariaLabel?: string;
  variant?: SegVariant;
  accentColor?: string;
}

interface IndicatorRect {
  x: number;
  w: number;
  ready: boolean;
  animate: boolean;
}

export function SegmentedControl<T extends string>({
  options,
  value,
  onChange,
  ariaLabel,
  variant = "soft",
  accentColor,
}: SegmentedControlProps<T>) {
  const wrapRef = useRef<HTMLDivElement>(null);
  const btnRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const hasMeasuredRef = useRef(false);
  const [ind, setInd] = useState<IndicatorRect>({ x: 0, w: 0, ready: false, animate: false });

  const activeOpt = options.find((o) => o.value === value);
  const activeColor = activeOpt?.accentColor ?? accentColor;

  const measure = useCallback(
    (allowAnimate: boolean) => {
      const btn = btnRefs.current[value];
      if (!btn) return;
      const inset = variant === "tabs" ? 8 : 0;
      const nextX = btn.offsetLeft + inset;
      const nextW = Math.max(8, btn.offsetWidth - inset * 2);
      const shouldAnimate = allowAnimate && hasMeasuredRef.current;
      hasMeasuredRef.current = true;
      setInd((prev) =>
        prev.ready && prev.x === nextX && prev.w === nextW && prev.animate === shouldAnimate
          ? prev
          : { x: nextX, w: nextW, ready: true, animate: shouldAnimate }
      );
    },
    [value, variant]
  );

  useLayoutEffect(() => {
    measure(true);
  }, [measure, options.length]);

  useLayoutEffect(() => {
    const el = wrapRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => measure(false));
    ro.observe(el);
    return () => ro.disconnect();
  }, [measure]);

  const indStyle: CSSProperties | undefined = ind.ready
    ? {
        transform: `translate3d(${ind.x}px, 0, 0)`,
        width: ind.w,
        transition: ind.animate ? undefined : "none",
        ...(variant === "tabs" && activeColor ? { backgroundColor: activeColor } : {}),
      }
    : undefined;

  return (
    <div ref={wrapRef} className={`seg seg-${variant}`} role="group" aria-label={ariaLabel}>
      {ind.ready && (
        <span
          className={variant === "tabs" ? "seg-indicator-tab" : "seg-indicator-soft"}
          style={indStyle}
          aria-hidden="true"
        />
      )}
      {options.map((opt) => {
        const active = value === opt.value;
        return (
          <button
            key={opt.value}
            ref={(el) => {
              btnRefs.current[opt.value] = el;
            }}
            type="button"
            className={`seg-btn ${active ? "active" : ""}`}
            onClick={() => onChange(opt.value)}
          >
            {opt.icon
              ? opt.icon
              : opt.accentColor && (
                  <span
                    style={{
                      width: 2.5,
                      height: 9,
                      borderRadius: 1,
                      background: opt.accentColor,
                      display: "inline-block",
                      flexShrink: 0,
                    }}
                  />
                )}
            <span
              className="seg-label"
              data-label={typeof opt.label === "string" ? opt.label : undefined}
            >
              {opt.label}
            </span>
          </button>
        );
      })}
    </div>
  );
}
