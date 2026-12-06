// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1172 focused PURE regressions for the add stage's post-Add readback helpers
// (d6-kind-add-readback.mjs), in the canonical-side style of the other native checks
// (d6-kind-choice-guard.test.mjs): fake probe views and dialog strings — no app, no
// WebDriver, no cluster, no network. The accepted product behavior they bind:
// 372c721b (the created registration's EXACT readback: the detail page's own rendered
// identity + AppProject, then the distinct-rows list proof) beside 0fa24a7a (the
// coverage receipt acknowledged ONLY when positively identified). Run FOCUSED via
// `bun e2e/native/d6-kind-add-readback.test.mjs` from desktop/.
import assert from 'node:assert/strict';
import {
  classifyCreatedReceipt,
  declaredEnvDecision,
  detailReadbackVerdict,
  distinctRowsVerdict,
  proposedRegistrationMatches,
} from './d6-kind-add-readback.mjs';

const REG = 'shop-2';
const PRIMARY = 'shop-front';

// A probe view as the walk's probe reports one: headings and whitespace-collapsed rows.
const view = ({ titles = [], rows = [] } = {}) => ({ titles, rows });

const tests = [
  [
    'classifyCreatedReceipt: the coverage receipt is identified only by its own headline and honest gap',
    () => {
      const receipt = [
        'Registered shop-2.',
        'No credential covering https://git.example.com/acme/shop was found — the registration carries no confirmed coverage.',
        'Register it with AppRafter from your terminal',
        'Done',
      ].join('\n');
      assert.equal(classifyCreatedReceipt(receipt, REG), 'identified');
      // The toast is NOT the receipt — and the PERIOD IS NOT THE DISCRIMINATOR: the
      // toast lives in the role="status" live region (never a dialog the walk reads),
      // and the identification is the honest gap beside the created name. A toast-shaped
      // line without the gap stays foreign even without the period:
      assert.equal(
        classifyCreatedReceipt('Registered shop-2 on target kind-demo.', REG),
        'foreign',
      );
      // …and a period directly after the name WITHOUT the gap is still not a receipt:
      assert.equal(classifyCreatedReceipt('Registered shop-2.', REG), 'foreign');
      assert.equal(
        classifyCreatedReceipt('Registered shop-2. on target kind-demo', REG),
        'foreign',
      );
      // The empty/absent dialog (the plain accepted end) is `none`.
      assert.equal(classifyCreatedReceipt('', REG), 'none');
      assert.equal(classifyCreatedReceipt(null, REG), 'none');
      // A refusal or any other modal is foreign, never clicked.
      assert.equal(
        classifyCreatedReceipt(
          'An Application named shop-2 already exists — nothing was prepared.',
          REG,
        ),
        'foreign',
      );
    },
  ],
  [
    'classifyCreatedReceipt: a receipt naming ANOTHER registration stays foreign',
    () => {
      const other = [
        'Registered other-reg.',
        'No credential covering https://git.example.com/acme/other was found — the registration carries no confirmed coverage.',
      ].join('\n');
      assert.equal(classifyCreatedReceipt(other, REG), 'foreign');
      // And a near-miss headline (superset name) is foreign too.
      const superset = [
        'Registered shop-2-staging.',
        'No credential covering https://git.example.com/acme/shop was found — the registration carries no confirmed coverage.',
      ].join('\n');
      assert.equal(classifyCreatedReceipt(superset, REG), 'foreign');
    },
  ],
  [
    'proposedRegistrationMatches: the wizard\u2019s own derivation must name exactly the expected registration',
    () => {
      assert.equal(
        proposedRegistrationMatches('Argo CD will register ‘shop-2’.', REG),
        true,
        'the rendered typographic quotes are the UI\u2019s own shape',
      );
      assert.equal(proposedRegistrationMatches("Argo CD will register 'shop-2'.", REG), true);
      assert.equal(
        proposedRegistrationMatches('Argo CD will register ‘shop-2’.', 'shop'),
        false,
        'a superset name never matches',
      );
      assert.equal(
        proposedRegistrationMatches('Argo CD will register ‘shop-2’.', 'shop-2-staging'),
        false,
      );
      assert.equal(
        proposedRegistrationMatches('the wizard stands ready', REG),
        false,
        'a missing hint is a miss',
      );
      assert.equal(
        proposedRegistrationMatches('Argo CD will register ‘’.', ''),
        false,
        'an empty expectation refuses',
      );
    },
  ],
  [
    'declaredEnvDecision: the fieldset\u2019s real facts decide — the positive base-only note with ZERO options proceeds, selectable options require the explicit Base, everything else refuses',
    () => {
      // THE REVIEWED COMPATIBILITY CASE: the product renders the fieldset even for a
      // base-only manifest — its own positive note ("The manifest declares no
      // environments — a base-only deploy.") with ZERO radios is the proceed fact.
      const baseOnly = declaredEnvDecision({
        fieldsetPresent: true,
        radioCount: 0,
        saysBaseOnly: true,
        baseCardPresent: false,
      });
      assert.equal(baseOnly.action, 'proceed', baseOnly.why);
      // No fieldset at all (the read answered no facts) proceeds, as before.
      assert.equal(
        declaredEnvDecision({
          fieldsetPresent: false,
          radioCount: 0,
          saysBaseOnly: false,
          baseCardPresent: false,
        }).action,
        'proceed',
      );
      assert.equal(declaredEnvDecision({}).action, 'proceed');
      // Selectable environments REQUIRE the explicit Base pick.
      assert.equal(
        declaredEnvDecision({
          fieldsetPresent: true,
          radioCount: 3,
          saysBaseOnly: false,
          baseCardPresent: true,
        }).action,
        'pick-base',
      );
      // An EMPTY fieldset without the positive note is never proof of base: refuse.
      assert.equal(
        declaredEnvDecision({
          fieldsetPresent: true,
          radioCount: 0,
          saysBaseOnly: false,
          baseCardPresent: false,
        }).action,
        'refuse',
      );
      // Options without the Base card are unmakeable: refuse.
      assert.equal(
        declaredEnvDecision({
          fieldsetPresent: true,
          radioCount: 3,
          saysBaseOnly: false,
          baseCardPresent: false,
        }).action,
        'refuse',
      );
      // Options BESIDE the base-only note are inconsistent facts: refuse.
      assert.equal(
        declaredEnvDecision({
          fieldsetPresent: true,
          radioCount: 3,
          saysBaseOnly: true,
          baseCardPresent: true,
        }).action,
        'refuse',
      );
      // An impossible zero-option "Base card" flag refuses (no options to carry it).
      assert.equal(
        declaredEnvDecision({
          fieldsetPresent: true,
          radioCount: 0,
          saysBaseOnly: true,
          baseCardPresent: true,
        }).action,
        'refuse',
      );
      // An unintelligible option count (a broken probe) refuses, never guesses.
      assert.equal(
        declaredEnvDecision({
          fieldsetPresent: true,
          radioCount: -1,
          saysBaseOnly: false,
          baseCardPresent: false,
        }).action,
        'refuse',
      );
      assert.equal(
        declaredEnvDecision({
          fieldsetPresent: true,
          radioCount: Number.NaN,
          saysBaseOnly: false,
          baseCardPresent: false,
        }).action,
        'refuse',
      );
    },
  ],
  [
    'detailReadbackVerdict: exact identity and project rows beside the page\u2019s own heading pass',
    () => {
      const good = view({
        titles: ['shop-2', 'Argo CD conditions'],
        rows: [
          'Registration shop-2',
          'Environment base deploy',
          'Namespace shop-ns',
          'Project apps',
          'Workloads 1',
        ],
      });
      const verdict = detailReadbackVerdict(good, { registration: REG, project: 'apps' });
      assert.equal(verdict.ok, true, JSON.stringify(verdict));
      assert.equal(verdict.identityRow, 'Registration shop-2');
      assert.equal(verdict.projectRow, 'Project apps');
    },
  ],
  [
    'detailReadbackVerdict: a toast-named or cached string can never pass for the readback',
    () => {
      // The heading is there, but the FACTS ROWS answered a different registration —
      // the toast/cached name alone is never a pass.
      const cached = view({
        titles: ['shop-2'],
        rows: ['Registration other-reg', 'Project apps'],
      });
      const verdict = detailReadbackVerdict(cached, { registration: REG, project: 'apps' });
      assert.equal(verdict.ok, false);
      assert.ok(
        verdict.problems.some((p) => p.includes('Registration shop-2')),
        JSON.stringify(verdict),
      );
      // A superset identity row is not the exact row either.
      const superset = view({
        titles: ['shop-2'],
        rows: ['Registration shop-2-staging', 'Project apps'],
      });
      assert.equal(
        detailReadbackVerdict(superset, { registration: REG, project: 'apps' }).ok,
        false,
      );
      // The project row must be exact too: unmeasured or wrong project fails.
      const unmeasured = view({
        titles: ['shop-2'],
        rows: ['Registration shop-2', 'Project unmeasured'],
      });
      assert.equal(
        detailReadbackVerdict(unmeasured, { registration: REG, project: 'apps' }).ok,
        false,
      );
      // And the heading itself must be exact, not a containing string.
      const looseTitle = view({
        titles: ['shop-2-staging'],
        rows: ['Registration shop-2', 'Project apps'],
      });
      assert.equal(
        detailReadbackVerdict(looseTitle, { registration: REG, project: 'apps' }).ok,
        false,
      );
    },
  ],
  [
    'distinctRowsVerdict: two registrations in two distinct rows pass; same-row conflation, gaps and duplicates fail',
    () => {
      const good = distinctRowsVerdict(
        ['shop-front web acme-ns Synced Healthy', 'shop-2 shop acme2-ns Synced Healthy'],
        { primary: PRIMARY, second: REG },
      );
      assert.equal(good.ok, true, JSON.stringify(good));
      assert.notEqual(good.primaryRow, good.secondRow);
      // The old both-present wait, made stricter: the same row carrying both names is a conflation.
      const conflated = distinctRowsVerdict(['shop-front shop-2 both names one row'], {
        primary: PRIMARY,
        second: REG,
      });
      assert.equal(conflated.ok, false);
      assert.ok(
        conflated.problems.some((p) => p.includes('SAME row')),
        JSON.stringify(conflated),
      );
      // A missing row fails with its own miss.
      const missing = distinctRowsVerdict(['shop-front web acme-ns Synced Healthy'], {
        primary: PRIMARY,
        second: REG,
      });
      assert.equal(missing.ok, false);
      assert.ok(
        missing.problems.some((p) => p.includes('second registration')),
        JSON.stringify(missing),
      );
      // A duplicate row fails too.
      const duplicate = distinctRowsVerdict(
        ['shop-front web acme-ns', 'shop-front web acme-ns', 'shop-2 shop acme2-ns'],
        { primary: PRIMARY, second: REG },
      );
      assert.equal(duplicate.ok, false);
      assert.ok(
        duplicate.problems.some((p) => p.includes('primary registration')),
        JSON.stringify(duplicate),
      );
    },
  ],
];

let failed = 0;
for (const [name, test] of tests) {
  try {
    const outcome = test();
    if (outcome && typeof outcome.then === 'function') {
      await outcome;
    }
    console.log(`PASS ${name}`);
  } catch (cause) {
    failed += 1;
    console.log(`FAIL ${name} — ${cause.message}`);
  }
}
console.log(`d6 add-readback regressions: ${tests.length - failed}/${tests.length} passed`);
process.exit(failed > 0 ? 1 : 0);
