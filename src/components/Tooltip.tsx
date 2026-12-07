import {
  createContext,
  MouseEvent as ReactMouseEvent,
  ReactNode,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";

export interface TooltipState {
  x: number;
  y: number;
  content: ReactNode;
}

export type TipVariant = "rich" | "compact";
export type TipPlacement = "top" | "bottom";
export type TipAlign = "center" | "end";

export interface TipOptions {
  variant?: TipVariant;
  placement?: TipPlacement;
  align?: TipAlign;
  /** 仅当触发元素内容横向溢出截断时显示，避免未截断文本弹出重复提示 */
  onlyWhenTruncated?: boolean;
}

interface AnchorTipState {
  rect: DOMRect;
  content: ReactNode;
  variant: TipVariant;
  placement: TipPlacement;
  align: TipAlign;
}

export interface TipRowItem {
  label: string;
  value: ReactNode;
  accent?: string;
}

/** 结构化数据提示卡：复用图表同款高对比毛玻璃标题与右对齐等宽键值行 */
export function TipCard({
  title,
  badge,
  accent,
  rows,
  note,
}: {
  title?: ReactNode;
  badge?: ReactNode;
  accent?: string;
  rows?: TipRowItem[];
  note?: ReactNode;
}) {
  return (
    <>
      {(title !== undefined || badge !== undefined) && (
        <div className="tip-head">
          <span className="tip-head-left">
            {accent && <span className="tip-dot" style={{ background: accent }} />}
            <span className="tip-head-title">{title}</span>
          </span>
          {badge !== undefined && <span className="num tip-badge">{badge}</span>}
        </div>
      )}
      {rows &&
        rows.map((r) => (
          <div className="tip-row" key={r.label}>
            <span className="tip-row-label">
              {r.accent && <span className="tip-dot" style={{ background: r.accent }} />}
              <span>{r.label}</span>
            </span>
            <strong className="num">{r.value}</strong>
          </div>
        ))}
      {note !== undefined && <div className="tip-note">{note}</div>}
    </>
  );
}

/** 紧凑单行提示（按钮、快捷键与简短说明） */
export function TipLine({
  label,
  shortcut,
  sub,
}: {
  label: ReactNode;
  shortcut?: string;
  sub?: ReactNode;
}) {
  return (
    <div className="tip-line-wrap">
      <div className="tip-line">
        <span>{label}</span>
        {shortcut && <kbd className="tip-kbd">{shortcut}</kbd>}
      </div>
      {sub !== undefined && <div className="tip-sub num">{sub}</div>}
    </div>
  );
}

/** 图表指针跟随悬浮层（供柱图、日历热力图、7×24 矩阵复用） */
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

/** 静态元素锚定悬浮层：优先居中贴近目标上下缘，自动防视口溢出 */
function AnchoredTooltip({ tip }: { tip: AnchorTipState | null }) {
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
    const box = ref.current.getBoundingClientRect();
    const pad = 10;
    const gap = 8;
    const target = tip.rect;

    let left =
      tip.align === "end"
        ? target.right - box.width
        : target.left + target.width / 2 - box.width / 2;
    left = Math.max(pad, Math.min(window.innerWidth - box.width - pad, left));

    const preferBottom = tip.placement === "bottom";
    let top = preferBottom ? target.bottom + gap : target.top - box.height - gap;
    if (!preferBottom && top < pad) {
      top = Math.min(window.innerHeight - box.height - pad, target.bottom + gap);
    } else if (preferBottom && top + box.height > window.innerHeight - pad) {
      top = Math.max(pad, target.top - box.height - gap);
    }

    const smooth = wasVisibleRef.current;
    wasVisibleRef.current = true;
    setPos({ left: Math.round(left), top: Math.round(top), smooth });
  }, [tip]);

  if (!tip) return null;
  return createPortal(
    <div
      ref={ref}
      role="tooltip"
      className={`floating-tip-pos ${pos.smooth ? "smooth" : ""}`}
      style={{ transform: `translate3d(${pos.left}px, ${pos.top}px, 0)` }}
    >
      <div className={`floating-tip ${tip.variant === "compact" ? "floating-tip-compact" : ""}`}>
        {tip.content}
      </div>
    </div>,
    document.body
  );
}

export interface TooltipController {
  show: (el: HTMLElement, content: ReactNode | null | undefined, opts?: TipOptions) => void;
  hide: () => void;
  bind: (
    content: ReactNode | null | undefined,
    opts?: TipOptions
  ) => {
    onMouseEnter?: (e: ReactMouseEvent<HTMLElement>) => void;
    onMouseLeave?: () => void;
  };
}

const NOOP_CONTROLLER: TooltipController = {
  show: () => {},
  hide: () => {},
  bind: () => ({}),
};

const TooltipContext = createContext<TooltipController>(NOOP_CONTROLLER);

/** 全局唯一自绘提示层控制器，带短延迟防闪烁、相邻项无缝切换与滚动/点击自动收起 */
export function TooltipProvider({ children }: { children: ReactNode }) {
  const [tip, setTip] = useState<AnchorTipState | null>(null);
  const timerRef = useRef<number | null>(null);
  const visibleRef = useRef(false);
  const lastHiddenAtRef = useRef(0);

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const hide = useCallback(() => {
    clearTimer();
    if (visibleRef.current) {
      visibleRef.current = false;
      lastHiddenAtRef.current = Date.now();
      setTip(null);
    }
  }, [clearTimer]);

  const show = useCallback(
    (el: HTMLElement, content: ReactNode | null | undefined, opts?: TipOptions) => {
      clearTimer();
      if (content === null || content === undefined || content === false || content === "") {
        hide();
        return;
      }
      if (opts?.onlyWhenTruncated && el.scrollWidth <= el.clientWidth + 1) {
        hide();
        return;
      }
      const variant: TipVariant =
        opts?.variant ?? (typeof content === "string" ? "compact" : "rich");
      const placement: TipPlacement = opts?.placement ?? "top";
      const align: TipAlign = opts?.align ?? "center";
      const commit = () => {
        const rect = el.getBoundingClientRect();
        if (rect.width === 0 && rect.height === 0) return;
        visibleRef.current = true;
        setTip({ rect, content, variant, placement, align });
      };
      // 刚展示过提示时立即切换，避免连续扫过同类指标时反复等待
      const warm = visibleRef.current || Date.now() - lastHiddenAtRef.current < 260;
      if (warm) {
        commit();
      } else {
        const delay = variant === "compact" ? 160 : 80;
        timerRef.current = window.setTimeout(commit, delay);
      }
    },
    [clearTimer, hide]
  );

  const bind = useCallback(
    (content: ReactNode | null | undefined, opts?: TipOptions) => {
      if (content === null || content === undefined || content === false || content === "") {
        return {};
      }
      return {
        onMouseEnter: (e: ReactMouseEvent<HTMLElement>) => show(e.currentTarget, content, opts),
        onMouseLeave: hide,
      };
    },
    [show, hide]
  );

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") hide();
    };
    window.addEventListener("scroll", hide, { capture: true, passive: true });
    window.addEventListener("pointerdown", hide, { capture: true, passive: true });
    window.addEventListener("blur", hide);
    window.addEventListener("keydown", onKey);
    return () => {
      clearTimer();
      window.removeEventListener("scroll", hide, true);
      window.removeEventListener("pointerdown", hide, true);
      window.removeEventListener("blur", hide);
      window.removeEventListener("keydown", onKey);
    };
  }, [hide, clearTimer]);

  const controller = useMemo<TooltipController>(() => ({ show, hide, bind }), [show, hide, bind]);

  return (
    <TooltipContext.Provider value={controller}>
      {children}
      <AnchoredTooltip tip={tip} />
    </TooltipContext.Provider>
  );
}

export function useTip(): TooltipController {
  return useContext(TooltipContext);
}
