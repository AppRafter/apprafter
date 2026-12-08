// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import type { ReactNode } from 'react';

export interface KeyValueItem {
  readonly key: string;
  readonly label: string;
  readonly value: ReactNode;
  readonly mono?: boolean;
  readonly title?: string | undefined;
  readonly wrap?: boolean;
  readonly span?: 1 | 2 | 4;
}

export interface KeyValueGridProps {
  items: readonly KeyValueItem[];
  label?: string;
  columns?: 2 | 4;
}

/** Compact multi-column summary grid using surface/border design tokens. */
export function KeyValueGrid({ items, label, columns = 4 }: KeyValueGridProps) {
  return (
    <dl className="kv-grid" data-cols={columns} aria-label={label}>
      {items.map((item) => {
        const tooltip =
          item.title ??
          (typeof item.value === 'string' && item.value.length > 0 && item.value !== '—'
            ? item.value
            : undefined);
        return (
          <div key={item.key} className="kv-item" data-span={item.span}>
            <dt className="kv-label">{item.label}</dt>
            <dd
              className="kv-value"
              data-mono={item.mono || undefined}
              data-wrap={item.wrap || undefined}
              title={tooltip}
            >
              {item.value}
            </dd>
          </div>
        );
      })}
    </dl>
  );
}
