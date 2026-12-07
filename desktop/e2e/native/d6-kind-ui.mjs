// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1139 — the visible-DOM helpers of the kind walk, over the ONE WebDriver session.
// Every control is reached the way the previously accepted walks reached it: the topmost
// visible dialog is the search root, a button is found by its accessible text, activation
// is the element's own click VERIFIED by a captured click event (Enter only as the
// fallback a11y path), text fields are matched by their own labels and cleared before
// typing, and radios/checkboxes are checked through their labels with a Space fallback.
// No IPC injection, no mock IPC, no invented native events. Imported standalone it does
// nothing.
import { waitFor } from './smoke-process.mjs';

const W3C_ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const ENTER = '\uE007';
const SPACE = '\uE00D';
// The topmost visible dialog/alertdialog — the search root the accepted walks used.
const DIALOGS = `[...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null && !e.closest('[inert]'))`;

/** The radio/checkbox finder as ONE serializable expression (its dialog root inside): the
    consumers interpolate it both as a bare expression (`return (${find});`) and as a
    `const` initializer — a leading statement there serialized as `const i = const d = …`
    and never compiled. Matching accepts the caller's unambiguous PREFIX as well as exact
    equality: the UI renders option labels truncated (title and description join on one
    line, ellipsis included), live-proven on the Remove dialog's data-choice radio pair
    (WI-1137 passing driver, reconciled as WI-1145) — exact-only matching could never see
    it. Exported pure so the walk's local checks can evaluate it against a fake DOM. */
export const choiceFindSource = (kind, arg) =>
  `([...((${DIALOGS}).at(-1) ?? document).querySelectorAll('input[type="${kind}"]')].find((x) => [x.value, x.getAttribute('aria-label'), ...[...(x.labels ?? [])].map((l) => l.innerText.trim().split('\\n')[0])].some((v) => { const t = (v ?? '').toLowerCase(); const a = ${arg}.toLowerCase(); return t === a || t.startsWith(a); })) ?? false)`;

/** The visible DOM of the one WebView, as one bounded JSON view (the accepted probe).
    Exported so the canonical-side DOM-seam tests can compile and run the REAL script
    against rendered product markup — the serialized text is the contract, never a
    re-typed copy of it. */
export const PROBE_SCRIPT = `const visible = (el) => !!(el && el.offsetParent !== null);
const texts = (sel) => [...document.querySelectorAll(sel)].filter(visible).map((e) => (e.textContent ?? '').replace(/\\s+/g, ' ').trim());
const buttons = [...document.querySelectorAll('button')]
  .filter(visible)
  .map((b) => ({ label: b.getAttribute('aria-label') ?? '', text: (b.textContent ?? '').replace(/\\s+/g, ' ').trim(), disabled: b.disabled === true }));
const rows = [...document.querySelectorAll('[role="row"], table tbody tr, .data-table tbody tr')]
  .filter(visible)
  .map((r) => (r.textContent ?? '').replace(/\\s+/g, ' ').trim());
const choices = [...document.querySelectorAll('input[type="radio"],input[type="checkbox"]')]
  .filter(visible)
  .map((x) => ({
    type: x.type,
    value: x.value ?? '',
    checked: x.checked === true,
    label: x.getAttribute('aria-label') ?? '',
    text: [...(x.labels ?? [])].map((l) => (l.innerText ?? '').replace(/\\s+/g, ' ').trim()).join(' | ').slice(0, 140),
  }));
const selects = [...document.querySelectorAll('select')]
  .filter(visible)
  .map((s) => ({ value: s.value, options: [...s.options].map((o) => o.textContent.trim()).slice(0, 12) }));
return JSON.stringify({
  titles: texts('h1, h2, h3'),
  stateTitles: texts('.state-title'),
  stateTexts: texts('.state-text'),
  polling: texts('.read-tab-preview-polling'),
  buttons,
  rows: rows.slice(0, 40),
  choices: choices.slice(0, 24),
  selects,
});`;

// ── WI-1177 — the drill-in's two navigation surfaces, scoped by section ──────────────────
// The status page carries TWO legitimate workload-ask surfaces (WI-1161): the Workloads
// picker's own asks (`Read <name>`, the chosen one a disabled `Selected: <name>`) and the
// overview table's per-row asks (the bare name; the picked row a `Selected: <name>`
// span, not a button). A page-wide button count reads BOTH surfaces at once and failed
// the live walk (WI-1174: it counted [Read checkout-api, Read checkout-worker,
// checkout-api, checkout-worker]). Every lookup below keys on the section's own
// `<h2>` textContent — untransformed markup text, immune to the same CSS re-casing that
// hid the wizard's fieldsets — and the identity words are the elements' textContent.

/** The drill-in's two workload-ask surfaces, read section-scoped in ONE round trip: the
    picker's visible asks as `{t, d}` (text, disabled) and the overview's row name cells
    as texts. A section that does not stand exactly once reports its count, so the
    verdict can name the miss — never a guessed surface. */
export const workloadAsksSource = () => `const visible = (e) => e.offsetParent !== null;
     const secsOf = (title) => [...document.querySelectorAll('section')].filter((s) => visible(s) && [...s.querySelectorAll('h2')].some((h) => (h.textContent ?? '').trim() === title));
     const asks = (secs) => secs.length === 1 ? [...secs[0].querySelectorAll('button')].filter(visible).map((b) => ({ t: (b.textContent ?? '').replace(/\\s+/g, ' ').trim(), d: b.disabled === true })) : secs.length;
     const rowNames = (secs) => secs.length === 1 ? [...secs[0].querySelectorAll('table tbody tr')].filter(visible).map((r) => (r.querySelector('td')?.textContent ?? '').replace(/\\s+/g, ' ').trim()) : secs.length;
     return JSON.stringify({ picker: asks(secsOf('Workloads of this registration')), overview: rowNames(secsOf('Workload overview')) });`;

/** The picker's own pick ask for ONE workload, as a serializable element finder: the
    single visible enabled `Read <name>` button INSIDE the one Workloads picker section,
    or false. The overview's bare-name button can never answer — it lives in another
    section — and an ambiguous or chosen ask is false, so the click stays exact. */
export const workloadPickSource = (name) => `const visible = (e) => e.offsetParent !== null;
     const secs = [...document.querySelectorAll('section')].filter((s) => visible(s) && [...s.querySelectorAll('h2')].some((h) => (h.textContent ?? '').trim() === 'Workloads of this registration'));
     if (secs.length !== 1) return false;
     const want = 'Read ' + ${JSON.stringify(String(name))};
     const b = [...secs[0].querySelectorAll('button')].filter(visible).filter((x) => x.disabled !== true && (x.textContent ?? '').replace(/\\s+/g, ' ').trim() === want);
     return b.length === 1 ? b[0] : false;`;

/**
 * The drill-in asks' verdict over the section-scoped probe's raw answer, for the walk's
 * expected workload identities (the selected one first). BOTH surfaces must stand
 * exactly once; the picker carries EXACTLY one ask per identity (`Read <n>` enabled, or
 * the chosen disabled `Selected: <n>`), no unexpected ask, and no disabled `Read`; the
 * overview carries EXACTLY one row per identity (bare `<n>`, or the chosen
 * `Selected: <n>`), no unexpected row; and the chosen state the two surfaces show must
 * agree. Every miss is named — a relaxed count or a deduped guess is never a pass.
 */
export function workloadAsksVerdict(raw, { selected, siblings = [] }) {
  const problems = [];
  const expected = [selected, ...(siblings ?? [])].filter((n) => typeof n === 'string' && n !== '');
  let parsed = null;
  try {
    parsed = JSON.parse(String(raw ?? ''));
  } catch {
    parsed = null;
  }
  if (parsed === null || typeof parsed !== 'object') {
    problems.push(`the section ask probe answered nothing intelligible: ${String(raw ?? '')}`);
  }
  const picker = parsed?.picker;
  const overview = parsed?.overview;
  const pickerChosen = new Set();
  const overviewChosen = new Set();
  const pickerAskOf = (name) => [`Read ${name}`, `Selected: ${name}`];
  const overviewCellOf = (name) => [name, `Selected: ${name}`];
  if (!Array.isArray(picker)) {
    problems.push(
      `the Workloads picker is not exactly one visible section (${typeof picker === 'number' ? `${picker} stand` : 'absent'})`,
    );
  } else {
    for (const name of expected) {
      const asks = picker.filter((b) => pickerAskOf(name).includes(b?.t));
      if (asks.length !== 1) {
        problems.push(`the picker carries ${asks.length} asks for ${name}, not exactly one`);
        continue;
      }
      const ask = asks[0];
      if (ask.t === `Selected: ${name}`) {
        if (ask.d !== true) problems.push(`the picker's chosen ask for ${name} is not disabled`);
        pickerChosen.add(name);
      } else if (ask.d === true) {
        problems.push(`the picker's Read ask for ${name} is disabled`);
      }
    }
    const extra = picker.filter((b) => !expected.some((n) => pickerAskOf(n).includes(b?.t)));
    if (extra.length > 0) {
      problems.push(
        `the picker carries unexpected asks: ${JSON.stringify(extra.map((b) => b?.t))}`,
      );
    }
  }
  if (!Array.isArray(overview)) {
    problems.push(
      `the Workload overview is not exactly one visible section (${typeof overview === 'number' ? `${overview} stand` : 'absent'})`,
    );
  } else {
    for (const name of expected) {
      const cells = overview.filter((c) => overviewCellOf(name).includes(c));
      if (cells.length !== 1) {
        problems.push(`the overview carries ${cells.length} rows for ${name}, not exactly one`);
        continue;
      }
      if (cells[0] === `Selected: ${name}`) overviewChosen.add(name);
    }
    const extra = overview.filter((c) => !expected.some((n) => overviewCellOf(n).includes(c)));
    if (extra.length > 0) {
      problems.push(`the overview carries unexpected rows: ${JSON.stringify(extra)}`);
    }
    for (const name of pickerChosen) {
      if (!overviewChosen.has(name)) {
        problems.push(`the picker shows ${name} chosen but the overview does not`);
      }
    }
    for (const name of overviewChosen) {
      if (!pickerChosen.has(name)) {
        problems.push(`the overview shows ${name} chosen but the picker does not`);
      }
    }
  }
  return {
    ok: problems.length === 0,
    problems,
    pickerChosen: [...pickerChosen],
    overviewChosen: [...overviewChosen],
  };
}

/** Every verdict of the walk: said once into results.json and the console. */
export function makeSayer(assertions) {
  return (name, ok, detail) => {
    const shown = detail === undefined ? null : String(detail);
    assertions.push({ name, ok, detail: shown });
    console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${shown ? ` — ${shown}` : ''}`);
    return ok;
  };
}

export async function makeUi(app, { results } = {}) {
  const dom = (script) =>
    app.query('POST', '/execute/sync', { script, args: [] }).catch(() => null);
  const pageText = () => dom('return document.body.innerText;');
  const dialogText = () => dom(`return (${DIALOGS}).at(-1)?.innerText ?? '';`);
  const elementOf = (node) => {
    // Both shapes the walk legitimately holds: the decoded native element id string
    // (approval-bus/session.findUsing resolves to elementId — a bare string) and the
    // WebDriver serialized element object (W3C or legacy key). Anything else is refused —
    // never guessed into a control.
    if (typeof node === 'string') {
      if (node === '') throw new Error('missing control');
      return node;
    }
    const id = node?.[W3C_ELEMENT] ?? node?.ELEMENT;
    if (id === undefined || typeof id !== 'string' || id === '') throw new Error('missing control');
    return id;
  };
  // Activation with the accepted receipt: the click listener must see the click, or the
  // control's own Enter path fires instead — an ordinary user action either way.
  await dom(
    `window.__wi1139clicks = 0; document.addEventListener('click', () => { window.__wi1139clicks += 1; }, true); return true;`,
  );
  const clicksSeen = () => dom('return window.__wi1139clicks;');
  const activate = async (node, _what) => {
    const id = elementOf(node);
    const before = Number((await clicksSeen()) ?? 0);
    await app.query('POST', `/element/${id}/click`, {});
    if (Number((await clicksSeen()) ?? 0) === before) {
      await app.query('POST', `/element/${id}/value`, { text: ENTER });
    }
    return id;
  };
  // KEYBOARD-PRIMARY activation (supervisor-sanctioned, live-proven at attempt 12): this
  // app's action buttons ignore synthesized W3C pointer clicks (BUTTON exactly at the
  // click point, still no effect) while their keyboard activation works. Focus the exact
  // element, send Enter ONCE, and record the focus receipt — never a second send on an
  // operation whose effect is still pending; the stage's own named judge decides.
  const pressElement = async (node, what) => {
    const id = elementOf(node);
    await app.query('POST', `/element/${id}/value`, { text: ENTER });
    const focus = await dom(
      `const a = document.activeElement;
       return a ? JSON.stringify({ tag: a.tagName, label: (a.getAttribute('aria-label') ?? a.innerText ?? '').trim().slice(0, 80) }) : null;`,
    );
    return { id, focus, what };
  };
  const pressButton = async (re, what, { scope = 'global', timeoutMs = 20_000 } = {}) => {
    const node = await waitButton(re, what ?? `button ${re}`, { scope, timeoutMs });
    return pressElement(node, what ?? `button ${re}`);
  };
  const waitNode = (script, what, timeoutMs = 20_000) =>
    waitFor(
      async () => {
        let raw = null;
        try {
          raw = await app.query('POST', '/execute/sync', { script, args: [] });
        } catch {
          return false;
        }
        if (raw === null || raw === undefined || raw === false || raw === '') return false;
        if (typeof raw === 'string') {
          try {
            return JSON.parse(raw) ?? false;
          } catch {
            return raw;
          }
        }
        return raw; // WebDriver serialized elements come back as objects, not strings
      },
      timeoutMs,
      what,
    );
  // A button (global, or scoped to the topmost dialog) by accessible-text regex; disabled
  // buttons are never activated. The dialog root is parenthesized BEFORE .querySelectorAll
  // (unparenthesized, `??` spreads the dialog element itself — never iterable), a
  // dialog-scoped search NEVER falls back to background document controls, and the found
  // control is scrolled into view so a W3C activation lands on it. `unique` is the
  // identity-bound pick: exactly one visible candidate may match — zero or several keeps
  // the wait failing (a timeout is never a pass), so a generic regex can never silently
  // ride the first look-alike (e.g. an "Open in new tab").
  const buttonScript = (re, scope, { unique = false } = {}) => {
    const rootExpr = scope === 'global' ? 'document' : `((${DIALOGS}).at(-1) ?? null)`;
    const pick = unique
      ? `const m = [...root.querySelectorAll('button')].filter((e) => e.offsetParent !== null && !e.closest('[inert]')).filter((b) => !b.disabled && (${re}).test((b.getAttribute('aria-label') ?? b.innerText).trim()));
         if (m.length !== 1) return false;
         m[0].scrollIntoView({ block: 'center', behavior: 'instant' });
         return m[0];`
      : `const b = [...root.querySelectorAll('button')].filter((e) => e.offsetParent !== null && !e.closest('[inert]')).filter((b) => !b.disabled && (${re}).test((b.getAttribute('aria-label') ?? b.innerText).trim()))[0] ?? false;
         if (b !== false) b.scrollIntoView({ block: 'center', behavior: 'instant' });
         return b;`;
    return `const root = ${rootExpr};
      if (root === null) return false;
      ${pick}`;
  };
  const waitButton = async (
    re,
    what,
    { scope = 'global', timeoutMs = 20_000, unique = false } = {},
  ) => waitNode(buttonScript(String(re), scope, { unique }), what ?? `button ${re}`, timeoutMs);
  const clickButton = async (re, what, options) => {
    // Keyboard is the PRIMARY modality everywhere (see pressElement): find the exact
    // control, Enter ONCE, and let the caller's own gates judge. Never click+Enter.
    const node = await waitButton(re, what ?? `button ${re}`, options);
    const pressed = await pressElement(node, what ?? `button ${re}`);
    return pressed.id;
  };
  const buttonPresent = async (re, { scope = 'global' } = {}) => {
    const raw = await dom(buttonScript(String(re), scope));
    return raw !== null && raw !== undefined && raw !== '';
  };
  // A text field by its own label words (aria-label, placeholder, or the bound label);
  // cleared before typing, exactly as the accepted walks did.
  const typeInto = async (re, value, what, timeoutMs = 20_000) => {
    const script = `const d = (${DIALOGS}).at(-1) ?? document;
      const i = [...d.querySelectorAll('input:not([type=radio]):not([type=checkbox]):not([type=hidden])')].filter((e) => e.offsetParent !== null).find((i) => (${re}).test([i.getAttribute('aria-label'), i.placeholder, ...[...(i.labels ?? [])].map((l) => l.innerText)].join(' ')));
      if (i !== false && i) i.scrollIntoView({ block: 'center', behavior: 'instant' });
      return i ?? false;`;
    const node = await waitNode(script, what ?? `input ${re}`, timeoutMs);
    const id = elementOf(node);
    // Live-proven: long values were typed INCOMPLETELY (the digest field lost its first
    // characters to a clear/re-render race). Read the field's value back and retype ONCE
    // when it does not match; the retry is recorded. This is a verified delivery of text,
    // never a re-issue of an operation.
    const accepted = [value, value.replace(/^sha256:/, '')];
    const readBack = `const d = (${DIALOGS}).at(-1) ?? document;
      const i = [...d.querySelectorAll('input:not([type=radio]):not([type=checkbox]):not([type=hidden])')].filter((e) => e.offsetParent !== null).find((i) => (${re}).test([i.getAttribute('aria-label'), i.placeholder, ...[...(i.labels ?? [])].map((l) => l.innerText)].join(' ')));
      return i ? JSON.stringify({ v: String(i.value ?? '') }) : JSON.stringify({ v: null });`;
    let typed = '';
    for (let attempt = 1; attempt <= 2; attempt += 1) {
      await app.query('POST', `/element/${id}/clear`, {});
      await app.typeText(id, value);
      const raw = await app
        .query('POST', '/execute/sync', { script: readBack, args: [] })
        .catch(() => '{"v":null}');
      try {
        typed = String(JSON.parse(raw ?? '{}').v ?? '');
      } catch {
        typed = '';
      }
      if (accepted.includes(typed)) break;
      if (results !== undefined && results.stages !== undefined) {
        results.stages._typing = {
          ...(results.stages._typing ?? {}),
          [String(what)]: { attempt, typedLength: typed.length, expectedLength: value.length },
        };
      }
    }
    return id;
  };
  const fieldValue = async (re, what, timeoutMs = 15_000) => {
    const script = `const d = (${DIALOGS}).at(-1) ?? document;
      const i = [...d.querySelectorAll('input:not([type=radio]):not([type=checkbox]):not([type=hidden])')].filter((e) => e.offsetParent !== null).find((i) => (${re}).test([i.getAttribute('aria-label'), i.placeholder, ...[...(i.labels ?? [])].map((l) => l.innerText)].join(' '))) ?? false;
      return i === false ? JSON.stringify({ missing: true }) : JSON.stringify({ value: i.value ?? '' });`;
    const raw = await waitFor(
      async () => {
        let out = null;
        try {
          out = await app.query('POST', '/execute/sync', { script, args: [] });
        } catch {
          return false;
        }
        if (out === null || out === undefined) return false;
        const parsed = typeof out === 'string' ? JSON.parse(out) : out;
        return parsed?.missing === true ? false : (parsed ?? false);
      },
      timeoutMs,
      what ?? `field value ${re}`,
    );
    return String(raw?.value ?? '');
  };
  // A radio/checkbox through its label, Space as the fallback (the accepted checkChoice).
  const choiceScript = (arg, kind) => {
    const find = choiceFindSource(kind, arg);
    const labelled = `const i = ${find};
      return i === false ? false : (i.labels?.[0] ?? i) ?? false;`;
    const state = `const i = ${find};
      return i === false ? 'missing' : String(i.checked);`;
    return { find, labelled, state };
  };
  const checkChoice = async (label, kind, timeoutMs = 12_000) => {
    const arg = JSON.stringify(label);
    const { find, labelled, state } = choiceScript(arg, kind);
    const node = await waitNode(`return (${find});`, `${kind} ${label}`, timeoutMs);
    const id = elementOf(node);
    if ((await dom(state)) === 'true') return id;
    // Keyboard-primary (single delivery, live-proven): Space toggles the focused input
    // once; the labelled pointer path stays as the ordinary alternative if Space didn't
    // take. Never a second send once the state reads checked.
    await app.query('POST', `/element/${id}/value`, { text: SPACE });
    if ((await dom(state)) !== 'true') {
      const labelNode = await dom(labelled);
      await activate(
        labelNode === false || labelNode === null ? node : labelNode,
        `${kind} ${label}`,
      );
    }
    await waitFor(async () => (await dom(state)) === 'true', 5_000, `checked ${label}`);
    return id;
  };
  // The bounded text gate over the shown page or dialog (the accepted state()).
  const state = (key, test, { scope = 'page', timeoutMs = 25_000 } = {}) =>
    waitFor(
      async () => {
        const text = (await (scope === 'dialog' ? dialogText() : pageText())) ?? '';
        if (results !== undefined && results.stages !== undefined) {
          results.stages[key] = { ...(results.stages[key] ?? {}), text: String(text).slice(-7000) };
        }
        return test(text) ? String(text) : false;
      },
      timeoutMs,
      key,
    );
  const closePanel = async () => {
    for (let round = 0; round < 3; round += 1) {
      const open = await dom(`return !!(${DIALOGS}).length;`);
      if (open !== true) break;
      await clickButton(/^(Close|Done|Cancel)$/i, 'close the currently shown dialog', {
        timeoutMs: 12_000,
      });
    }
  };
  const probe = async () => {
    // Live-proven: when the WebView answer is not the expected JSON string, surface a
    // bounded raw tail on the thrown error so the next wait records WHAT came back
    // instead of an opaque engine message.
    const raw = await app
      .query('POST', '/execute/sync', { script: PROBE_SCRIPT, args: [] })
      .catch(() => '{}');
    try {
      return JSON.parse(raw ?? '{}');
    } catch (cause) {
      throw new Error(
        `probe parse failed: ${cause.message} — raw[${String(raw).length}]=${String(raw).slice(0, 240)}`,
      );
    }
  };
  return {
    activate,
    pressElement,
    pressButton,
    waitButton,
    clickButton,
    buttonPresent,
    typeInto,
    fieldValue,
    checkChoice,
    state,
    closePanel,
    probe,
    pageText,
    dialogText,
    waitNode,
    dom,
  };
}

/** One PlanConfirm's confirm through the topmost dialog's own controls: the labelled
    submit button, the optional type-the-name guard, the test build's password field where
    it shows. A reversible plan runs without any dialog — the caller's receipt gate judges
    that case, never this one. */
export async function confirmPlan(
  app,
  ui,
  { confirmLabel, guardText, password, timeoutMs = 30_000 },
) {
  const labelRe = new RegExp(`^${confirmLabel.replaceAll(/[.*+?^${}()|[\]\\]/g, '\\$&')}$`);
  const submitScript =
    () => `const d = [...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null).at(-1);
    const b = [...(d?.querySelectorAll('button') ?? [])].filter((e) => e.offsetParent !== null).find((b) => (${labelRe}).test(b.innerText.trim())) ?? false;
    if (b !== false) b.scrollIntoView({ block: 'center', behavior: 'instant' });
    return b;`;
  let dialog = true;
  let submit = false;
  try {
    submit = await ui.waitNode(submitScript(), `confirm "${confirmLabel}"`, timeoutMs);
  } catch {
    dialog = false; // no dialog: the plan ran directly (the caller's receipt gate decides)
  }
  if (!dialog) return { dialog, passwordTyped: false, previewText: '', guardValue: null };
  // The plan preview is recorded BEFORE any activation (identity-check material).
  const previewText = String((await ui.dialogText()) ?? '').slice(0, 2000);
  let guardValue = null;
  if (guardText !== undefined) {
    const guard =
      await ui.dom(`const d = [...document.querySelectorAll('[role="dialog"]')].filter((e) => e.offsetParent !== null).at(-1);
      return d?.querySelector('.confirm-require input') ?? false;`);
    if (guard !== false && guard !== null) {
      const gid = guard['element-6066-11e4-a52e-4f735466cecf'] ?? guard.ELEMENT;
      await app.query('POST', `/element/${gid}/value`, { text: guardText });
      // Typed-guard readiness: read the field back — what the guard ACTUALLY holds after
      // typing, asserted by the caller before the mutation's outcome is judged. The guard
      // value is the registration NAME (never secret); the password is typed but never
      // recorded anywhere.
      const val = await app
        .query('POST', '/execute/sync', {
          script: `const d = [...document.querySelectorAll('[role="dialog"]')].filter((e) => e.offsetParent !== null).at(-1);
            const i = d?.querySelector('.confirm-require input');
            return i ? String(i.value ?? '') : '';`,
          args: [],
        })
        .catch(() => '');
      guardValue = String(val ?? '');
    }
  }
  let passwordTyped = false;
  const field =
    await ui.dom(`const d = [...document.querySelectorAll('[role="dialog"]')].filter((e) => e.offsetParent !== null).at(-1);
    return d?.querySelector('.confirm-password input') ?? false;`);
  if (field !== false && field !== null) {
    const id = field['element-6066-11e4-a52e-4f735466cecf'] ?? field.ELEMENT;
    await app.query('POST', `/element/${id}/value`, { text: password });
    passwordTyped = true;
  }
  // KEYBOARD-PRIMARY submit: the exact dialog control, Enter ONCE, then the settle judge
  // (the submit button gone) is the only verdict — never re-activate an operation whose
  // effect is still pending.
  await ui.pressElement(submit, `confirm ${confirmLabel}`);
  await waitFor(
    async () => {
      // Only a definitive `false` (the button is gone) settles the wait; a failed query is
      // never mistaken for a settled dialog.
      const node = await app
        .query('POST', '/execute/sync', { script: submitScript(), args: [] })
        .catch(() => undefined);
      return node === false;
    },
    180_000,
    `the "${confirmLabel}" confirm to settle`,
  );
  return { dialog, passwordTyped, previewText, guardValue };
}
