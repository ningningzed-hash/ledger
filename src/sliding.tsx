import { HTMLAttributes, ReactNode, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

type Rect = { left: number; top: number; width: number; height: number; ready: boolean; anim: boolean };

/**
 * 通用滑动高亮容器:自动测量内部 `.on` 激活项的几何位置,
 * 用 GPU 加速 `translate3d` 让高亮胶囊或底部下划线丝滑滑动。
 * - 首屏直接就位不闪烁;切换 `active` 时按缓动曲线滑动
 * - 响应窗口缩放(ResizeObserver)与多行折行布局
 */
export function SlidingGroup({
  active,
  variant = "pill",
  className = "",
  children,
  ...rest
}: {
  active: string | number | boolean | null | undefined;
  variant?: "pill" | "underline";
  className?: string;
  children: ReactNode;
} & Omit<HTMLAttributes<HTMLDivElement>, "children">) {
  const hostRef = useRef<HTMLDivElement>(null);
  const prevActive = useRef(active);
  const [rect, setRect] = useState<Rect>({ left: 0, top: 0, width: 0, height: 0, ready: false, anim: false });

  const measure = useCallback((animate: boolean) => {
    const host = hostRef.current;
    if (!host) return;
    const el = host.querySelector<HTMLElement>(":scope > .on, :scope > button.on");
    if (!el) {
      setRect((r) => (r.ready ? { ...r, ready: false, anim: false } : r));
      return;
    }
    const inset = variant === "underline" ? 12 : 0;
    const left = el.offsetLeft + inset;
    const width = Math.max(0, el.offsetWidth - inset * 2);
    const top = el.offsetTop;
    const height = el.offsetHeight;
    setRect((prev) => ({
      left,
      top,
      width,
      height,
      ready: true,
      anim: animate && prev.ready,
    }));
  }, [variant]);

  useLayoutEffect(() => {
    const changed = prevActive.current !== active;
    prevActive.current = active;
    measure(changed);
  }, [active, measure]);

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => measure(false));
    ro.observe(host);
    return () => ro.disconnect();
  }, [measure]);

  const indStyle =
    variant === "underline"
      ? { transform: `translate3d(${rect.left}px, 0, 0)`, width: rect.width }
      : { transform: `translate3d(${rect.left}px, ${rect.top}px, 0)`, width: rect.width, height: rect.height };

  return (
    <div
      ref={hostRef}
      className={`slide-host${variant === "underline" ? " slide-ul" : ""}${className ? ` ${className}` : ""}`}
      {...rest}
    >
      <i
        className={`slide-ind${rect.ready ? " ready" : ""}${rect.anim ? " anim" : ""}`}
        aria-hidden="true"
        style={indStyle}
      />
      {children}
    </div>
  );
}
