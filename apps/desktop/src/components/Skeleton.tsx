import type { CSSProperties } from "react";
import { cx } from "../lib/cx";

export interface SkeletonProps {
  width?: string | number;
  height?: string | number;
  radius?: string | number;
  className?: string;
}

export function Skeleton({ width, height, radius, className }: SkeletonProps) {
  const style: CSSProperties = {};
  if (width !== undefined) style.width = typeof width === "number" ? `${width}px` : width;
  if (height !== undefined) style.height = typeof height === "number" ? `${height}px` : height;
  if (radius !== undefined) style.borderRadius = typeof radius === "number" ? `${radius}px` : radius;
  return <span className={cx("skeleton", className)} style={style} aria-hidden="true" />;
}

/** A vertical stack of skeleton rows for list loading states. */
export function SkeletonList({ rows = 4, height = 56 }: { rows?: number; height?: number }) {
  return (
    <div className="skeleton-list" aria-hidden="true">
      {Array.from({ length: rows }, (_, index) => (
        <Skeleton key={index} height={height} radius={12} className="skeleton--row" />
      ))}
    </div>
  );
}
