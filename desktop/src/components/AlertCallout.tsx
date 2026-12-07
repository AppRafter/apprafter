// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import type { ReactNode } from 'react';
import { type Icon, InfoIcon, SealCheckIcon, WarningCircleIcon, WarningOctagonIcon } from './icons';

export type AlertCalloutTone = 'info' | 'ok' | 'warn' | 'err';

export interface AlertCalloutProps {
  tone?: AlertCalloutTone;
  title: string;
  icon?: Icon;
  actions?: ReactNode;
  role?: 'alert' | 'status' | 'note';
  children?: ReactNode;
}

const DEFAULT_ICON: Record<AlertCalloutTone, Icon> = {
  info: InfoIcon,
  ok: SealCheckIcon,
  warn: WarningCircleIcon,
  err: WarningOctagonIcon,
};

/** Compact tinted notice block for warnings, locks, pinning banners, and diagnostics. */
export function AlertCallout({
  tone = 'info',
  title,
  icon,
  actions,
  role,
  children,
}: AlertCalloutProps) {
  const IconComponent = icon ?? DEFAULT_ICON[tone];
  return (
    <section className="callout" data-tone={tone} role={role} aria-label={title}>
      <IconComponent className="callout-icon" aria-hidden="true" />
      <div className="callout-main">
        <div className="callout-head">
          <strong className="callout-title">{title}</strong>
        </div>
        {children !== undefined && <div className="callout-body">{children}</div>}
      </div>
      {actions !== undefined && <div className="callout-actions">{actions}</div>}
    </section>
  );
}
