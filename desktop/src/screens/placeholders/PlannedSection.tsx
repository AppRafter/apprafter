// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// A section whose screen a later slice brings: the design's page header, then which slice and
// the CLI command that does it meanwhile — nothing pretends to show data it does not have.
// The command must reach the tab's target, and every planned section's command runs on the
// CLI's active target (sections.test.ts), so the hint says to switch to this one first.
import { StatePanel } from '../../components/StatePanel';
import { type SectionInfo, sectionInfo } from '../../shell/sections';
import type { Section } from '../../state/session';

export function PlannedSection({
  section,
  target,
  info,
}: {
  section: Section;
  target: string;
  info?: SectionInfo;
}) {
  const resolved = info ?? sectionInfo(section);
  return (
    <div className="page">
      <header className="page-header">
        <h1 className="page-title">{resolved.label}</h1>
        {resolved.sub !== undefined && <p className="page-sub">{resolved.sub(target)}</p>}
      </header>
      <StatePanel
        icon={resolved.icon}
        title={resolved.planned ?? ''}
        text={
          <>
            Until then the CLI does it, on its active target: run{' '}
            <code>{`apprafter target use ${target}`}</code> first.
          </>
        }
        meta={`apprafter ${resolved.leaf}`}
      />
    </div>
  );
}
