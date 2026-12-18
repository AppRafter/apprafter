// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { describe, expect, test } from 'bun:test';
import UI_ERRORS from '../ipc/generated/fixtures/ui-errors.json';
import type { HolderHardening } from '../ipc/generated/HolderHardening';
import type { MachineLimit } from '../ipc/generated/MachineLimit';
import type { SecretsMode } from '../ipc/generated/SecretsMode';
import type { UiError } from '../ipc/generated/UiError';
import { STORE_PROBLEMS } from '../test/fixtures';
import * as lockText from './lockText';
import {
  AGENT_NOTE,
  coveredLine,
  hardeningLine,
  limitText,
  lockFooter,
  noReset,
  PROTECT_ACTIONS,
  passwordChars,
  protectedSummary,
  protectOutcome,
  protectSub,
  recoveryKeyLine,
  SECURITY_ROW_SUB,
  SECURITY_SUB,
  STORE_PROBLEM_REASON,
  STORE_PROBLEM_SUB,
  secretsWord,
  securityRowSub,
  shortWarning,
  stopOutcome,
  stoppedSummary,
  storeIndicator,
  storeProblemOf,
  storeProblemReason,
  storeProblemSub,
  terminalsLine,
  unlockNote,
} from './lockText';

/** One of every limit the core can report, in MachineLimit's order. */
const EVERY_LIMIT: readonly MachineLimit[] = [
  { kind: 'x11_session' },
  { kind: 'xwayland', terminalIsXClient: true },
  { kind: 'app_on_xwayland' },
  { kind: 'ptrace_scope', value: 0 },
  { kind: 'windows_same_user' },
  { kind: 'macos_task_port' },
  { kind: 'multiplexer', name: 'tmux' },
  { kind: 'inherited_window' },
  { kind: 'sleep_unreported' },
  { kind: 'hibernation' },
  { kind: 'ssh_key_usable', path: '~/.ssh/id_ed25519', unencrypted: true, inAgent: false },
  { kind: 'runtime_dir_fallback', path: '~/.config/apprafter/run' },
  { kind: 'secrets_in_use' },
  { kind: 'same_user_programs' },
];

describe('the lock password (O2)', () => {
  // The table d4a-d's Rust test (`a_short_password_is_advice_and_three_shapes_are_refused`)
  // asserts with `check_password`: an emoji is one, a combining mark one more.
  const TABLE: readonly (readonly [string, number, boolean])[] = [
    ['a'.repeat(14), 14, true],
    ['a'.repeat(15), 15, false],
    ['\u{1F600}'.repeat(14), 14, true],
    ['e\u{301}'.repeat(7), 14, true],
    [`${'e\u{301}'.repeat(7)}x`, 15, false],
    ['a', 1, true],
  ];
  test('counts Unicode scalar values as Rust does, and warns below 15', () => {
    for (const [text, chars, short] of TABLE) {
      expect({ text, chars: passwordChars(text) }).toEqual({ text, chars });
      expect({ text, short: shortWarning(text) !== null }).toEqual({ text, short });
    }
  });
  test('an empty password is no warning: the page asks for one instead', () => {
    expect(shortWarning('')).toBeNull();
  });
  test('the warning says why: an offline guess of a copied vault', () => {
    expect(shortWarning('a'.repeat(14))).toBe(
      "Shorter than 15 characters. Anyone who copies this store's vault file, an AI agent running as you included, can try passwords against it offline.",
    );
  });
});

describe("this computer's limits (rule 1)", () => {
  test('every limit but the holder base has a sentence, the warnings as the core weighs them', () => {
    const shown = EVERY_LIMIT.map((l) => [l.kind, limitText(l)?.warn ?? null] as const);
    expect(shown).toEqual([
      ['x11_session', true],
      ['xwayland', true],
      ['app_on_xwayland', true],
      ['ptrace_scope', true],
      ['windows_same_user', true],
      ['macos_task_port', false],
      ['multiplexer', false],
      ['inherited_window', false],
      ['sleep_unreported', true],
      ['hibernation', false],
      ['ssh_key_usable', true],
      ['runtime_dir_fallback', null],
      ['secrets_in_use', false],
      ['same_user_programs', false],
    ]);
  });
  test('AppRafter under Xwayland says so, not an X11 session (F21)', () => {
    const said = limitText({ kind: 'app_on_xwayland' })?.text ?? '';
    expect(said).toContain('AppRafter runs under Xwayland');
    expect(said).toContain('the lock password included');
    expect(said).not.toContain('X11 session');
  });
  test('Xwayland warns only when the program is an X client', () => {
    expect(limitText({ kind: 'xwayland', terminalIsXClient: null })?.warn).toBe(false);
    expect(limitText({ kind: 'xwayland', terminalIsXClient: false })?.warn).toBe(false);
  });
  test('the routes to the typed lock password are named where the app has them (T78)', () => {
    for (const l of [
      { kind: 'ptrace_scope', value: 0 },
      { kind: 'ptrace_scope', value: null },
      { kind: 'windows_same_user' },
    ] as const) {
      expect(limitText(l)?.text).toContain('the web view where you type the lock password');
    }
    // While it holds the key: unlocked, and after a lock until a change you confirmed finishes
    // (the Rust verifier's finding 3) — never "while it is unlocked" alone.
    expect(limitText({ kind: 'macos_task_port' })?.text).toContain(
      'AppRafter while it holds this store’s key',
    );
    // Windows: the process DACL is the app's, its threads' are not (critic B finding 6).
    expect(limitText({ kind: 'windows_same_user' })?.text).toContain(
      "take over AppRafter's threads and read its memory while it holds this store's key",
    );
  });
  test('a computer that does not report its sleep: the app notices it on waking (O4)', () => {
    // True on every OS: the app reads the holder's clock pair on each (Task 14; UI verifier M4).
    expect(limitText({ kind: 'sleep_unreported' })?.text).toBe(
      'This computer does not tell AppRafter when it sleeps or its screen locks. AppRafter notices a sleep from its own clocks when the computer wakes: while this target store’s secrets are protected, it then locks and drops the store’s key before any secret is used. A locked screen it does not notice.',
    );
  });
  test('the SSH key line says which of the two it is, as `lock status` does', () => {
    const line = (unencrypted: boolean, inAgent: boolean | null) =>
      limitText({ kind: 'ssh_key_usable', path: '~/k', unencrypted, inAgent })?.text;
    expect(line(true, false)).toBe(
      'The SSH key ~/k that reaches your nodes has no passphrase: the lock does not cover it.',
    );
    expect(line(true, true)).toContain('has no passphrase and is loaded in ssh-agent');
    expect(line(false, true)).toContain('is loaded in ssh-agent');
    expect(line(false, null)).toContain(
      'may be loaded in ssh-agent, which did not answer within 2 s',
    );
  });
  /** Each exported function, on the arguments that reach every sentence it can say. */
  const SAMPLES: Record<string, () => unknown> = {
    protectSub: () =>
      (['files', 'locking', 'locked', 'unlocking', 'rotating'] as const).map(protectSub),
    unlockNote: () => (['linux', 'windows', 'macos'] as const).map(unlockNote),
    terminalsLine: () => [terminalsLine(0), terminalsLine(5)],
    limitText: () => EVERY_LIMIT.map(limitText),
    hardeningLine: () => [
      hardeningLine(
        {
          nonDumpable: false,
          denyAttach: false,
          coreOff: false,
          memoryLocked: false,
          processDacl: false,
        },
        true,
      ),
    ],
    passwordChars: () => [],
    shortWarning: () => [shortWarning('a')],
    protectIntro: () => [lockText.protectIntro('~/s')],
    noReset: () => [noReset('~/s'), noReset('C:\\Users\\a\\apprafter')],
    vaultPath: () => [lockText.vaultPath('~/s')],
    recoveryKeyLine: () =>
      ['mismatch', 'checksum', 'invalid_char', 'wrong_length', 'wrong_prefix', 'empty'].map(
        (reason) => recoveryKeyLine({ reason, group: 1, position: 1, hint: 'l' }),
      ),
    finishIntro: () => [lockText.finishIntro('~/s')],
    storeLine: () => [lockText.storeLine('~/s')],
    coveredLine: () => [coveredLine([]), coveredLine(['a']), coveredLine(['a', 'b'])],
    secretsWord: () =>
      (['files', 'locking', 'locked', 'unlocking', 'rotating'] as const).flatMap((m) => [
        secretsWord(m, null),
        secretsWord(m, 'lock_state'),
        secretsWord(m, 'not_private'),
      ]),
    storeIndicator: () => [storeIndicator('~/s', 'locked', null)],
    storeProblemOf: () => [
      storeProblemOf(null),
      storeProblemOf(UI_ERRORS.storeNotPrivate as UiError),
      storeProblemOf(UI_ERRORS.vaultUnreadable as UiError),
    ],
    storeProblemSub: () => [storeProblemSub('lock_state'), storeProblemSub('not_private')],
    storeProblemReason: () => [storeProblemReason('lock_state'), storeProblemReason('not_private')],
    securityRowSub: () =>
      (['files', 'locking', 'locked', 'unlocking', 'rotating'] as const).flatMap((m) => [
        securityRowSub(m, false, null),
        securityRowSub(m, true, null),
        securityRowSub(m, true, 'lock_state'),
        securityRowSub(m, true, 'not_private'),
      ]),
    lockFooter: () =>
      (['files', 'locking', 'locked', 'unlocking', 'rotating'] as const).flatMap((m) => [
        lockFooter(m, false),
        lockFooter(m, true),
      ]),
    protectOutcome: () => [],
    protectedSummary: () =>
      [true, false].flatMap((finishing) => [
        protectedSummary({ alreadyLocked: true, tokensLeft: [], cachesDropped: 0 }, finishing),
        protectedSummary(
          { alreadyLocked: false, tokensLeft: ['prod'], cachesDropped: 2 },
          finishing,
        ),
      ]),
    stopOutcome: () => [
      stopOutcome({
        setAside: [
          'the state file of target `prod` did not parse and was renamed to ~/s/prod.state.aside',
        ],
        orphans: [
          'a state folder left by an earlier target remove or rename: ~/s/targets/old — delete it unless a target will use that name',
        ],
      }),
      stopOutcome({ setAside: [1, { where: '/e/v' }, true, ['x']], orphans: 'malformed' }),
    ],
    shortSlotId: () => [lockText.shortSlotId('1a2b3c4d00112233445566778899aabb')],
    everydayFieldLabel: () => [
      lockText.everydayFieldLabel('os_password'),
      lockText.everydayFieldLabel('password'),
    ],
    typedSlotKinds: () => [
      lockText.typedSlotKinds(['os_password', 'recovery_key'], false).join(','),
      lockText.typedSlotKinds(['password'], true).join(','),
    ],
    storeSecretFieldLabel: () => [
      lockText.storeSecretFieldLabel(),
      lockText.storeSecretFieldLabel(['os_password', 'recovery_key']),
    ],
    storeFieldLabel: () => [
      lockText.storeFieldLabel(),
      lockText.storeFieldLabel(['os_password', 'recovery_key']),
      lockText.storeFieldLabel(['recovery_key']),
    ],
    storeFieldPlaceholder: () => [
      lockText.storeFieldPlaceholder(),
      lockText.storeFieldPlaceholder(['os_password', 'recovery_key']),
    ],
    notTheSecretLine: () => [
      lockText.notTheSecretLine(),
      lockText.notTheSecretLine(['os_password', 'recovery_key']),
    ],
    typeSecretFieldLine: () => [
      lockText.typeSecretFieldLine(),
      lockText.typeSecretFieldLine(['recovery_key']),
    ],
    shortAccountPasswordAsk: () => [lockText.shortAccountPasswordAsk(8, 15)],
    recoverySlotIdLine: () => [lockText.recoverySlotIdLine('3a4b5c6d00112233445566778899aabb')],
    slotReplacesLine: () => [
      lockText.slotReplacesLine([
        { id: '2a3b4c5d00112233445566778899aabb', kind: 'os_password', label: 'alex on box' },
      ]),
    ],
    slotAddedSummary: () => [
      lockText.slotAddedSummary({
        added: { id: '2a3b4c5d00112233445566778899aabb', label: 'alex on box' },
        replaced: [],
      }),
      lockText.slotAddedSummary({}),
    ],
    removeSlotConfirmTitle: () => [
      lockText.removeSlotConfirmTitle({
        id: '1a2b3c4d00112233445566778899aabb',
        kind: 'os_password',
        label: 'alex on box',
        refused: null,
        notes: [],
      }),
    ],
    slotRemovedSummary: () => [
      lockText.slotRemovedSummary({
        removed: { id: '1a2b3c4d00112233445566778899aabb', label: 'alex on box' },
      }),
      lockText.slotRemovedSummary({}),
    ],
    stoppedSummary: () => [
      stoppedSummary({
        notLocked: true,
        backedOut: false,
        tokensKept: [],
        ageKey: null,
        setAside: [],
        orphans: [],
      }),
      stoppedSummary({
        notLocked: false,
        backedOut: true,
        tokensKept: ['prod'],
        ageKey: '~/k',
        setAside: [],
        orphans: [],
      }),
      stoppedSummary({
        notLocked: false,
        backedOut: false,
        tokensKept: [],
        ageKey: null,
        setAside: [],
        orphans: [],
      }),
      stoppedSummary({
        notLocked: false,
        backedOut: false,
        tokensKept: [],
        ageKey: null,
        setAside: [
          'the state file of target `prod` did not parse and was renamed to ~/s/prod.state.aside',
        ],
        orphans: [
          'a state folder left by an earlier target remove or rename: ~/s/targets/old — delete it unless a target will use that name',
        ],
      }),
    ],
  };

  /** Every string `v` holds, at any depth. */
  const strings = (v: unknown): string[] =>
    typeof v === 'string'
      ? [v]
      : Array.isArray(v)
        ? v.flatMap(strings)
        : v !== null && typeof v === 'object'
          ? Object.values(v).flatMap(strings)
          : [];

  test('no sentence promises more than the lock does: every export, every function sampled', () => {
    // A new function joins SAMPLES, or this fails: the guard reads all of them (UI verifier
    // minor 8).
    const functions = Object.entries(lockText)
      .filter(([, v]) => typeof v === 'function')
      .map(([name]) => name)
      .sort();
    expect(functions).toEqual(Object.keys(SAMPLES).sort());
    const all = Object.entries(lockText)
      .flatMap(([name, v]) => (typeof v === 'function' ? strings(SAMPLES[name]?.()) : strings(v)))
      .join('\n');
    expect(all.length).toBeGreaterThan(5_000);
    expect(all).not.toMatch(
      /gets nothing|cannot get|secure|safe from|fully protect|always protect|without you|while it is unlocked|at once|every read/i,
    );
    // The boundary for a program that sets out to get past the lock is an OS one, said where it
    // is named.
    expect(limitText({ kind: 'same_user_programs' })?.text).toContain(
      'separate OS account or in a sandbox',
    );
    expect(AGENT_NOTE).toContain('separate OS account or in a sandbox');
    // An agent started inside a window the person opened uses the secrets (ADR 0068 §5, O6).
    expect(AGENT_NOTE).toContain('except inside a window you opened');
  });
});

describe("the app's own protections (T77, rule 1)", () => {
  const all: HolderHardening = {
    nonDumpable: true,
    denyAttach: null,
    coreOff: true,
    memoryLocked: true,
    processDacl: null,
  };
  test('nothing failed: no line', () => {
    expect(hardeningLine(all, true)).toBeNull();
  });
  test('each measure that did not take is named', () => {
    expect(hardeningLine({ ...all, nonDumpable: false }, true)).toContain(
      'other programs running as you may attach to it',
    );
    expect(hardeningLine({ ...all, denyAttach: false }, true)).toContain(
      'a debugger may attach to it',
    );
    expect(hardeningLine({ ...all, processDacl: false }, true)).toContain(
      'programs running as you may read its memory',
    );
    expect(hardeningLine({ ...all, coreOff: false }, true)).toContain(
      'a crash may write its memory to disk',
    );
    expect(hardeningLine({ ...all, memoryLocked: false }, true)).toContain(
      "the key's memory may be paged to disk",
    );
  });
  test('with no key held, nothing is said of its memory (critic A finding 6)', () => {
    expect(hardeningLine({ ...all, memoryLocked: false }, false)).toBeNull();
  });
});

describe('the state of the store', () => {
  test('each state says where the secrets are and offers its way on', () => {
    const states: readonly SecretsMode[] = ['files', 'locking', 'locked', 'unlocking'];
    expect(states.map((m) => [protectSub(m), PROTECT_ACTIONS[m]])).toEqual([
      ["Secrets are in files; the lock only covers this app's window.", ['protect']],
      [
        'Protecting was interrupted. Finish it to encrypt the remaining secrets.',
        ['finish', 'stop'],
      ],
      ['Secrets are encrypted; unlocking opens them.', ['stop']],
      [
        'Stopping protection was interrupted. Finish it to put the remaining secrets back in files.',
        ['finish'],
      ],
    ]);
    // The key change's panel (KeyChangePanel) offers Finish and Return to files.
    expect([protectSub('rotating'), PROTECT_ACTIONS.rotating]).toEqual([
      'A key change has not finished: its secrets are not used until it does.',
      [],
    ]);
  });
  test('the terminals line and the unlock note, in plain text the page shows as it is', () => {
    expect(terminalsLine(5)).toBe(
      'Terminals: each one unlocks on its own with apprafter unlock, for 5 min.',
    );
    expect(terminalsLine(0)).toContain('every command asks for the lock password');
    expect([terminalsLine(0), terminalsLine(5), AGENT_NOTE].join('')).not.toContain('`');
    expect(unlockNote('windows')).toContain('instead of Windows Hello');
    expect(unlockNote('macos')).toContain('instead of Touch ID or your Mac password');
    // D.4b's OS password slot will open it: "yet", as on the other two (UI verifier minor 15).
    expect(unlockNote('linux')).toContain(
      'instead of your system password, which cannot open encrypted secrets yet',
    );
  });
  test("the lock screen's footer says where the credentials are, interrupted runs included", () => {
    expect(lockFooter('files', false)).toBe(
      'Clusters keep running. Credentials are stored in files on this computer.',
    );
    expect(lockFooter('locked', false)).toBe(
      'Clusters keep running. Credentials stay encrypted until you unlock.',
    );
    expect(lockFooter('locking', false)).toContain('some credentials may still be in files');
    expect(lockFooter('unlocking', false)).toContain('some credentials may be in files again');
    expect(lockFooter('rotating', false)).toBe(
      'Clusters keep running. A key change has not finished: credentials stay encrypted, and are not used until it does.',
    );
    // A lock state that cannot be used is never "encrypted" (critic B finding 8).
    for (const mode of ['files', 'locking', 'locked', 'unlocking', 'rotating'] as const) {
      expect(lockFooter(mode, true)).not.toContain('encrypted');
    }
  });
  test("O8: the backup advice names the vault file, with the store path's own separator", () => {
    expect(noReset('~/.config/apprafter')).toContain(
      'include ~/.config/apprafter/vault in your backups',
    );
    expect(noReset('C:\\Users\\a\\AppData\\Roaming\\apprafter')).toContain(
      'include C:\\Users\\a\\AppData\\Roaming\\apprafter\\vault in your backups',
    );
  });

  test('a run says what really happened (UI verifier M3): another run first, a token left behind', () => {
    const again = protectOutcome({ alreadyLocked: true, tokensLeft: [], cachesDropped: [] });
    expect(protectedSummary(again, false)).toBe(
      'Another run protected this target store first: the lock password and the recovery key you chose were not used. Unlock with the ones that run set.',
    );
    expect(protectedSummary(again, false)).not.toContain('Secrets protected');
    const left = protectOutcome({
      alreadyLocked: false,
      tokensLeft: ['prod'],
      cachesDropped: [{ target: 'lab', secret: 'kubeconfig', why: 'x' }],
    });
    expect(protectedSummary(left, true)).toBe(
      "Secrets protected. The credentials file of prod holds a token written while this ran, which is not the vault's: it stays there, unused. Renew it on its Target screen. 1 cached secret could not be re-encrypted and was removed.",
    );
    expect(protectedSummary(protectOutcome({}), false)).toBe(
      'Secrets protected. Unlocking AppRafter now opens them.',
    );
    expect(stoppedSummary(stopOutcome({ notLocked: true }))).toContain('was not protected');
    expect(stoppedSummary(stopOutcome({ backedOut: true }))).toBe(
      'Backed out: the secrets are in files, as before Protect.',
    );
    expect(stoppedSummary(stopOutcome({ tokensKept: ['prod'] }))).toContain('that token was kept');
    // d4a-f Task 3: a key path only where one was used — both cases of `ageKey: string | null`.
    expect(stopOutcome({ ageKey: null }).ageKey).toBeNull();
    expect(stopOutcome({}).ageKey).toBeNull();
    expect(stoppedSummary(stopOutcome({ ageKey: null }))).toBe('Secrets are in files again.');
    const keyed = stopOutcome({ ageKey: '~/.config/apprafter/age.key' });
    expect(keyed.ageKey).toBe('~/.config/apprafter/age.key');
    expect(stoppedSummary(keyed)).toBe(
      'Secrets are in files again. The cached secrets are under the shared age key ~/.config/apprafter/age.key.',
    );
  });

  // WI-1017: the core's `LockedOff.setAside`/`orphans`, surfaced in the stop's completion.
  describe('a stop that preserved a state file apart (WI-1017)', () => {
    /** The core's two rendered lines, byte for byte (`set_aside_line`, `orphan_line`). */
    const SET_ASIDE =
      'the state file of target `prod` did not parse and was renamed to ~/.config/apprafter/targets/prod/state.json.aside: `apprafter import --force --target prod` rebuilds it';
    const ORPHAN =
      'a state folder left by an earlier target remove or rename: ~/.config/apprafter/targets/old — delete it unless a target will use that name';

    test('setAside and orphans are read as lines; missing, malformed or non-line entries are dropped', () => {
      expect(stopOutcome({}).setAside).toEqual([]);
      expect(stopOutcome({}).orphans).toEqual([]);
      expect(stopOutcome({ setAside: null, orphans: 'no' }).setAside).toEqual([]);
      expect(stopOutcome({ orphans: 7 }).orphans).toEqual([]);
      const full = stopOutcome({
        setAside: [SET_ASIDE, 42, null, { where: '/e/v' }, ['x']],
        orphans: [ORPHAN],
      });
      expect(full.setAside).toEqual([SET_ASIDE]);
      expect(full.orphans).toEqual([ORPHAN]);
    });

    test('the summary says where the preserved copy is and which folder was re-sealed, in plain text', () => {
      const said = stoppedSummary(stopOutcome({ setAside: [SET_ASIDE], orphans: [ORPHAN] }));
      expect(said).toBe(
        'Secrets are in files again. ' +
          'The state file of target prod did not parse and was renamed to ~/.config/apprafter/targets/prod/state.json.aside: apprafter import --force --target prod rebuilds it. ' +
          'A state folder left by an earlier target remove or rename: ~/.config/apprafter/targets/old — delete it unless a target will use that name.',
      );
      // Plain text: no `backtick` marks a command (the file's own rule).
      expect(said).not.toContain('`');
      // The preserved file is named apart: never said put back in use, never recovered.
      expect(said).toContain('did not parse and was renamed to');
      expect(said).not.toMatch(/restored|recovered/);
    });

    test('without notices the summary is what it was: ordinary output unchanged', () => {
      expect(stoppedSummary(stopOutcome({}))).toBe('Secrets are in files again.');
      expect(stoppedSummary(stopOutcome({ setAside: [], orphans: [] }))).toBe(
        'Secrets are in files again.',
      );
      expect(stoppedSummary(stopOutcome({ ageKey: '~/k', setAside: [], orphans: [] }))).toBe(
        'Secrets are in files again. The cached secrets are under the shared age key ~/k.',
      );
      // A store that was not protected: its run wrote nothing, so nothing is named.
      expect(stoppedSummary(stopOutcome({ notLocked: true, setAside: [SET_ASIDE] }))).toBe(
        'This target store was not protected: another run put its secrets back in files first.',
      );
    });
  });
  test('a mistyped recovery key says what Rust found, never what was typed', () => {
    expect(recoveryKeyLine({ reason: 'mismatch' })).toBe('That is not the key shown.');
    expect(recoveryKeyLine({ reason: 'checksum', group: 7 })).toBe(
      'That key is mistyped near group 7.',
    );
    expect(recoveryKeyLine({ reason: 'checksum' })).toBe('That key is mistyped.');
    expect(recoveryKeyLine({ reason: 'invalid_char', position: 3, hint: 'l' })).toBe(
      'Character 4 is not one a recovery key uses: did you mean l?',
    );
    expect(recoveryKeyLine({ reason: 'wrong_length' })).toBe(
      'That is too short or too long for a recovery key.',
    );
    expect(recoveryKeyLine({})).toBeNull();
  });
});

describe('what a lock does to a confirmed change (D.4a F18, the owner’s O15)', () => {
  test('the page says what the code does: a typed secret is judged, a token change keeps its timing', () => {
    const text = lockText.APP_HOLDS_KEY;
    // A1: protecting, finishing and stopping protection confirmed before the lock finish.
    expect(text).toContain(
      'Protecting, finishing or stopping protection that you confirmed before the lock, with its secret typed when it asks for one, finishes once no other AppRafter program holds the store, or is abandoned with nothing written if it cannot start within 30 s.',
    );
    // Token changes keep today's key timing: a lock during the Hetzner check abandons them.
    expect(text).toContain(
      'A token change — saving, renewing, renaming or removing a token — takes the store’s key only when it is about to write, after any check of a new token with Hetzner: a lock before that, such as one while Hetzner is still checking the token, abandons it with nothing written.',
    );
    expect(text).toContain('a renewal finishes only if the lock comes while it writes.');
    // Item 4: what the lock stopped before it began is said after the unlock, never silent.
    expect(text).toContain(
      'A change still waiting for a system prompt when the lock comes, confirmed at that very moment, or confirmed with a wrong secret is not started. After you unlock, AppRafter says how each one ended.',
    );
    // The over-claim the walk found false (D-7, D-8): a token change does not finish "with the
    // key it took" once the lock came before it took one.
    expect(text).not.toContain('finishes with the key it took');
  });
});

describe('the Security page’s words (WI-476)', () => {
  test('the covered line names every target, counted; a store with none claims nothing', () => {
    expect(coveredLine(['lab', 'prod-eu', 'staging'])).toBe(
      'Covers 3 targets: lab, prod-eu, staging',
    );
    expect(coveredLine(['prod'])).toBe('Covers 1 target: prod');
    // In files nothing is covered, so the empty store says only that (critic B2).
    expect(coveredLine([])).toBe('No targets in this store yet.');
  });

  test('the sub says the scope both ways: this store whole, another store on its own', () => {
    expect(SECURITY_SUB).toContain('covers every target in this store with one vault');
    expect(SECURITY_SUB).toContain('what opens it opens them all');
    // A computer can hold other stores; the Protect wizard says they are not changed (B1).
    expect(SECURITY_SUB).toContain(
      'Another target store on this computer is protected on its own.',
    );
  });

  test('the Security row says why the rows above stay on, and where that changes', () => {
    const all = ['files', 'locking', 'locked', 'unlocking', 'rotating'] as const;
    expect(securityRowSub('files', false, null)).toBe(SECURITY_ROW_SUB);
    expect(securityRowSub('locked', true, null)).toBe(
      "This target store's secrets are protected, so the settings above stay on until you stop protecting them on the Security page.",
    );
    for (const mode of ['locking', 'unlocking'] as const) {
      expect(securityRowSub(mode, true, null)).toBe(
        "Changing this target store's protection was interrupted: the Security page offers to finish it.",
      );
    }
    expect(securityRowSub('rotating', true, null)).toBe(
      'A key change of this target store has not finished: the Security page says whether it is still running, and offers to finish it if not.',
    );
    // Not pinned (no vault opens): no claim that the rows stay on.
    expect(securityRowSub('locked', false, null)).toBe(SECURITY_ROW_SUB);
    for (const mode of all) {
      expect(securityRowSub(mode, true, 'lock_state')).toBe(
        "This target store's lock state cannot be used: the Security page says why.",
      );
    }
  });

  test('the Targets page’s line: the store and where its secrets are, never protected when it needs repair', () => {
    expect(storeIndicator('~/.config/apprafter', 'locked', null)).toBe(
      'Target store ~/.config/apprafter · Secrets: protected',
    );
    expect(storeIndicator('~/s', 'files', null)).toBe('Target store ~/s · Secrets: in files');
    expect(secretsWord('locking', null)).toBe('protecting was interrupted');
    expect(secretsWord('unlocking', null)).toBe('stopping protection was interrupted');
    expect(secretsWord('rotating', null)).toBe('a key change has not finished');
    for (const mode of ['files', 'locking', 'locked', 'unlocking', 'rotating'] as const) {
      expect(secretsWord(mode, 'lock_state')).toBe('lock state cannot be used');
    }
  });

  // The controller's decision on critic M7: a store other accounts can change (WI-475) is said as
  // such wherever the store's secrets are said — never "protected", never as its lock state.
  test('a store other accounts can change: said as such, never protected or a lock state', () => {
    expect(storeProblemOf(UI_ERRORS.storeNotPrivate as UiError)).toBe('not_private');
    expect(storeProblemOf(null)).toBeNull();
    for (const [, secrets] of STORE_PROBLEMS) {
      expect(storeProblemOf(secrets.problem)).toBe('lock_state');
    }
    for (const mode of ['files', 'locking', 'locked', 'unlocking', 'rotating'] as const) {
      expect(storeIndicator('~/s', mode, 'not_private')).toBe(
        'Target store ~/s · Secrets: not used while other accounts can change this store',
      );
      expect(securityRowSub(mode, true, 'not_private')).toBe(
        'Other accounts on this computer can change this target store: the Security page says how to fix it.',
      );
    }
    expect(storeProblemSub('not_private')).toBe(
      'Other accounts on this computer can change this target store.',
    );
    expect(storeProblemSub('lock_state')).toBe(STORE_PROBLEM_SUB);
    expect(storeProblemReason('not_private')).toBe(
      'Locked: other accounts on this computer can change this target store.',
    );
    expect(storeProblemReason('lock_state')).toBe(STORE_PROBLEM_REASON);
  });

  test('D.4b Opened by slot notes, short id, and slot removal copy cover all variants cleanly', () => {
    expect(lockText.shortSlotId('1a2b3c4d00112233445566778899aabb')).toBe('1a2b3c4d');
    expect(Object.keys(lockText.SLOT_NOTE_LINES).sort()).toEqual([
      'account_password_changed',
      'account_password_offline',
      'hello_key_missing',
      'hello_other_computer',
      'hello_prompt_unnamed',
      'hello_software_key',
      'machine_id_may_change',
      'manages_store',
      'no_machine_id',
      'not_checked_here',
      'os_password_other_computer',
    ]);
    for (const line of Object.values(lockText.SLOT_NOTE_LINES)) {
      expect(line).not.toContain('OS password');
    }
    for (const line of Object.values(lockText.WAY_FALLBACK_LINES)) {
      expect(line).not.toMatch(/OS password/i);
    }
    expect(lockText.KEY_CHANGED_REASON).toContain('key was changed elsewhere');
    expect(lockText.ONLY_RECOVERY_HERE).toContain('only the recovery key');
    expect(lockText.typedSlotKinds(['password', 'os_password', 'recovery_key'], true)).toEqual([
      'recovery_key',
    ]);
    expect(lockText.storeFieldLabel(['os_password', 'recovery_key'])).toBe('Account password');
    expect(lockText.storeFieldLabel(['password', 'os_password', 'recovery_key'])).toBe(
      'Lock password or account password',
    );
    expect(lockText.storeSecretFieldLabel(['os_password', 'recovery_key'])).toBe(
      'Account password or recovery key',
    );
  });
});
