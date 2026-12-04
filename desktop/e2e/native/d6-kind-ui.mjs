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

/** The visible DOM of the one WebView, as one bounded JSON view (the accepted probe). */
const PROBE_SCRIPT = `const visible = (el) => !!(el && el.offsetParent !== null);
const texts = (sel) => [...document.querySelectorAll(sel)].filter(visible).map((e) => (e.textContent ?? '').replace(/\\s+/g, ' ').trim());
const buttons = [...document.querySelectorAll('button')]
  .filter(visible)
  .map((b) => ({ label: b.getAttribute('aria-label') ?? '', text: (b.textContent ?? '').replace(/\\s+/g, ' ').trim(), disabled: b.disabled === true }));
const rows = [...document.querySelectorAll('[role="row"], table tbody tr, .data-table tbody tr')]
  .filter(visible)
  .map((r) => (r.textContent ?? '').replace(/\\s+/g, ' ').trim());
return JSON.stringify({
  titles: texts('h1, h2, h3'),
  stateTitles: texts('.state-title'),
  stateTexts: texts('.state-text'),
  polling: texts('.read-tab-preview-polling'),
  buttons,
  rows: rows.slice(0, 40),
});`;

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
  // The topmost visible dialog/alertdialog — the search root the accepted walks used.
  const DIALOGS = `[...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null && !e.closest('[inert]'))`;
  const dom = (script) =>
    app.query('POST', '/execute/sync', { script, args: [] }).catch(() => null);
  const pageText = () => dom('return document.body.innerText;');
  const dialogText = () => dom(`return (${DIALOGS}).at(-1)?.innerText ?? '';`);
  const elementOf = (node) => {
    const id = node?.[W3C_ELEMENT] ?? node?.ELEMENT;
    if (id === undefined) throw new Error('missing control');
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
  // buttons are never activated.
  const buttonScript = (re, scope) => {
    const source = scope === 'global' ? 'document' : `(${DIALOGS}).at(-1) ?? document`;
    return `return [...${source}.querySelectorAll('button')].filter((e) => e.offsetParent !== null && !e.closest('[inert]')).find((b) => !b.disabled && (${re}).test((b.getAttribute('aria-label') ?? b.innerText).trim())) ?? false;`;
  };
  const waitButton = async (re, what, { scope = 'global', timeoutMs = 20_000 } = {}) =>
    waitNode(buttonScript(String(re), scope), what ?? `button ${re}`, timeoutMs);
  const clickButton = async (re, what, options) => {
    const node = await waitButton(re, what ?? `button ${re}`, options);
    return activate(node, what ?? `button ${re}`);
  };
  const buttonPresent = async (re, { scope = 'global' } = {}) => {
    const raw = await dom(buttonScript(String(re), scope));
    return raw !== null && raw !== undefined && raw !== '';
  };
  // A text field by its own label words (aria-label, placeholder, or the bound label);
  // cleared before typing, exactly as the accepted walks did.
  const typeInto = async (re, value, what, timeoutMs = 20_000) => {
    const script = `const d = (${DIALOGS}).at(-1) ?? document;
      const i = [...d.querySelectorAll('input:not([type=radio]):not([type=checkbox]):not([type=hidden])')].filter((e) => e.offsetParent !== null).find((i) => (${re}).test([i.getAttribute('aria-label'), i.placeholder, ...[...(i.labels ?? [])].map((l) => l.innerText)].join(' '))) ?? false;
      return i;`;
    const node = await waitNode(script, what ?? `input ${re}`, timeoutMs);
    const id = elementOf(node);
    await app.query('POST', `/element/${id}/clear`, {});
    await app.typeText(id, value);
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
  // A radio/checkbox through its label, Space as the fallback (the accepted checkedChoice).
  const choiceScript = (arg, kind) => {
    const find = `const d = (${DIALOGS}).at(-1) ?? document;
      [...d.querySelectorAll('input[type="${kind}"]')].find((x) => [x.value, x.getAttribute('aria-label'), ...[...(x.labels ?? [])].map((l) => l.innerText.trim().split('\\n')[0])].some((v) => v?.toLowerCase() === ${arg}.toLowerCase())) ?? false`;
    const labelled = `const d = (${DIALOGS}).at(-1) ?? document;
      const i = ${find};
      return i === false ? false : (i.labels?.[0] ?? i) ?? false;`;
    const state = `const d = (${DIALOGS}).at(-1) ?? document;
      const i = ${find};
      return i === false ? 'missing' : String(i.checked);`;
    return { find, labelled, state };
  };
  const checkChoice = async (label, kind, timeoutMs = 12_000) => {
    const arg = JSON.stringify(label);
    const { find, labelled, state } = choiceScript(arg, kind);
    const node = await waitNode(`return (${find});`, `${kind} ${label}`, timeoutMs);
    const id = elementOf(node);
    if ((await dom(state)) === 'true') return id;
    const labelNode = await dom(labelled);
    await activate(
      labelNode === false || labelNode === null ? node : labelNode,
      `${kind} ${label}`,
    );
    if ((await dom(state)) !== 'true') {
      await app.query('POST', `/element/${id}/value`, { text: SPACE });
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
  const probe = async () =>
    JSON.parse(
      (await app
        .query('POST', '/execute/sync', { script: PROBE_SCRIPT, args: [] })
        .catch(() => '{}')) ?? '{}',
    );
  return {
    activate,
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
    const b = [...(d?.querySelectorAll('button[type="submit"]') ?? [])].filter((e) => e.offsetParent !== null).find((b) => (${labelRe}).test(b.innerText.trim())) ?? false;
    return b;`;
  let dialog = true;
  let submit = false;
  try {
    submit = await ui.waitNode(submitScript(), `confirm "${confirmLabel}"`, timeoutMs);
  } catch {
    dialog = false; // no dialog: the plan ran directly (the caller's receipt gate decides)
  }
  if (!dialog) return { dialog, passwordTyped: false };
  if (guardText !== undefined) {
    const guard =
      await ui.dom(`const d = [...document.querySelectorAll('[role="dialog"]')].filter((e) => e.offsetParent !== null).at(-1);
      return d?.querySelector('.confirm-require input') ?? false;`);
    if (guard !== false && guard !== null) {
      const id = guard['element-6066-11e4-a52e-4f735466cecf'] ?? guard.ELEMENT;
      await app.query('POST', `/element/${id}/value`, { text: guardText });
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
  await ui.activate(submit, `confirm ${confirmLabel}`);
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
  return { dialog, passwordTyped };
}
