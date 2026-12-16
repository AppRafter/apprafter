// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { type KeyboardEvent, useRef } from 'react';
import type { Icon } from './icons';

export interface TabItem<K extends string> {
  readonly id: K;
  readonly label: string;
  readonly count?: number;
  readonly tone?: 'warn' | 'err';
  readonly icon?: Icon;
}

export interface TabsProps<K extends string> {
  value: K;
  items: readonly TabItem<K>[];
  onChange: (value: K) => void;
  ariaLabel: string;
  tabId?: (id: K) => string;
  panelId?: (id: K) => string;
}

/** Underline tabs with roving tabindex and Arrow/Home/End keyboard navigation. */
export function Tabs<K extends string>({
  value,
  items,
  onChange,
  ariaLabel,
  tabId,
  panelId,
}: TabsProps<K>) {
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);
  const activeIndex = items.findIndex((item) => item.id === value);

  const selectIndex = (index: number) => {
    const item = items[index];
    if (item === undefined) return;
    if (item.id !== value) onChange(item.id);
    buttons.current[index]?.focus();
  };

  const onKeyDown = (event: KeyboardEvent, index: number) => {
    if (items.length === 0) return;
    const nextIndex = {
      ArrowRight: (index + 1) % items.length,
      ArrowDown: (index + 1) % items.length,
      ArrowLeft: (index - 1 + items.length) % items.length,
      ArrowUp: (index - 1 + items.length) % items.length,
      Home: 0,
      End: items.length - 1,
    }[event.key];
    if (nextIndex === undefined) return;
    event.preventDefault();
    selectIndex(nextIndex);
  };

  return (
    <div className="tabs-bar" role="tablist" aria-label={ariaLabel}>
      {items.map((item, index) => {
        const selected = index === activeIndex;
        const TabIcon = item.icon;
        return (
          <button
            key={item.id}
            ref={(node) => {
              buttons.current[index] = node;
            }}
            type="button"
            role="tab"
            id={tabId?.(item.id)}
            aria-controls={panelId?.(item.id)}
            aria-selected={selected}
            tabIndex={selected ? 0 : -1}
            className="tab-btn"
            onClick={() => selectIndex(index)}
            onKeyDown={(event) => onKeyDown(event, index)}
          >
            {TabIcon && <TabIcon aria-hidden="true" />}
            <span>{item.label}</span>
            {item.count !== undefined && (
              <span className="tab-count" data-tone={item.tone}>
                {item.count}
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
}
