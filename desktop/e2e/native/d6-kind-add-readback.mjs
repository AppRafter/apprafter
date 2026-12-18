// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1172 — the post-Add readback vocabulary of the kind walk's add stage, as ONE pure
// module over the walk's own captured shapes (probe views, topmost-dialog text, visible
// row strings). The accepted product behavior it encodes is 372c721b (the created
// registration's EXACT readback: the host opens the created registration's own detail
// page in the reviewed AppProject's scope) beside 0fa24a7a (a created-with-coverage
// notice's PERSISTENT receipt, standing until acknowledged). The add stage:
//   1. requires the wizard's explicit declared-env choice when environments are
//      selectable and picks the explicit Base card, so the derived name keeps the
//      fixture's real expected registration exactly — never a suffix guessed from it
//      (WI-1162 words); the fieldset's own positive base-only note with ZERO options
//      ("The manifest declares no environments — a base-only deploy.") is recognized as
//      the proceed fact it is, while an empty fieldset without that note, options
//      without the Base card, or options beside the note all fail — nothing is guessed;
//   2. acknowledges ONLY a positively identified coverage receipt (its headline names
//      the created registration; the honest gap is shown) — an unclassified dialog is
//      never clicked;
//   3. verifies the DETAIL page's own rendered readback — identity and AppProject from
//      the facts the exact read answered — never the toast or any cached string;
//   4. navigates back through the page's own control, then asserts BOTH registrations
//      as DISTINCT list rows (the old both-present wait, made stricter, not weaker).
// Importing it defines pure functions only: no DOM, no driver, no side effects.

/** Escape a literal name for exact-delimited regex use (the walk's own escaping shape). */
const escapeRe = (name) => String(name).replaceAll(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** Whitespace-collapsed, trimmed row text, exactly as the walk's probe reports rows. */
const rowText = (row) =>
  String(row ?? '')
    .replace(/\s+/g, ' ')
    .trim();

/**
 * Which standing dialog the created confirm left, from the topmost dialog's text:
 * - `identified` — the coverage receipt (0fa24a7a), read from the topmost ROLE=DIALOG
 *   modal (the walk's dialogText never reads the toast at all: the toast lives in the
 *   `role="status"` live region, not a dialog): its headline names EXACTLY the created
 *   registration AND the honest no-credential gap is shown. The gap words beside the
 *   created name are the identification — the headline's trailing period is incidental
 *   wording, never the discriminator.
 * - `none` — no dialog text at all (the plain accepted end: the flow closed itself).
 * - `foreign` — anything else: an unclassified modal. It fails the stage; it is never
 *   clicked, dismissed or navigated past.
 */
export function classifyCreatedReceipt(dialogText, registration) {
  const text = String(dialogText ?? '');
  if (text.trim() === '') return 'none';
  const headline = `Registered ${registration}.`;
  const identified =
    text.includes(headline) &&
    text.includes('No credential covering') &&
    text.includes('no confirmed coverage');
  return identified ? 'identified' : 'foreign';
}

/**
 * The wizard's own derivation fact: the registration step's hint names the exact Argo CD
 * registration the native prepare will derive (`Argo CD will register ‘<name>’.`). The
 * expected name must appear EXACTLY inside the quoted slot — a superset (`shop-2-staging`
 * where `shop-2` is expected) or a missing hint both fail. The typographic quotes the UI
 * renders are accepted beside straight ones; the name itself is never loosened.
 */
export function proposedRegistrationMatches(text, expected) {
  const name = String(expected ?? '');
  if (name === '') return false;
  return new RegExp(`Argo CD will register [‘'“]${escapeRe(name)}[’'”]\\.`).test(
    String(text ?? ''),
  );
}

/**
 * WI-1177 — the ONE serialized probe for the visible declared-environments fieldset, by
 * its UNTRANSFORMED semantic name: the legend's textContent. The pre-WI-1177 probe read
 * `legend.innerText`, and the product's `.eyebrow` legend carries CSS
 * `text-transform: uppercase` — WebKitGTK's innerText is the RENDERED text, so the live
 * wizard answers `DECLARED ENVIRONMENTS` and the old lookup saw `absent` where the
 * fieldset stood (the WI-1174 receipt's silent false-absent). textContent is the markup's
 * own text and no CSS can move it. The answer's shape is unchanged ('absent', or
 * `r<n>n<b>b<b>` over real facts: option count, the positive base-only note, the explicit
 * Base card), so the guarded decision below proceeds on it verbatim; more than one
 * visible fieldset is `ambiguous` — never resolved by picking one.
 */
export const declaredEnvProbeSource =
  () => `const d = [...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null).at(-1) ?? document;
     const fss = [...d.querySelectorAll('fieldset.choice-cards')].filter((f) => f.offsetParent !== null).filter((f) => (f.querySelector('legend')?.textContent ?? '').trim() === 'Declared environments');
     if (fss.length === 0) return 'absent';
     if (fss.length > 1) return 'ambiguous';
     const fs = fss[0];
     const radios = [...fs.querySelectorAll('input[type="radio"]')];
     const note = (fs.textContent ?? '').includes('The manifest declares no environments');
     const base = radios.some((x) => [...(x.labels ?? [])].some((l) => (l.textContent ?? '').includes('Base (no environment)')));
     return 'r' + radios.length + ' n' + (note ? 1 : 0) + ' b' + (base ? 1 : 0);`;

/**
 * WI-1177 — the same untransformed-lookup repair for the AppProject picker: the fieldset
 * is resolved by its legend's textContent (the `.eyebrow` uppercase CSS made WebKit's
 * innerText `APPPROJECT`, the WI-1174 receipt's literal `missing-picker`), exactly one
 * visible fieldset may stand, and the answer is the CHECKED RADIO'S OWN `value`
 * attribute — the native semantic identity (`apps`), not any hint or label text CSS
 * could re-case. Every other answer is a named refusal: `missing-picker`,
 * `ambiguous-picker`, `none-checked`, `ambiguous-selection`.
 */
export const appProjectProbeSource =
  () => `const d = [...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null).at(-1) ?? document;
     const fss = [...d.querySelectorAll('fieldset.choice-cards')].filter((f) => f.offsetParent !== null).filter((f) => (f.querySelector('legend')?.textContent ?? '').trim() === 'AppProject');
     if (fss.length === 0) return 'missing-picker';
     if (fss.length > 1) return 'ambiguous-picker';
     const checked = [...fss[0].querySelectorAll('input[type="radio"]:checked')];
     if (checked.length === 0) return 'none-checked';
     if (checked.length > 1) return 'ambiguous-selection';
     return JSON.stringify({ value: checked[0].value ?? '' });`;

/**
 * The AppProject readback's verdict over the probe's raw answer: ONLY the checked
 * radio's exact native value equals the expected project (the walk's `apps`). A
 * wrong/custom value, an unchecked or ambiguous group, a missing or ambiguous picker,
 * or an unintelligible answer all fail with the miss named — exact equality, never a
 * prefix, a hint, or re-cased text.
 */
export function appProjectReadback(raw, expected = 'apps') {
  const text = String(raw ?? '');
  let value = null;
  try {
    const parsed = JSON.parse(text);
    if (typeof parsed?.value === 'string') value = parsed.value;
  } catch {
    value = null; // a sentinel or unintelligible answer is never reshaped into a value
  }
  let problem = null;
  if (value === null) problem = `the AppProject probe answered no checked value: ${text}`;
  else if (value !== expected) problem = `the checked AppProject is ${value}, not ${expected}`;
  return { ok: problem === null, value, problem };
}

/**
 * The declared-env probe's raw answer, as the decision's facts. `absent` stays the
 * guarded no-fieldset arm; anything unintelligible (including `ambiguous`) reports an
 * impossible option count, which the decision below refuses — never a guess.
 */
export function declaredEnvFacts(raw) {
  if (raw === 'absent') {
    return { fieldsetPresent: false, radioCount: 0, saysBaseOnly: false, baseCardPresent: false };
  }
  const m = /^r(\d+) n([01]) b([01])$/.exec(String(raw ?? ''));
  if (m === null) {
    return {
      fieldsetPresent: true,
      radioCount: -1,
      saysBaseOnly: false,
      baseCardPresent: false,
    }; // an unintelligible answer is the decision's refused arm, never a guess
  }
  return {
    fieldsetPresent: true,
    radioCount: Number(m[1]),
    saysBaseOnly: m[2] === '1',
    baseCardPresent: m[3] === '1',
  };
}

/**
 * The declared-env picker's decision (WI-1162 semantics, walked explicitly), over the
 * fieldset's REAL facts as the journey's probe reads them:
 * - no fieldset at all: the manifest read answered no facts — proceed (the base deploy
 *   is the only reading, as before);
 * - the fieldset stands with ZERO selectable options and its own POSITIVE base-only
 *   note ("The manifest declares no environments — a base-only deploy.", the product's
 *   own words at 372c721b's RegistrationStep): proceed — that note IS the base-only
 *   fact, and there is nothing to pick;
 * - selectable environments (options > 0): the walk REQUIRES the explicit Base card and
 *   picks it — the derived registration keeps the fixture's expected name exactly,
 *   never a suffix guessed from it;
 * - everything else is refused, never guessed: an EMPTY fieldset without the positive
 *   note is never proof of base; options without the Base card are unmakeable; options
 *   BESIDE the base-only note are inconsistent facts; an unintelligible option count is
 *   not a picker.
 */
export function declaredEnvDecision({
  fieldsetPresent,
  radioCount,
  saysBaseOnly,
  baseCardPresent,
}) {
  if (fieldsetPresent !== true) {
    return {
      action: 'proceed',
      why: 'no declared-environments fieldset stands; the base deploy is the only reading',
    };
  }
  const radios = Number(radioCount);
  if (!Number.isInteger(radios) || radios < 0) {
    return {
      action: 'refuse',
      why: 'the declared-environments fieldset probe answered no option count; nothing is guessed',
    };
  }
  if (radios === 0) {
    if (saysBaseOnly === true && baseCardPresent !== true) {
      return {
        action: 'proceed',
        why: 'the fieldset\u2019s own positive note says the manifest declares no environments (a base-only deploy) and offers no options to pick',
      };
    }
    return {
      action: 'refuse',
      why: 'a declared-environments fieldset stands with no selectable options and without its positive base-only note; an empty fieldset is never proof of base',
    };
  }
  if (saysBaseOnly === true) {
    return {
      action: 'refuse',
      why: 'the fieldset both states base-only and offers selectable environments — inconsistent facts; nothing is guessed',
    };
  }
  if (baseCardPresent !== true) {
    return {
      action: 'refuse',
      why: 'declared environments are selectable without their explicit Base card; nothing is guessed',
    };
  }
  return {
    action: 'pick-base',
    why: 'the explicit Base keeps the fixture\u2019s expected registration exactly (no suffix guess)',
  };
}

/**
 * The exact detail readback's verdict (372c721b) over one probe view: the page's own
 * heading names the registration, and the rendered facts table — what the exact read
 * ANSWERED, not the toast, not the navigation argument — carries the identity row
 * (`Registration <name>`) and the project row (`Project <project>`), each exact. Every
 * miss is named in `problems`; a view that merely contains the name somewhere is never
 * a pass. WI-1177 real-DOM contract: the rendered DataTable concatenates the fact and
 * value cells with NO separator (the row's textContent is `Registrationshop-2` — proven
 * on the real component under React), so the FUSED row is the canonical match; the
 * space-joined spelling stays accepted beside it as the same fact. A superset value
 * (`Registrationshop-2-staging`) matches neither shape.
 */
export function detailReadbackVerdict(view, { registration, project }) {
  const problems = [];
  const titled = (view?.titles ?? []).some((t) => String(t).trim() === registration);
  if (!titled) problems.push(`no heading names exactly ${registration}`);
  const rows = (view?.rows ?? []).map(rowText);
  const factRowOf = (fact, value) => [`${fact}${value}`, `${fact} ${value}`];
  const identityRow = rows.find((r) => factRowOf('Registration', registration).includes(r));
  if (identityRow === undefined) problems.push(`no facts row "Registration ${registration}"`);
  const projectRow = rows.find((r) => factRowOf('Project', project).includes(r));
  if (projectRow === undefined) problems.push(`no facts row "Project ${project}"`);
  return {
    ok: titled && identityRow !== undefined && projectRow !== undefined,
    titled,
    identityRow: identityRow ?? null,
    projectRow: projectRow ?? null,
    problems,
  };
}

/**
 * The list's independent readback verdict: BOTH registrations, each in EXACTLY ONE row,
 * and two DIFFERENT rows — the old both-present wait made stricter, never weaker. A row
 * carrying both names (a conflation), a missing row, or a duplicate row all fail with
 * the miss named. Names are matched as substrings of the row text, exactly as the walk's
 * probe reports rows.
 */
export function distinctRowsVerdict(rows, { primary, second }) {
  const problems = [];
  const all = (rows ?? []).map(rowText);
  const primaryRows = all.filter((r) => r.includes(primary));
  const secondRows = all.filter((r) => r.includes(second));
  if (primaryRows.length !== 1) {
    problems.push(`the primary registration is in ${primaryRows.length} rows, not exactly one`);
  }
  if (secondRows.length !== 1) {
    problems.push(`the second registration is in ${secondRows.length} rows, not exactly one`);
  }
  const primaryRow = primaryRows[0] ?? null;
  const secondRow = secondRows[0] ?? null;
  if (primaryRow !== null && primaryRow === secondRow) {
    problems.push('both registrations read in the SAME row — a conflation, never a pass');
  }
  return {
    ok: problems.length === 0,
    primaryRow,
    secondRow,
    problems,
  };
}
