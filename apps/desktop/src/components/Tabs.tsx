import { useRef, type KeyboardEvent } from "react";
import { cx } from "../lib/cx";

export interface TabItem<T extends string> {
  value: T;
  label: string;
  count?: number;
}

export interface TabsProps<T extends string> {
  value: T;
  onChange: (value: T) => void;
  items: ReadonlyArray<TabItem<T>>;
  ariaLabel: string;
  idPrefix?: string;
}

/** Accessible tab strip (roving focus with ArrowLeft/ArrowRight/Home/End). */
export function Tabs<T extends string>({ value, onChange, items, ariaLabel, idPrefix = "tab" }: TabsProps<T>) {
  const listRef = useRef<HTMLDivElement | null>(null);

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const keys = ["ArrowLeft", "ArrowRight", "Home", "End"];
    if (!keys.includes(event.key)) return;
    event.preventDefault();
    const currentIndex = items.findIndex((item) => item.value === value);
    if (currentIndex < 0) return;
    let nextIndex = currentIndex;
    if (event.key === "ArrowLeft") nextIndex = (currentIndex - 1 + items.length) % items.length;
    if (event.key === "ArrowRight") nextIndex = (currentIndex + 1) % items.length;
    if (event.key === "Home") nextIndex = 0;
    if (event.key === "End") nextIndex = items.length - 1;
    const next = items[nextIndex];
    if (!next) return;
    onChange(next.value);
    const buttons = listRef.current?.querySelectorAll<HTMLButtonElement>("[role='tab']");
    buttons?.[nextIndex]?.focus();
  };

  return (
    <div className="tabs" role="tablist" aria-label={ariaLabel} ref={listRef} onKeyDown={onKeyDown}>
      {items.map((item) => {
        const selected = item.value === value;
        return (
          <button
            key={item.value}
            type="button"
            role="tab"
            id={`${idPrefix}-tab-${item.value}`}
            aria-selected={selected}
            aria-controls={`${idPrefix}-panel-${item.value}`}
            tabIndex={selected ? 0 : -1}
            className={cx("tabs__tab", selected && "is-active")}
            onClick={() => onChange(item.value)}
          >
            <span>{item.label}</span>
            {item.count != null ? <span className="tabs__count">{item.count}</span> : null}
          </button>
        );
      })}
    </div>
  );
}
