// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Pure badge: the count and its reason are props handed in by the caller, nothing is read,
// polled or counted here.
import { describe, expect, test } from 'bun:test';
import { render, screen } from '@testing-library/react';
import { ApprovalsBadge } from './ApprovalsBadge';

describe('ApprovalsBadge', () => {
  test('a known zero renders nothing at all — no badge, no digit, no zero invented', () => {
    const { container } = render(<ApprovalsBadge count={0} />);
    expect(container.innerHTML).toBe('');
  });

  test('a known count: the existing badge, its tone and its sentence said once', () => {
    render(<ApprovalsBadge count={3} />);
    const badge = document.querySelector('.badge') as HTMLElement;
    expect(badge.dataset.tone).toBe('warn');
    expect(screen.getByText('3').getAttribute('aria-hidden')).toBe('true');
    expect(screen.getByText('3 approvals waiting')).toBeDefined();
  });

  test('over 99 caps at 99+ while the reader keeps the real count', () => {
    render(<ApprovalsBadge count={120} />);
    expect(screen.getByText('99+')).toBeDefined();
    expect(screen.getByText('120 approvals waiting')).toBeDefined();
  });

  test('a null count shows a visible ?, the native reason as title and reader text — no zero', () => {
    render(<ApprovalsBadge count={null} reason="the store refused the read" />);
    const badge = document.querySelector('.badge') as HTMLElement;
    expect(badge.dataset.tone).toBe('warn');
    expect(screen.getByText('?').getAttribute('aria-hidden')).toBe('true');
    expect(screen.queryByText('0')).toBeNull();
    expect(badge.getAttribute('title')).toBe('the store refused the read');
    expect(screen.getByText('the store refused the read')).toBeDefined();
  });

  test('a null count with no reason says the count is unavailable', () => {
    render(<ApprovalsBadge count={null} />);
    const badge = document.querySelector('.badge') as HTMLElement;
    expect(badge.getAttribute('title')).toBe('Approval count unavailable');
    expect(screen.getByText('Approval count unavailable')).toBeDefined();
  });
});
