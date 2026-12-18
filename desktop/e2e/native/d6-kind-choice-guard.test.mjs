// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1145 focused PURE regressions for the two live-proven driver repairs reconciled from
// the WI-1137 passing run into the checked-in walk:
// 1. the radio/checkbox finder (d6-kind-ui.mjs choiceFindSource) must accept the caller's
//    unambiguous PREFIX, not exact equality only — the UI renders option labels truncated
//    (title and description join on one line, ellipsis included), so the Remove dialog's
//    data-choice radio pair ("Remove the synced resou…") is invisible to exact-only
//    matching, and it is a RADIO, so a checkbox-kind lookup can never see it either;
// 2. confirmPlan must read the typed guard back (guardValue): the named identity the
//    mutation was authorized with is recorded before any outcome is judged — while the
//    password, though typed, is never recorded anywhere.
// PROVENANCE: the LIVE pass stays attributed to the WI-1137 passing-driver bytes (SHA256
// recorded in target/wi1145-inputs/sha256.json; results in verified-eleven-actions.json).
// These checks are canonical-side pure regressions: a fake DOM and mocked driver calls —
// no app, no WebDriver, no cluster, no network. Run FOCUSED via
// `bun e2e/native/d6-kind-choice-guard.test.mjs` from desktop/.
import assert from 'node:assert/strict';
import { choiceFindSource, confirmPlan } from './d6-kind-ui.mjs';

// A visible input as the finder's expression reads it: value attribute, aria-label, and
// label elements whose first innerText line is the visible (possibly truncated) label.
const visibleInput = ({ type, value = '', ariaLabel = '', labelTexts = [], checked = false }) => ({
  type,
  value,
  checked,
  getAttribute: (name) => (name === 'aria-label' ? ariaLabel : null),
  labels: labelTexts.map((text) => ({ innerText: text })),
});

// The one topmost visible dialog the finder searches inside.
const fakeDocument = (inputs) => {
  const dialog = {
    offsetParent: {},
    closest: () => null,
    querySelectorAll: (selector) => {
      const kind = /input\[type="([^"]+)"\]/.exec(selector)?.[1] ?? '';
      return inputs.filter((x) => x.type === kind);
    },
  };
  return {
    querySelectorAll: (selector) =>
      selector.includes('[role="dialog"]') || selector.includes('[role="alertdialog"]')
        ? [dialog]
        : [],
  };
};

const runFind = (kind, arg, inputs) =>
  new Function('document', `return (${choiceFindSource(kind, JSON.stringify(arg))});`)(
    fakeDocument(inputs),
  );

// The live-proven Remove dialog DOM: the scope radio pair plus the data-choice RADIO pair
// whose label text the UI itself truncates with an ellipsis.
const REMOVE_DIALOG_INPUTS = [
  visibleInput({ type: 'radio', labelTexts: ['Only this registration (shop-2)'] }),
  visibleInput({ type: 'radio', labelTexts: ['Remove the synced resou…'] }),
  visibleInput({ type: 'radio', labelTexts: ['Keep the synced resour…'] }),
];

const tests = [
  [
    'the data-choice finder matches the truncated radio label by unambiguous prefix',
    () => {
      const got = runFind('radio', 'Remove the synced res', REMOVE_DIALOG_INPUTS);
      assert.equal(
        got,
        REMOVE_DIALOG_INPUTS[1],
        'the truncated "Remove the synced resou…" radio must be found by its prefix',
      );
      assert.notEqual(
        got,
        REMOVE_DIALOG_INPUTS[2],
        'the "Keep the synced resour…" radio must not match',
      );
    },
  ],
  [
    'the finder still honors exact labels, aria-labels, and value attributes',
    () => {
      const inputs = [
        visibleInput({ type: 'radio', value: 'remove-synced' }),
        visibleInput({ type: 'radio', ariaLabel: 'Remove the synced resources' }),
        visibleInput({ type: 'radio', labelTexts: ['Remove the synced resources too'] }),
        visibleInput({ type: 'radio', labelTexts: ['Something else entirely'] }),
      ];
      assert.equal(runFind('radio', 'remove-synced', inputs), inputs[0], 'value attribute match');
      assert.equal(
        runFind('radio', 'Remove the synced resources', inputs),
        inputs[1],
        'aria-label match',
      );
      assert.equal(
        runFind('radio', 'Remove the synced resources too', inputs),
        inputs[2],
        'exact label match',
      );
      assert.equal(runFind('radio', 'No such choice', inputs), false, 'no false match');
    },
  ],
  [
    'exact-only matching cannot see the truncated label, and a checkbox kind cannot see a radio',
    () => {
      // The pre-reconciliation canonical call — full label, checkbox kind — provably finds
      // nothing on the live DOM: this is the defect the reconciliation fixes.
      assert.equal(
        runFind('checkbox', 'Remove the synced resources too', REMOVE_DIALOG_INPUTS),
        false,
        'the checked-in exact+checkbox lookup must stay known-broken on the live DOM',
      );
      assert.equal(
        runFind('radio', 'Remove the synced resources too', REMOVE_DIALOG_INPUTS),
        false,
        'even the right kind misses under the full (untruncated) label: the prefix is required',
      );
    },
  ],
  [
    'confirmPlan reads the typed guard back, types the password, and records no secret',
    () => {
      const PASSWORD = 'synthetic-fixture-password';
      const guardSends = [];
      const passwordSends = [];
      const scripts = [];
      let presses = 0;
      const app = {
        query: async (method, url, body = {}) => {
          if (method === 'POST' && url.startsWith('/element/')) {
            if (url.includes('g1')) guardSends.push({ url, text: body.text });
            if (url.includes('p1')) passwordSends.push({ url, text: body.text });
            return {};
          }
          if (method === 'POST' && url === '/execute/sync') {
            scripts.push(String(body.script ?? ''));
            if (String(body.script ?? '').includes('.confirm-require input')) return 'shop-2';
            return false; // the submit button is gone → the confirm settled
          }
          return null;
        },
      };
      const ui = {
        waitNode: async () => ({ ELEMENT: 'submit-1' }),
        dialogText: async () => 'Remove application — the reviewed plan',
        dom: async (script) => {
          if (script.includes('.confirm-require input')) return { ELEMENT: 'g1' };
          if (script.includes('.confirm-password input')) return { ELEMENT: 'p1' };
          return false;
        },
        pressElement: async () => {
          presses += 1;
        },
      };
      return confirmPlan(app, ui, {
        confirmLabel: 'Remove application',
        guardText: 'shop-2',
        password: PASSWORD,
        timeoutMs: 5_000,
      }).then((result) => {
        assert.equal(result.dialog, true, 'the dialog was present');
        assert.equal(
          result.previewText,
          'Remove application — the reviewed plan',
          'the plan preview was recorded before activation',
        );
        assert.equal(result.guardValue, 'shop-2', 'the typed guard was read back');
        assert.equal(result.passwordTyped, true, 'the password field was typed');
        assert.deepEqual(
          guardSends,
          [{ url: '/element/g1/value', text: 'shop-2' }],
          'exactly one guard typing send, with the registration name',
        );
        assert.deepEqual(
          passwordSends,
          [{ url: '/element/p1/value', text: PASSWORD }],
          'exactly one password typing send',
        );
        assert.equal(
          presses,
          1,
          'the submit was activated exactly once — never a retry of an uncertain mutation',
        );
        assert.ok(
          scripts.some((s) => s.includes('.confirm-require input')),
          'the guard readback queried the guard field',
        );
        const shown = JSON.stringify(result);
        assert.ok(!shown.includes(PASSWORD), 'the password never rides on the result');
        assert.ok(!('password' in result), 'the result carries no password field');
      });
    },
  ],
  [
    'a guard mismatch is carried as the actual value, never silently normalized',
    () => {
      const app = {
        query: async (method, url, body = {}) => {
          if (method === 'POST' && url.startsWith('/element/')) return {};
          if (method === 'POST' && url === '/execute/sync') {
            if (String(body.script ?? '').includes('.confirm-require input')) return '';
            return false;
          }
          return null;
        },
      };
      const ui = {
        waitNode: async () => ({ ELEMENT: 'submit-1' }),
        dialogText: async () => 'Remove application — the reviewed plan',
        dom: async (script) =>
          script.includes('.confirm-require input') ? { ELEMENT: 'g1' } : false,
        pressElement: async () => {},
      };
      return confirmPlan(app, ui, {
        confirmLabel: 'Remove application',
        guardText: 'shop-2',
        password: 'pw',
        timeoutMs: 5_000,
      }).then((result) => {
        assert.equal(
          result.guardValue,
          '',
          'an empty readback stays empty: the caller asserts it as a FAIL, no false green',
        );
      });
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
console.log(`d6 choice/guard regressions: ${tests.length - failed}/${tests.length} passed`);
process.exit(failed > 0 ? 1 : 0);
