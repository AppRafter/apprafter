// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1143 — the kind walk's removal-outcome vocabulary: ONE pure classifier that reads the
// shown result dialog's text (the topmost dialog's innerText, exactly as the walk captures
// it) and names which typed end of the Remove flow it is, so the live fixture records the
// shown outcome BEFORE Check applications and the unchanged cluster object alone never has
// to carry the diagnosis. The variant names map one-to-one onto the product's own words
// (AppRemoveFlow.tsx headlines + screens/apps/remove/words.ts sentences); anything else a
// failure modal may show stays `failure_other` with its raw text — never guessed into a
// typed arm. Importing it defines pure functions only: no DOM, no driver, no side effects.
// The precedence is fixed: the specific headline/sentence signatures are checked before
// the generic failure shapes, so a dialog carrying a typed sentence never collapses into
// `failure_other`, and `failure_before_submit` (the prepare/gesture refusals' sub-line)
// is only named when no typed sentence is present.

/**
 * Which typed end the shown dialog text is, or `none` for empty/absent text:
 * - `applied` — every reviewed registration answered definitively (receipts table shown);
 * - `stopped` — the run stopped before every reviewed registration answered;
 * - `refused_no_longer_as_reviewed` — the execute's fresh re-verification diverged from
 *   the held review; nothing was executed (the stale-review refusal arm);
 * - `refused_wrong_target` — the held plan was prepared on another target;
 * - `refused_review` — the typed prepare refusal vocabulary ("… nothing was reviewed and
 *   nothing was written."), shown either as the outcome modal's refused headline (execute
 *   re-verify) or the prepare-time failure modal;
 * - `unreadable` — the run's result was not the typed removal answer;
 * - `run_cancelled` — the run ended without reporting receipts (OP_CANCELLED);
 * - `prepare_cancelled` — the review was cancelled before it finished;
 * - `failure_before_submit` — a refusal before anything was submitted (e.g. a declined
 *   or cancelled OS gesture);
 * - `failure_other` — some other shown failure text; the raw text is the evidence;
 * - `none` — no dialog text at all.
 */
export function classifyRemovalOutcome(dialogText) {
  const text = String(dialogText ?? '');
  if (text.trim() === '') return 'none';
  // The typed headline/sentence signatures, most specific first.
  if (text.includes('Every reviewed registration answered definitively')) return 'applied';
  if (text.includes('The run stopped before every reviewed registration answered')) {
    return 'stopped';
  }
  if (text.includes('The registrations no longer read as they were reviewed')) {
    return 'refused_no_longer_as_reviewed';
  }
  if (text.includes('The held plan was prepared on')) return 'refused_wrong_target';
  if (text.includes('nothing was reviewed and nothing was written')) return 'refused_review';
  if (text.includes('was not the removal')) return 'unreadable';
  if (text.includes('The removal run was cancelled before it reported its receipts')) {
    return 'run_cancelled';
  }
  if (text.includes('The review was cancelled before it finished')) return 'prepare_cancelled';
  if (text.includes('Nothing was submitted.')) return 'failure_before_submit';
  return 'failure_other';
}

/**
 * The receipt rows a shown result modal names for one registration, from the walk probe's
 * visible rows: a receipt row carries the registration's own name AND one of the receipt
 * fact words (screens/apps/remove/words.ts) — the filter keeps background list rows that
 * merely carry the same name out. Names only: no identity fact, no credential ever rides
 * on a receipt row.
 */
const RECEIPT_FACT_WORDS = [
  'removal requested',
  'already gone',
  'conflict',
  'refused (',
  'no verdict',
  'not attempted',
  'no patch was asked',
  'cleared — the server acknowledged',
  'uncertain — the change was dispatched',
];

export function receiptRowsOf(rows, registration) {
  const name = String(registration ?? '');
  if (name === '') return [];
  return (rows ?? [])
    .map((row) =>
      String(row ?? '')
        .replace(/\s+/g, ' ')
        .trim(),
    )
    .filter((row) => row.includes(name))
    .filter((row) => RECEIPT_FACT_WORDS.some((word) => row.includes(word)));
}
