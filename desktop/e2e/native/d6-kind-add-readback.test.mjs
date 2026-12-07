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
import { Window } from 'happy-dom';
import {
  appProjectProbeSource,
  appProjectReadback,
  classifyCreatedReceipt,
  declaredEnvDecision,
  declaredEnvFacts,
  declaredEnvProbeSource,
  detailReadbackVerdict,
  distinctRowsVerdict,
  proposedRegistrationMatches,
} from './d6-kind-add-readback.mjs';
import {
  PROBE_SCRIPT,
  workloadAsksSource,
  workloadAsksVerdict,
  workloadPickSource,
} from './d6-kind-ui.mjs';

const REG = 'shop-2';
const PRIMARY = 'shop-front';

// ── WI-1177 — the real-DOM seam (happy-dom), over the REAL serialized probe scripts ──────
// The pre-WI-1177 live walk failed on rendered controls (WI-1174: `missing-picker` beside
// a two-surface ask count). The seam renders the product's real markup shapes, then runs
// the walk's OWN script strings — compiled with `new Function`, never a re-typed copy
// (the WI-1169 reviewer's harness discipline) — under two faithful models of the one
// WebKitGTK effects happy-dom cannot do: layout visibility (a truthy `offsetParent` on
// every rendered element, exactly as a shown control has) and `.eyebrow`'s CSS
// `text-transform: uppercase`, which changes WebKit's innerText (the RENDERED text) but
// never textContent — the exact cause the receipt recorded. No app, no WebDriver, no
// cluster, no network, no live target.
const renderDom = (bodyHtml) => {
  const { document } = new Window();
  document.body.innerHTML = bodyHtml;
  for (const el of document.querySelectorAll('*')) {
    try {
      Object.defineProperty(el, 'offsetParent', { value: document.body, configurable: true });
    } catch {
      // happy-dom without the property: its `undefined` still passes the scripts' `!== null`
    }
  }
  return document;
};
/** The WebKitGTK rendering fact on `.eyebrow` (and any other transformed class): innerText
    is re-cased by CSS, textContent is not. Applied to the elements the product's own
    stylesheet transforms (components.css `.eyebrow`). */
const applyWebKitCase = (document, selector = '.eyebrow') => {
  for (const el of document.querySelectorAll(selector)) {
    Object.defineProperty(el, 'innerText', {
      get: () => (el.textContent ?? '').toUpperCase(),
      configurable: true,
    });
  }
};
const runScript = (document, script) =>
  new Function('document', 'window', script)(document, document.defaultView);

// The wizard's Registration step as RegistrationStep.tsx + ChoiceCardGroup.tsx render it:
// fieldset.choice-cards under a legend.eyebrow, native radios carrying the semantic value,
// the card label spans (never CSS-transformed), the base-only note's positive sentence.
const WIZARD_BASE_ONLY = `
<div role="dialog">
  <fieldset class="choice-cards">
    <legend class="eyebrow">Declared environments</legend>
    <p class="field-hint" role="note">The manifest declares no environments — a base-only deploy.</p>
  </fieldset>
  <fieldset class="choice-cards">
    <legend class="eyebrow">AppProject</legend>
    <div class="choice-cards-grid" data-columns="4">
      <label class="choice-card"><input type="radio" class="sr-only" name="p" value="apps" checked><span class="choice-card-label">apps</span></label>
      <label class="choice-card"><input type="radio" class="sr-only" name="p" value="platform"><span class="choice-card-label">platform</span></label>
      <label class="choice-card"><input type="radio" class="sr-only" name="p" value="platform-providers"><span class="choice-card-label">platform-providers</span></label>
      <label class="choice-card"><input type="radio" class="sr-only" name="p" value="custom"><span class="choice-card-label">Custom</span></label>
    </div>
  </fieldset>
  <fieldset class="choice-cards">
    <legend class="eyebrow">Credential coverage gate</legend>
    <div class="choice-cards-grid" data-columns="2">
      <label class="choice-card"><input type="radio" class="sr-only" name="g" value="present" checked><span class="choice-card-label">present</span></label>
      <label class="choice-card"><input type="radio" class="sr-only" name="g" value="confirmed"><span class="choice-card-label">confirmed</span></label>
    </div>
  </fieldset>
</div>`;

// The declared-env fieldset when the manifest DECLARES environments: the env cards beside
// the explicit Base card (the picker the walk must make an explicit choice on).
const ENV_FIELDSET_DECLARED = `
<fieldset class="choice-cards">
  <legend class="eyebrow">Declared environments</legend>
  <div class="choice-cards-grid" data-columns="3">
    <label class="choice-card"><input type="radio" class="sr-only" name="declared-environments" value="staging"><span class="choice-card-label">staging</span></label>
    <label class="choice-card"><input type="radio" class="sr-only" name="declared-environments" value="prod"><span class="choice-card-label">prod</span></label>
    <label class="choice-card"><input type="radio" class="sr-only" name="declared-environments" value="base"><span class="choice-card-label">Base (no environment)</span><span class="choice-card-sub">no cluster default</span></label>
  </div>
</fieldset>`;

// The drill-in as AppStatusScreen.tsx renders both WI-1161 ask surfaces (plus a decoy
// section the scoped probes must never read): the picker's own `Read <name>` asks and the
// overview table's per-row asks.
const drillInHtml = ({ picked = null } = {}) => `
<div>
  <section style="display: grid; gap: 8;">
    <h2 style="margin: 0; font-size: 16;">Workloads of this registration</h2>
    <ul style="margin: 0; padding-left: 0; list-style: none; display: grid; gap: 6;">
      <li style="display: flex; gap: 8; align-items: center;">
        ${picked === 'checkout-api' ? '<button disabled>Selected: checkout-api</button>' : '<button>Read checkout-api</button>'}
        <span style="color: var(--fg-faint); font-size: 12;">namespace shop-ns</span>
      </li>
      <li style="display: flex; gap: 8; align-items: center;">
        <button>Read checkout-worker</button>
        <span style="color: var(--fg-faint); font-size: 12;">namespace shop-ns</span>
      </li>
    </ul>
  </section>
  <section style="display: grid; gap: 8;">
    <h2 style="margin: 0; font-size: 16;">Workload overview</h2>
    <table class="data-table">
      <thead><tr><th class="th-sort">Workload</th><th class="th-sort">Phase</th></tr></thead>
      <tbody>
        <tr><td>${picked === 'checkout-api' ? '<span style="font-size: 12;">Selected: checkout-api</span>' : '<button>checkout-api</button>'}</td><td>Running</td></tr>
        <tr><td><button>checkout-worker</button></td><td>Running</td></tr>
      </tbody>
    </table>
  </section>
  <section style="display: grid; gap: 8;">
    <h2 style="margin: 0; font-size: 16;">Logs</h2>
    <button>Read logs</button>
  </section>
</div>`;

// The detail page's facts readback (AppStatusScreen's Registration facts DataTable) and the
// apps list — with the uppercase th headers the real stylesheet applies.
const detailHtml = ({ project = 'apps', title = 'shop-2' } = {}) => `
<div>
  <h1>${title}</h1>
  <table class="data-table">
    <thead><tr><th class="th-sort">REGISTRATION FACTS</th></tr></thead>
    <tbody>
      <tr><td>Registration</td><td>shop-2</td></tr>
      <tr><td>Environment</td><td>base deploy</td></tr>
      <tr><td>Namespace</td><td>shop-ns</td></tr>
      <tr><td>Project</td><td>${project}</td></tr>
      <tr><td>Workloads</td><td>2</td></tr>
    </tbody>
  </table>
</div>`;

const listHtml = ({ rows } = {}) => `
<table class="data-table"><thead><tr><th class="th-sort">APPLICATIONS</th></tr></thead>
<tbody>${rows.map((r) => `<tr><td>${r}</td></tr>`).join('')}</tbody></table>`;

/** The recorded pre-WI-1177 probe bytes (the WI-1174 receipt's live lookups), kept here as
    the known-broken controls: on rendered wizard markup under the WebKit case model they
    MUST miss both fieldsets — that reproduction is the confirmed cause. */
const OLD_ENV_PROBE = `const d = [...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null).at(-1) ?? document;
       const fs = [...d.querySelectorAll('fieldset.choice-cards')].filter((f) => f.offsetParent !== null).find((f) => (f.querySelector('legend')?.innerText ?? '').trim() === 'Declared environments');
       if (!fs) return 'absent';
       const radios = [...fs.querySelectorAll('input[type="radio"]')];
       const note = (fs.textContent ?? '').includes('The manifest declares no environments');
       const base = radios.some((x) => [...(x.labels ?? [])].some((l) => (l.innerText ?? '').includes('Base (no environment)')));
       return 'r' + radios.length + ' n' + (note ? 1 : 0) + ' b' + (base ? 1 : 0);`;
const OLD_PROJECT_PROBE = `const d = [...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null).at(-1) ?? document;
       const fs = [...d.querySelectorAll('fieldset.choice-cards')].filter((f) => f.offsetParent !== null).find((f) => (f.querySelector('legend')?.innerText ?? '').trim() === 'AppProject');
       if (!fs) return 'missing-picker';
       const checked = fs.querySelector('input[type="radio"]:checked');
       if (!checked) return 'none-checked';
       return [...(checked.labels ?? [])].map((l) => (l.innerText ?? '').trim()).join(' ');`;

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

  // ── WI-1177 — the wizard probes on RENDERED controls under the WebKit case model ──────
  [
    'cause confirmed: the pre-WI-1177 innerText legend probes miss BOTH rendered fieldsets under WebKit\u2019s uppercase .eyebrow (the WI-1174 receipt)',
    () => {
      const document = renderDom(WIZARD_BASE_ONLY);
      applyWebKitCase(document);
      // The recorded lookups, verbatim, on the real markup: the legends' textContent say
      // 'Declared environments' and 'AppProject', but their innerText is the RENDERED
      // uppercase — both probes answer their missing sentinels.
      assert.equal(runScript(document, OLD_ENV_PROBE), 'absent');
      assert.equal(runScript(document, OLD_PROJECT_PROBE), 'missing-picker');
      // And the cause is exactly the re-casing: textContent stands, innerText moved.
      const legend = document.querySelector('fieldset .eyebrow');
      assert.equal(legend.textContent, 'Declared environments');
      assert.equal(legend.innerText, 'DECLARED ENVIRONMENTS');
    },
  ],
  [
    'the WI-1177 probes resolve both fieldsets by textContent on the same rendered wizard; the base-only facts ride the guarded proceed',
    () => {
      const document = renderDom(WIZARD_BASE_ONLY);
      applyWebKitCase(document); // the fix must hold under the very model that broke the old one
      const envSeen = runScript(document, declaredEnvProbeSource());
      assert.equal(envSeen, 'r0 n1 b0');
      const envFacts = declaredEnvFacts(envSeen);
      assert.deepEqual(envFacts, {
        fieldsetPresent: true,
        radioCount: 0,
        saysBaseOnly: true,
        baseCardPresent: false,
      });
      const decision = declaredEnvDecision(envFacts);
      assert.equal(decision.action, 'proceed');
      assert.match(decision.why, /positive note/);
      const projectSeen = runScript(document, appProjectProbeSource());
      assert.equal(projectSeen, '{"value":"apps"}');
      const project = appProjectReadback(projectSeen);
      assert.equal(project.ok, true, project.problem ?? '');
      assert.equal(project.value, 'apps');
    },
  ],
  [
    'the declared-env probe binds the real selectable markup to the explicit pick-base decision, Base card found by textContent',
    () => {
      // TWO declared-env fieldsets in one view are ambiguous — the walk refuses rather
      // than resolve one (the probe searches the whole active view here: no dialog).
      const bothDocument = renderDom(`${ENV_FIELDSET_DECLARED}${ENV_FIELDSET_DECLARED}`);
      assert.equal(runScript(bothDocument, declaredEnvProbeSource()), 'ambiguous');
      const decision = declaredEnvDecision(declaredEnvFacts('ambiguous'));
      assert.equal(decision.action, 'refuse');
      // The single real declared fieldset: three options, the explicit Base card found
      // through its nested label spans' textContent.
      const one = renderDom(ENV_FIELDSET_DECLARED);
      applyWebKitCase(one);
      const seen = runScript(one, declaredEnvProbeSource());
      assert.equal(seen, 'r3 n0 b1');
      assert.equal(declaredEnvDecision(declaredEnvFacts(seen)).action, 'pick-base');
    },
  ],
  [
    'the AppProject readback rejects wrong, custom, unchecked, missing, ambiguous and unintelligible answers — exact native value only',
    () => {
      const checked = (value) =>
        WIZARD_BASE_ONLY.replaceAll('value="apps" checked', `value="${value}" checked`);
      // A wrong preset is named: exact equality, never a prefix or hint.
      const wrong = appProjectReadback(
        runScript(renderDom(checked('platform')), appProjectProbeSource()),
      );
      assert.equal(wrong.ok, false);
      assert.equal(wrong.value, 'platform');
      assert.match(wrong.problem, /platform, not apps/);
      const custom = appProjectReadback(
        runScript(renderDom(checked('custom')), appProjectProbeSource()),
      );
      assert.equal(custom.ok, false);
      assert.match(custom.problem, /custom, not apps/);
      // Unchecked: the sentinel is the failure, never a silent pass.
      const unchecked = appProjectReadback(
        runScript(renderDom(WIZARD_BASE_ONLY.replaceAll(' checked', '')), appProjectProbeSource()),
      );
      assert.equal(unchecked.ok, false);
      assert.match(unchecked.problem, /none-checked/);
      // Missing picker: the sentinel is the failure.
      const missing = appProjectReadback(
        runScript(
          renderDom(
            WIZARD_BASE_ONLY.replace(/<fieldset class="choice-cards">[\s\S]*?<\/fieldset>/g, ''),
          ),
          appProjectProbeSource(),
        ),
      );
      assert.equal(missing.ok, false);
      assert.match(missing.problem, /missing-picker/);
      // Two AppProject fieldsets in the one active view: ambiguous, never resolved to
      // the first.
      const projectFieldset = WIZARD_BASE_ONLY.match(
        /<fieldset class="choice-cards">\s*<legend class="eyebrow">AppProject[\s\S]*?<\/fieldset>/,
      )[0];
      const ambiguous = appProjectReadback(
        runScript(renderDom(`${projectFieldset}${projectFieldset}`), appProjectProbeSource()),
      );
      assert.equal(ambiguous.ok, false);
      assert.match(ambiguous.problem, /ambiguous-picker/);
      // Unintelligible answers stay failures.
      assert.equal(appProjectReadback('null').ok, false);
      assert.equal(appProjectReadback('').ok, false);
      assert.equal(appProjectReadback(undefined).ok, false);
      // And the native value reading is immune to label re-casing: even if CSS uppercased
      // the card labels, the radio's value attribute is the judged identity.
      const cased = renderDom(WIZARD_BASE_ONLY);
      applyWebKitCase(cased, '.choice-card-label');
      const casedProject = appProjectReadback(runScript(cased, appProjectProbeSource()));
      assert.equal(casedProject.ok, true, casedProject.problem ?? '');
      assert.equal(casedProject.value, 'apps');
    },
  ],

  // ── WI-1177 — the drill-in's two ask surfaces, scoped by section, on real markup ───────
  [
    'the scoped asks verdict passes the real two-surface drill-in, while the page-wide count reproduces the WI-1174 receipt failure',
    () => {
      const document = renderDom(drillInHtml({}));
      const seen = runScript(document, workloadAsksSource());
      const verdict = workloadAsksVerdict(seen, {
        selected: 'checkout-api',
        siblings: ['checkout-worker'],
      });
      assert.equal(verdict.ok, true, verdict.problems.join('; '));
      assert.deepEqual(verdict.pickerChosen, []);
      assert.deepEqual(verdict.overviewChosen, []);
      // The decoy Logs section was never read: no 'Read logs' ask anywhere in the answer.
      assert.ok(!String(seen).includes('Read logs'));
      // THE RECEIPT, reproduced from the same rendered DOM: a page-wide button list over
      // the old `[<name>, Read <name>]` filter counts BOTH surfaces — 4, never 2.
      const flatButtons = [...document.querySelectorAll('button')]
        .map((b) => (b.textContent ?? '').replace(/\s+/g, ' ').trim())
        .filter((t) =>
          ['checkout-api', 'checkout-worker'].some((n) => [n, `Read ${n}`].includes(t)),
        );
      assert.deepEqual(flatButtons, [
        'Read checkout-api',
        'Read checkout-worker',
        'checkout-api',
        'checkout-worker',
      ]);
      assert.equal(flatButtons.length, 4);
      assert.notEqual(4, 1 + 1); // the old assertion's arithmetic, for the record
    },
  ],
  [
    'the pick resolves exactly the picker\u2019s own ask — never the overview\u2019s bare-name look-alike, never a chosen or ambiguous control',
    () => {
      const document = renderDom(drillInHtml({}));
      const pickerAsk = document.querySelector('section ul li:first-child button');
      const overviewAsk = [...document.querySelectorAll('table button')].find(
        (b) => (b.textContent ?? '').trim() === 'checkout-api',
      );
      assert.notEqual(pickerAsk, undefined);
      assert.notEqual(overviewAsk, undefined);
      const picked = runScript(document, workloadPickSource('checkout-api'));
      assert.equal(picked, pickerAsk, 'the picker\u2019s own button, and nothing else');
      assert.notEqual(picked, overviewAsk);
      // Both interpolated positions compile and resolve their own identity.
      const other = runScript(document, workloadPickSource('checkout-worker'));
      assert.equal(other, document.querySelector('section ul li:nth-child(2) button'));
      // A name with no picker ask is false, never a nearest look-alike.
      assert.equal(runScript(document, workloadPickSource('checkout-other')), false);
      // A chosen ask (disabled `Selected: <name>`) is not clickable: false, exactly.
      const chosenDocument = renderDom(drillInHtml({ picked: 'checkout-api' }));
      assert.equal(runScript(chosenDocument, workloadPickSource('checkout-api')), false);
      assert.notEqual(
        runScript(chosenDocument, workloadPickSource('checkout-worker')),
        false,
        'the sibling ask still resolves on the chosen render',
      );
    },
  ],
  [
    'the chosen state is exact, agreed by both surfaces, and every miss is named',
    () => {
      const chosen = workloadAsksVerdict(
        runScript(renderDom(drillInHtml({ picked: 'checkout-api' })), workloadAsksSource()),
        { selected: 'checkout-api', siblings: ['checkout-worker'] },
      );
      assert.equal(chosen.ok, true, chosen.problems.join('; '));
      assert.deepEqual(chosen.pickerChosen, ['checkout-api']);
      assert.deepEqual(chosen.overviewChosen, ['checkout-api']);
      // The surfaces must DISAGREE loudly: the overview claiming the sibling chosen while
      // the picker does not names both directions.
      const disagreeing = renderDom(
        drillInHtml({ picked: 'checkout-api' }).replace(
          '<button>checkout-worker</button></td>',
          '<span style="font-size: 12;">Selected: checkout-worker</span></td>',
        ),
      );
      const disagreement = workloadAsksVerdict(runScript(disagreeing, workloadAsksSource()), {
        selected: 'checkout-api',
        siblings: ['checkout-worker'],
      });
      assert.equal(disagreement.ok, false);
      assert.ok(
        disagreement.problems.some((p) => p.includes('overview shows checkout-worker chosen')),
        JSON.stringify(disagreement.problems),
      );
      // An enabled `Selected:` ask, a disabled `Read` ask, an extra picker ask, a missing
      // overview and an ambiguous picker each fail with their own miss.
      const enabledChosen = workloadAsksVerdict(
        JSON.stringify({
          picker: [{ t: 'Selected: checkout-api', d: false }],
          overview: ['Selected: checkout-api'],
        }),
        { selected: 'checkout-api', siblings: [] },
      );
      assert.ok(enabledChosen.problems.some((p) => p.includes('not disabled')));
      const disabledRead = workloadAsksVerdict(
        JSON.stringify({
          picker: [{ t: 'Read checkout-api', d: true }],
          overview: ['checkout-api'],
        }),
        { selected: 'checkout-api', siblings: [] },
      );
      assert.ok(disabledRead.problems.some((p) => p.includes('disabled')));
      const extraAsk = workloadAsksVerdict(
        JSON.stringify({
          picker: [
            { t: 'Read checkout-api', d: false },
            { t: 'Read checkout-worker', d: false },
            { t: 'Read logs', d: false },
          ],
          overview: ['checkout-api', 'checkout-worker'],
        }),
        { selected: 'checkout-api', siblings: ['checkout-worker'] },
      );
      assert.equal(extraAsk.ok, false);
      assert.ok(extraAsk.problems.some((p) => p.includes('unexpected asks')));
      const noOverview = workloadAsksVerdict(
        JSON.stringify({ picker: [{ t: 'Read checkout-api', d: false }], overview: 0 }),
        { selected: 'checkout-api', siblings: [] },
      );
      assert.equal(noOverview.ok, false);
      assert.ok(noOverview.problems.some((p) => p.includes('Workload overview')));
      const ambiguousPicker = workloadAsksVerdict(
        JSON.stringify({ picker: 2, overview: ['checkout-api'] }),
        { selected: 'checkout-api', siblings: [] },
      );
      assert.equal(ambiguousPicker.ok, false);
      assert.ok(ambiguousPicker.problems.some((p) => p.includes('2 stand')));
      assert.equal(
        workloadAsksVerdict('garbage', { selected: 'x', siblings: [] }).ok,
        false,
        'an unintelligible answer is never a pass',
      );
    },
  ],

  // ── WI-1177 — the add-second readback selectors, bound to the REAL probe script ────────
  [
    'the REAL DataTable row contract (fused cells) rides the REAL PROBE_SCRIPT: the identity and project rows match exactly, uppercase th cannot re-case them, and the pre-fix space expectation is proven impossible',
    () => {
      const document = renderDom(detailHtml({}));
      applyWebKitCase(document, 'th'); // the stylesheet's own uppercase table headers
      const seen = JSON.parse(runScript(document, PROBE_SCRIPT));
      // THE REAL DOM CONTRACT: React renders `<td>Registration</td><td>shop-2</td>`
      // adjacent — the row's textContent fuses to `Registrationshop-2`. The pre-WI-1177
      // verdict demanded `Registration shop-2` and could NEVER have matched this row —
      // the same false-negative class as the receipt's two failures, on a stage the
      // aborted walks never reached.
      assert.deepEqual(seen.rows.slice(0, 5), [
        'Registrationshop-2',
        'Environmentbase deploy',
        'Namespaceshop-ns',
        'Projectapps',
        'Workloads2',
      ]);
      assert.equal(
        seen.rows.some((r) => r === 'Registration shop-2'),
        false,
        'the space-joined row the old verdict demanded does not exist in the real DOM',
      );
      const verdict = detailReadbackVerdict(seen, { registration: REG, project: 'apps' });
      assert.equal(verdict.ok, true, JSON.stringify(verdict));
      assert.equal(verdict.identityRow, 'Registrationshop-2');
      assert.equal(verdict.projectRow, 'Projectapps');
      // A rendered wrong project is a named miss, exactly as live.
      const wrong = detailReadbackVerdict(
        JSON.parse(runScript(renderDom(detailHtml({ project: 'platform' })), PROBE_SCRIPT)),
        { registration: REG, project: 'apps' },
      );
      assert.equal(wrong.ok, false);
      assert.ok(wrong.problems.some((p) => p.includes('Project apps')));
      // A superset identity or heading matches neither shape.
      const superset = detailReadbackVerdict(
        JSON.parse(runScript(renderDom(detailHtml({ title: 'shop-2-staging' })), PROBE_SCRIPT)),
        { registration: REG, project: 'apps' },
      );
      assert.equal(superset.ok, false);
      const supersetRows = detailReadbackVerdict(
        JSON.parse(
          runScript(
            renderDom(detailHtml({}).replace('<td>shop-2</td>', '<td>shop-2-staging</td>')),
            PROBE_SCRIPT,
          ),
        ),
        { registration: REG, project: 'apps' },
      );
      assert.equal(supersetRows.ok, false);
      assert.ok(supersetRows.problems.some((p) => p.includes('Registration shop-2')));
    },
  ],
  [
    'the REAL DataTable component, client-rendered, answers the fused rows the fixed verdict matches — component truth, not hand markup',
    async () => {
      const { GlobalRegistrator } = await import('@happy-dom/global-registrator');
      GlobalRegistrator.register();
      const React = (await import('react')).default ?? (await import('react'));
      const reactClient = await import('react-dom/client');
      const { DataTable } = await import('../../src/components/DataTable.tsx');
      const el = React.createElement(DataTable, {
        label: 'Registration facts of shop-2',
        columns: [
          { id: 'fact', header: 'Fact', headerHidden: true, cell: (r) => r.fact },
          { id: 'value', header: 'Value', headerHidden: true, cell: (r) => r.value },
        ],
        rows: [
          { fact: 'Registration', value: 'shop-2' },
          { fact: 'Namespace', value: 'shop-ns' },
          { fact: 'Project', value: 'apps' },
        ],
        rowKey: (r) => r.fact,
        sort: { column: 'fact', direction: 'ascending' },
        onSort: () => undefined,
        empty: 'The read named no facts.',
      });
      document.body.innerHTML = '<h1>shop-2</h1>';
      const host = document.createElement('div');
      document.body.appendChild(host);
      const root = reactClient.createRoot(host);
      root.render(el);
      await new Promise((resolve) => setTimeout(resolve, 30));
      const seen = JSON.parse(runScript(document, PROBE_SCRIPT));
      const verdict = detailReadbackVerdict(seen, { registration: REG, project: 'apps' });
      assert.equal(verdict.ok, true, JSON.stringify({ verdict, rows: seen.rows }));
      assert.equal(verdict.identityRow, 'Registrationshop-2');
      assert.equal(verdict.projectRow, 'Projectapps');
      root.unmount();
    },
  ],
  [
    'distinctRowsVerdict passes the rendered list rows through the REAL PROBE_SCRIPT; a rendered conflation still fails',
    () => {
      const good = JSON.parse(
        runScript(
          renderDom(
            listHtml({
              rows: [
                'shop-front web acme-ns Synced Healthy',
                'shop-2 shop acme2-ns Synced Healthy',
              ],
            }),
          ),
          PROBE_SCRIPT,
        ),
      );
      const verdict = distinctRowsVerdict(good.rows, { primary: PRIMARY, second: REG });
      assert.equal(verdict.ok, true, JSON.stringify(verdict));
      assert.notEqual(verdict.primaryRow, verdict.secondRow);
      const conflated = JSON.parse(
        runScript(
          renderDom(listHtml({ rows: ['shop-front shop-2 both names one row'] })),
          PROBE_SCRIPT,
        ),
      );
      const conflict = distinctRowsVerdict(conflated.rows, { primary: PRIMARY, second: REG });
      assert.equal(conflict.ok, false);
      assert.ok(conflict.problems.some((p) => p.includes('SAME row')));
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
