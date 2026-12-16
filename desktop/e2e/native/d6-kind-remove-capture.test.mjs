// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1143 focused PURE regressions for the kind walk's removal-outcome vocabulary
// (d6-kind-remove-capture.mjs): every typed arm of the Desktop Remove flow's shown
// result — the applied/stopped headline pair (AppRemoveFlow.tsx), the refused arms
// (screens/apps/remove/words.ts), the unreadable/cancelled sentences, the pre-submit
// failure sub-line, an arbitrary failure text, and empty text — classifies to exactly
// its named variant, with the precedence that a typed sentence never collapses into
// `failure_other`; and receipt rows are picked only where a registration name AND a
// receipt fact word appear, so background list rows sharing the name stay out. The
// fixture sentences are the product's EXACT strings, copied verbatim; a product words
// change that drifts from these signatures must fail here first. OWNED SYNTHETIC
// strings only — no app, no DOM, no network. Run FOCUSED via
// `bun e2e/native/d6-kind-remove-capture.test.mjs` from desktop/.
import assert from 'node:assert/strict';
import { classifyRemovalOutcome, receiptRowsOf } from './d6-kind-remove-capture.mjs';

// The exact headline sentences AppRemoveFlow.tsx renders for a finished run.
const APPLIED_HEADLINE =
  'Every reviewed registration answered definitively. An accepted request is not a confirmed ' +
  'disappearance, and no line here claims the synced resources or their data are gone.';
const STOPPED_HEADLINE =
  'The run stopped before every reviewed registration answered. The attempted members are ' +
  'listed below; the rest were never attempted — no retry happens here.';
// words.ts — the execute refusals (the outcome modal's headline for `refused`).
const REFUSED_NO_LONGER_AS_REVIEWED =
  'The registrations no longer read as they were reviewed — “shop-2” changed. Nothing was ' +
  'executed, and nothing is re-deleted blind: ask for a new review.';
const REFUSED_WRONG_TARGET =
  'The held plan was prepared on other-cluster, but this run acts on kind-fixture. Nothing ' +
  'was executed.';
const REFUSED_REVIEW_MISSING =
  'No registration answers for “shop-2” on this target; nothing was reviewed and nothing ' +
  'was written.';
// words.ts / AppRemoveFlow.tsx — the untyped ends.
const UNREADABLE =
  'The plan ran, but its result was not the removal’s typed answer. Nothing is claimed here ' +
  '— Check Applications reads the list as it answers now.';
const RUN_CANCELLED =
  'The removal run was cancelled before it reported its receipts. What the server accepted ' +
  'is not known from here; Check Applications reads the list — nothing is retried.';
const PREPARE_CANCELLED =
  'The review was cancelled before it finished; nothing was prepared and nothing was written.';
const DECLINED_GESTURE = 'Remove application\nNothing was submitted.\nThe confirm was cancelled.';
const OTHER_FAILURE = 'Remove application\nSomething exploded without a known sentence.';

const tests = [
  [
    'the applied headline (and a receipt dialog carrying it) classifies applied',
    () => {
      assert.equal(classifyRemovalOutcome(APPLIED_HEADLINE), 'applied');
      const dialog = `Remove Argo CD Application · shop-2\n${APPLIED_HEADLINE}\nRemoval receipts`;
      assert.equal(classifyRemovalOutcome(dialog), 'applied');
    },
  ],
  [
    'the stopped headline classifies stopped, ahead of any receipt wording',
    () => {
      assert.equal(classifyRemovalOutcome(STOPPED_HEADLINE), 'stopped');
      const dialog = `${STOPPED_HEADLINE}\nshop-2 no patch was asked removal requested`;
      assert.equal(classifyRemovalOutcome(dialog), 'stopped');
    },
  ],
  [
    'the stale-review refusal classifies refused_no_longer_as_reviewed',
    () => {
      assert.equal(
        classifyRemovalOutcome(REFUSED_NO_LONGER_AS_REVIEWED),
        'refused_no_longer_as_reviewed',
      );
      const dialog = `Remove application · shop-2\nNot a completed removal\n${REFUSED_NO_LONGER_AS_REVIEWED}`;
      assert.equal(classifyRemovalOutcome(dialog), 'refused_no_longer_as_reviewed');
    },
  ],
  [
    'the wrong-target refusal classifies refused_wrong_target',
    () => {
      assert.equal(classifyRemovalOutcome(REFUSED_WRONG_TARGET), 'refused_wrong_target');
    },
  ],
  [
    'every typed prepare-refusal sentence (execute re-verify or prepare-time) classifies refused_review',
    () => {
      assert.equal(classifyRemovalOutcome(REFUSED_REVIEW_MISSING), 'refused_review');
      // Foreign-finalizer arm — the exact words.ts sentence shape.
      const foreign =
        '“shop-2” carries finalizers AppRafter does not manage (example.com/hold), so removing ' +
        'it here could strand them; nothing was reviewed and nothing was written.';
      assert.equal(classifyRemovalOutcome(foreign), 'refused_review');
    },
  ],
  [
    'unreadable, run-cancelled and prepare-cancelled each classify to their own arm',
    () => {
      assert.equal(classifyRemovalOutcome(UNREADABLE), 'unreadable');
      assert.equal(classifyRemovalOutcome(RUN_CANCELLED), 'run_cancelled');
      assert.equal(classifyRemovalOutcome(PREPARE_CANCELLED), 'prepare_cancelled');
    },
  ],
  [
    'a refusal before anything was submitted (declined gesture) is failure_before_submit',
    () => {
      assert.equal(classifyRemovalOutcome(DECLINED_GESTURE), 'failure_before_submit');
    },
  ],
  [
    'arbitrary failure text is failure_other — never guessed into a typed arm',
    () => {
      assert.equal(classifyRemovalOutcome(OTHER_FAILURE), 'failure_other');
    },
  ],
  [
    'empty, blank and absent text classify none',
    () => {
      assert.equal(classifyRemovalOutcome(''), 'none');
      assert.equal(classifyRemovalOutcome('   '), 'none');
      assert.equal(classifyRemovalOutcome(null), 'none');
      assert.equal(classifyRemovalOutcome(undefined), 'none');
    },
  ],
  [
    'precedence: a typed sentence never collapses into failure_other, and the sub-line alone never beats a typed arm',
    () => {
      // A refused dialog that ALSO carries the failure modal's sub-line stays refused_review.
      const both = `Remove application\n${REFUSED_REVIEW_MISSING}\nNothing was submitted.`;
      assert.equal(classifyRemovalOutcome(both), 'refused_review');
      // A cancelled-run dialog inside a titled failure modal stays run_cancelled.
      const titled = `Remove application · shop-2\n${RUN_CANCELLED}`;
      assert.equal(classifyRemovalOutcome(titled), 'run_cancelled');
    },
  ],
  [
    'receipt rows need BOTH the registration name and a receipt fact word',
    () => {
      const rows = [
        'shop-2 no patch was asked removal requested',
        'shop-1 synced Healthly', // background list row sharing only the prefix-less name
        'shop-1 no patch was asked removal requested', // another registration's receipt
        'shop-2', // name alone, no fact word
        'Never attempted: shop-2', // note text — not a receipt row
      ];
      const got = receiptRowsOf(rows, 'shop-2');
      assert.deepEqual(got, ['shop-2 no patch was asked removal requested']);
      assert.deepEqual(receiptRowsOf(rows, 'shop-1'), [
        'shop-1 no patch was asked removal requested',
      ]);
      assert.deepEqual(receiptRowsOf(rows, ''), []);
      assert.deepEqual(receiptRowsOf(null, 'shop-2'), []);
      // A refusal receipt's classified kind alone: 'refused (' with the kind word.
      const refused = ['shop-2 refused (forbidden) — the delete was not accepted'];
      assert.deepEqual(receiptRowsOf(refused, 'shop-2'), refused);
      // Whitespace collapse: the probe's row text normalises the same way.
      const spaced = ['shop-2   no patch was asked   removal requested'];
      assert.deepEqual(receiptRowsOf(spaced, 'shop-2'), [
        'shop-2 no patch was asked removal requested',
      ]);
    },
  ],
];

let failed = 0;
for (const [name, test] of tests) {
  try {
    test();
    console.log(`PASS ${name}`);
  } catch (cause) {
    failed += 1;
    console.log(`FAIL ${name} — ${cause.message}`);
  }
}
console.log(`d6 remove-capture regressions: ${tests.length - failed}/${tests.length} passed`);
process.exit(failed > 0 ? 1 : 0);
