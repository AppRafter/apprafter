// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// A stand-in for the Rust side, for `vite dev` in a browser (`bun run dev:mock`) and the
// Playwright smoke: every command answers from in-memory state, behind the same lock gate.
// The app starts locked (`startup`). As Rust, by route (`?auth=`): by default the OS prompts
// itself, so Unlock unlocks without asking anyone and the password field is refused
// (`use_system_prompt`); with `?auth=pam` (Linux's PAM route) the field is the way — it unlocks
// with MOCK_PASSWORD and refuses anything else as PAM would, saying MOCK_PAM_SAYS, behind Rust's
// back-off (MOCK_BACKOFF: too many wrong passwords, and every try is turned away for a while,
// each answer saying how long as `retryInMs`) — and Unlock finds no polkit agent (`no_agent`).
// What the session tells the app (`?session=`): by default both its locks and its sleeps, as a
// desktop session does; or one half, or nothing at all (no bus, as in WSL or a container), for
// the settings' lock-on-sleep row. Operations run on ops.ts's engine (Rust's OperationManager):
// a destructive plan asks the gesture the way unlocking does, by the same route and back-off.
// The D.3 commands answer from targets.ts's store (three targets and an unreadable one), whose
// verified-token drafts go on every lock and unlock, as Rust's do; flows.ts replaces four of its
// read answers with richer data (the catalogue, the latencies, Doctor, the toolchain) and answers
// the clipboard. The toolchain (`?tools=`): by default helm is missing; `found`, every tool is
// (the panel with nothing to install). The target store's lock (`?secrets=`, lock.ts): in files
// by default; a protected store's lock screen takes its lock password or recovery key, behind the
// same back-off, and its Stop protecting asks for one. A test locks the store from a terminal under
// the app (mockLockFromTerminal), or puts it back in files (mockUnlockFromTerminal), as Rust's
// re-read then finds it and tells the page (STORE_CHANGED, D.4a F17); the Playwright smoke reaches
// both through `window.__mockTerminal`. The D.5 commands (WI-813): the live reads and the node
// read answer the generated Core fixtures through d5.ts — a live read genuinely cancellable by
// its read id — and the notifier's toggles and the inbox's read state persist for the session.
import { emit } from '@tauri-apps/api/event';
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { lockNow } from '../api';
import type { AppInfo } from '../generated/AppInfo';
import type { AuthInfo } from '../generated/AuthInfo';
import { ALLOWED_WHILE_LOCKED } from '../generated/commands';
import { DESKTOP_ERROR_CODES } from '../generated/errors';
import { LOCK_CHANGED, STORE_CHANGED, TRAY_CHANGED, WINDOW_VISIBILITY } from '../generated/events';
import type { LockReason } from '../generated/LockReason';
import type { LockState } from '../generated/LockState';
import type { Os } from '../generated/Os';
import type { SecretsMode } from '../generated/SecretsMode';
import type { SessionEvents } from '../generated/SessionEvents';
import type { Settings } from '../generated/Settings';
import type { Theme } from '../generated/Theme';
import type { TrayInfo } from '../generated/TrayInfo';
import type { TrayNoticeChoice } from '../generated/TrayNoticeChoice';
import type { UiError } from '../generated/UiError';
import type { UnavailableReason } from '../generated/UnavailableReason';
import { type Cases, cancelAllReads, d5Handlers, mockD5, PROD_EU_CASES } from './d5';
import { flowHandlers, MOCK_TOOLCHAIN_FOUND } from './flows';
import { mockKeyChange } from './keyChange';
import { lifecycleHandlers } from './lifecycle';
import { mockLock } from './lock';
import { createMockOps, type Handler, type MockOps } from './ops';
import { type MockStore, mockStore, namesIn, targetHandlers } from './targets';

/** The one password the mock's password field accepts: a demo value, nobody's password. */
export const MOCK_PASSWORD = 'apprafter';

/** What the mock's password field says with a wrong password, as PAM would. */
export const MOCK_PAM_SAYS = 'Authentication failure';

/**
 * Rust's back-off (`Backoff` in desktop/os-auth/src/outcome.rs; index.test.ts holds the two
 * equal): `failures` wrong passwords start a refusal of `refusalMs`, counted on the monotonic
 * clock (`performance.now()`, which the Playwright smoke fakes).
 */
export const MOCK_BACKOFF: { readonly failures: number; readonly refusalMs: number } = {
  failures: 3,
  refusalMs: 30_000,
};

/** How the mock OS verifies the owner: its own prompt, or Linux's PAM route (the app's field). */
export type MockAuth = 'os' | 'pam';

/** Which of the session's signals reach the app: both, one of them, or none. */
export type MockSession = 'both' | 'lock' | 'sleep' | 'none';

/** The toolchain: a tool missing (the default), or every tool found. */
export type MockTools = 'missing' | 'found';

export interface MockOptions {
  readonly os?: Os;
  readonly theme?: Theme;
  /** `pam`: Linux's PAM route, whatever `os` says. */
  readonly auth?: MockAuth;
  readonly session?: MockSession;
  readonly tools?: MockTools;
  /** Where the target store keeps its secrets: files by default. */
  readonly secrets?: SecretsMode;
  /** `running`: a key change of the rotating store runs in another AppRafter process. */
  readonly rotation?: 'running';
  /** `lost`: the store is locked and its vault is gone (O8; F20), whatever `secrets` says. */
  readonly vault?: 'lost';
  /**
   * The saved refresh cadence the settings start with (Rust's default is '5'); a fixture
   * route for the D.5 driver's cadence-free pages, never a product default change.
   */
  readonly refresh?: Settings['refresh'];
  /**
   * How long a mock operation takes before it reports, in milliseconds: long enough in dev
   * mode (150 by default) to see it running; tests pass 0.
   */
  readonly opDelayMs?: number;
  /**
   * The held-IPC harness (WI-816): which live read kinds wait for `window.__mockD5.settle`
   * instead of answering on their macrotask. Tests pass nothing; the D.5 driver's page asks
   * for exactly the kinds its scenario must hold. The D.6 app list is holdable too
   * (WI-1053), and since WI-1057 the app status read — held by kind, selectors and all.
   */
  readonly holdReads?: readonly (
    | 'status'
    | 'top'
    | 'platform'
    | 'apps'
    | 'app-status'
    | 'approvals'
    | 'plan'
    | 'add-source'
  )[];
  /**
   * `hidden`: the demo window starts hidden — the native window's own pre-reveal state — so
   * `window_ready` replays hidden and the page's reads stay gated until an explicit show.
   * Nothing passes it for the ordinary demo; a contract case whose oracle counts exact read
   * starts asks for it, because dev's StrictMode remount would add a start-cancel-restart
   * pair to every mount's trace once the gate opens there.
   */
  readonly window?: 'hidden';
}

const OSES: readonly Os[] = ['windows', 'macos', 'linux'];
const THEMES: readonly Theme[] = ['system', 'light', 'dark'];
const AUTHS: readonly MockAuth[] = ['os', 'pam'];
const SESSIONS: readonly MockSession[] = ['both', 'lock', 'sleep', 'none'];
const TOOLS: readonly MockTools[] = ['missing', 'found'];

const SESSION_EVENTS: Record<MockSession, SessionEvents> = {
  both: { lock: true, sleep: true },
  lock: { lock: true, sleep: false },
  sleep: { lock: false, sleep: true },
  none: { lock: false, sleep: false },
};

/**
 * `?os=windows|macos|linux&theme=system|light|dark&auth=os|pam&session=both|lock|sleep|none`
 * `&tools=missing|found&secrets=files|locking|locked|unlocking&vault=lost&window=hidden`; an
 * unknown value throws.
 */
export function mockOptionsFromUrl(search: string): MockOptions {
  const params = new URLSearchParams(search);
  const pick = <T extends string>(name: string, allowed: readonly T[]): T | undefined => {
    const value = params.get(name);
    if (value === null) return undefined;
    if (!(allowed as readonly string[]).includes(value)) {
      throw new Error(`mock IPC: ?${name}=${value} is not one of ${allowed.join(', ')}`);
    }
    return value as T;
  };
  const os = pick('os', OSES);
  const theme = pick('theme', THEMES);
  const auth = pick('auth', AUTHS);
  const session = pick('session', SESSIONS);
  const tools = pick('tools', TOOLS);
  const secrets = pick('secrets', ['files', 'locking', 'locked', 'unlocking', 'rotating'] as const);
  const rotation = pick('rotation', ['running'] as const);
  const vault = pick('vault', ['lost'] as const);
  const holds = params.get('holdReads');
  const holdReads =
    holds === null
      ? undefined
      : holds.split(',').map((kind) => {
          if (
            kind !== 'status' &&
            kind !== 'top' &&
            kind !== 'platform' &&
            kind !== 'apps' &&
            kind !== 'app-status' &&
            kind !== 'add-source'
          ) {
            throw new Error(
              `mock IPC: ?holdReads=${holds} is not a comma list of status,top,platform,apps,app-status,add-source`,
            );
          }
          return kind;
        });
  const delay = params.get('opDelayMs');
  const opDelayMs = delay === null ? undefined : Number(delay);
  if (opDelayMs !== undefined && !(Number.isFinite(opDelayMs) && opDelayMs >= 0)) {
    throw new Error(`mock IPC: ?opDelayMs=${delay} is not a millisecond count`);
  }
  const refresh = pick('refresh', ['5', '15', '30', '60'] as const);
  const shown = pick('window', ['hidden'] as const);
  return {
    ...(os && { os }),
    ...(theme && { theme }),
    ...(auth && { auth }),
    ...(session && { session }),
    ...(tools && { tools }),
    ...(secrets && { secrets }),
    ...(rotation && { rotation }),
    ...(vault && { vault }),
    ...(holdReads && { holdReads }),
    ...(opDelayMs !== undefined && { opDelayMs }),
    ...(refresh && { refresh }),
    ...(shown && { window: shown }),
  };
}

// Rust's Settings::default().
const DEFAULT_SETTINGS: Settings = {
  version: 1,
  theme: 'dark',
  lockEnabled: true,
  lockOnStart: true,
  lockOnSleep: true,
  hello: true,
  autoLock: '10',
  refresh: '5',
  pauseHidden: true,
  osNotify: true,
  trayBadge: true,
  closeToTray: true,
};

const AUTH: Record<Os, AuthInfo> = {
  windows: {
    available: true,
    method: 'windows_hello',
    unavailable: null,
    biometricsChoice: true,
    passwordField: false,
  },
  macos: {
    available: true,
    method: 'mac_local_authentication',
    unavailable: null,
    biometricsChoice: false,
    passwordField: false,
  },
  linux: {
    available: true,
    method: 'polkit',
    unavailable: null,
    biometricsChoice: false,
    passwordField: false,
  },
};

/** Linux's PAM route: polkit cannot prompt here, so the app shows its own field. */
const PAM: AuthInfo = {
  available: true,
  method: 'pam',
  unavailable: null,
  biometricsChoice: false,
  passwordField: true,
};

const uiError = (code: string, message: string): UiError => ({
  code,
  message,
  help: null,
  causes: [],
  fields: {},
});

/** Rust's `auth_unavailable` for `reason`. */
const unavailable = (reason: UnavailableReason): UiError => ({
  ...uiError(
    DESKTOP_ERROR_CODES.AUTH_UNAVAILABLE,
    `device-owner authentication is unavailable here (${reason})`,
  ),
  fields: { reason },
});

/** The engine of the last installMockIpc. */
let current: MockOps | null = null;

/** The target store of the last installMockIpc. */
let currentStore: MockStore | null = null;

/** The terminal lock of the last installMockIpc (mockLockFromTerminal). */
let currentTerminalLock: (() => Promise<LockState>) | null = null;

/** The terminal `lock off` of the last installMockIpc (mockUnlockFromTerminal). */
let currentTerminalUnlock: (() => Promise<LockState>) | null = null;

/** The tray's native side of the last installMockIpc (mockTray). */
let currentTray: MockTrayHarness | null = null;

/** The tray harness of the last installMockIpc; tests drive the native side through it. */
export function mockTray(): MockTrayHarness {
  if (currentTray === null) throw new Error('mock IPC: installMockIpc() has not run');
  return currentTray;
}

/** The engine of the last installMockIpc; tests register plans and reads through it. */
export function mockOps(): MockOps {
  if (current === null) throw new Error('mock IPC: installMockIpc() has not run');
  return current;
}

/**
 * The D.5 state of the last installMockIpc (WI-813): the page's live reads in flight, the
 * notifier toggles and the session's inbox — what `d5Handlers` keeps and its commands mutate.
 */
export const mockD5State = mockD5;

/**
 * The target store of the last installMockIpc: tests change a target there as the CLI would
 * behind the app's back (a key path pointed elsewhere, a target removed).
 */
export function mockTargetStore(): MockStore {
  if (currentStore === null) throw new Error('mock IPC: installMockIpc() has not run');
  return currentStore;
}

/**
 * A terminal's `apprafter lock on` under the app (D.4a T74): the mock's store is protected from
 * now, and the app locks as Rust's re-read locks it (`secrets_locked`), unless it is locked
 * already. The answer is the lock state that results.
 */
export function mockLockFromTerminal(): Promise<LockState> {
  if (currentTerminalLock === null) throw new Error('mock IPC: installMockIpc() has not run');
  return currentTerminalLock();
}

/**
 * A terminal's `apprafter lock off` under the app (D.4a F17, D-5): the mock's store is in files
 * from now, and Rust's re-read tells the page. A locked app stays locked while its lock is in
 * effect — the system's way opens it now — and unlocks when it is not, as Rust's `set_protected`
 * does. The answer is the lock state that results.
 */
export function mockUnlockFromTerminal(): Promise<LockState> {
  if (currentTerminalUnlock === null) throw new Error('mock IPC: installMockIpc() has not run');
  return currentTerminalUnlock();
}

/** What the Playwright smoke calls from the page: a terminal's `lock on` and `lock off`. */
export interface MockTerminal {
  readonly lockOn: () => Promise<LockState>;
  readonly lockOff: () => Promise<LockState>;
}

/** What the D.5 driver calls from the page (WI-816): the mock-boundary controls, nothing more. */
export interface MockD5Harness {
  /** Every D.5 read, cancel and node ask so far, in order, ids as strings. */
  readonly trace: () => readonly { kind: string; id: string }[];
  /** The read ids in flight right now (held or answering), sorted, as strings. */
  readonly pending: () => readonly string[];
  /** Route a named target's answers to the given genuine pack ids (session-scoped). */
  readonly setCases: (
    target: string,
    partial: Partial<{ status: string; top: string; platform: string; node: string }>,
  ) => void;
  /**
   * The window's visibility along the real event path; `window_ready` replays the last
   * fact (a fresh install is shown), and minimized stays unknown (null).
   */
  readonly setWindowVisible: (visible: boolean) => Promise<void>;
  /** Settle one held read or held operation; an unknown id is inert. */
  readonly settle: (
    id: string,
    outcome: { kind: 'value' } | { kind: 'refusal'; reason: string } | { kind: 'cancel' },
  ) => void;
  /** The mock's own lock (no PAM/Hello): lock_now, as the idle machine would. */
  readonly lockNow: () => Promise<LockState>;
}

/**
 * The tray's native side, as far as a browser has one (WI-952's tests drive it): the cached read
 * answers what `set` last put there, `tray-changed` rides the real event wire, and a reply
 * behaves as told — held until settled, acknowledged, or refused with the given safe error.
 * Freshly installed (and so, with no flow ever active) a reply refuses with Rust's exact
 * codeless safe words, which is also what `behave` can restore.
 */
export interface MockTrayHarness {
  /** Put native cache state and emit `tray-changed`, as the native shell would. */
  readonly set: (info: TrayInfo) => Promise<void>;
  /** How every later reply answers: held for `answerHeld`, `'ok'`, or refused with `error`. */
  readonly behave: (behavior: 'hold' | 'ok' | { readonly error: UiError }) => void;
  /** Settle every held reply at once: `'ok'` resolves them, an error refuses them. */
  readonly answerHeld: (result: 'ok' | { readonly error: UiError }) => void;
  /** Every reply the page asked, in order, with the request id and choice it named. */
  readonly trace: () => readonly { requestId: number; choice: TrayNoticeChoice }[];
  /**
   * WI-953: refuse the NEXT readiness call of the named kind with `error` — exactly once,
   * and only when the leaf would otherwise have accepted it, as a native failure would.
   */
  readonly failReadiness: (which: 'prepare' | 'ready', error: UiError) => void;
  /**
   * WI-953: simulate the native MAIN page-load retirement — the generation bumps, the one
   * current registration is dropped (old ids can never ready again), and `tray-changed`
   * rides the real event wire.
   */
  readonly retirePage: () => Promise<void>;
  /** WI-953: the readiness lifecycle so far, in order, one entry per native transition. */
  readonly readinessTrace: () => readonly {
    id: number;
    event: 'prepare' | 'ready' | 'revoke' | 'retire';
  }[];
}

/** Rust's refusal when no close-notice flow is active, word for word (WI-951). */
const NO_TRAY_FLOW: UiError = {
  code: null,
  message: 'the close notice flow is not active; the request was left unchanged',
  help: null,
  causes: [],
  fields: {},
};

export function installMockIpc(options: MockOptions = {}): void {
  const os = options.os ?? 'macos';
  const auth = options.auth === 'pam' ? PAM : AUTH[os];
  let settings: Settings = {
    ...DEFAULT_SETTINGS,
    theme: options.theme ?? DEFAULT_SETTINGS.theme,
    ...(options.refresh && { refresh: options.refresh }),
  };

  const autoLockMinutes = () =>
    settings.lockEnabled && settings.autoLock !== 'never' ? Number(settings.autoLock) : null;
  // As Rust numbers them: 0 at start, one more on every lock and unlock.
  let seq = 0;
  const stateOf = (reason: LockReason | null): LockState => ({
    locked: reason !== null,
    reason,
    sinceMs: Date.now(),
    autoLockMinutes: autoLockMinutes(),
    seq,
  });
  let lock = stateOf('startup');

  const transition = async (reason: LockReason | null) => {
    // Rust's lock hook, on every lock and unlock: plans dropped, reads cancelled, drafts
    // dropped, every subscription ended — the page's own live reads included (WI-813).
    engine.transition();
    cancelAllReads();
    store.drafts.clear();
    seq += 1;
    lock = stateOf(reason);
    await emit(LOCK_CHANGED, lock);
    return lock;
  };

  // Rust's back-off on the password field: wrong passwords since the last refusal or success,
  // and the monotonic reading the current refusal ends at.
  let failures = 0;
  let refusedUntil = 0;
  const failed = (fields: UiError['fields']) =>
    Promise.reject({
      ...uiError(DESKTOP_ERROR_CODES.AUTH_FAILED, 'authentication failed'),
      fields,
    });
  /** A field's check against what `opens`, behind Rust's one back-off; a refusal says `said`. */
  const verifyWith =
    (opens: (password: unknown) => boolean, said: readonly string[]) =>
    (password: unknown): Promise<void> => {
      const now = performance.now();
      // Turned away unchecked: nothing was said, and the right password does not help.
      if (now < refusedUntil) return failed({ exhausted: true, retryInMs: refusedUntil - now });
      if (opens(password)) {
        failures = 0;
        return Promise.resolve();
      }
      failures += 1;
      if (failures < MOCK_BACKOFF.failures) {
        return failed({ exhausted: false, messages: [...said] });
      }
      failures = 0;
      refusedUntil = now + MOCK_BACKOFF.refusalMs;
      return failed({
        exhausted: true,
        retryInMs: MOCK_BACKOFF.refusalMs,
        messages: [...said],
      });
    };
  /** The PAM field's check, for unlocking and for a destructive plan's gesture alike. */
  const verifyPassword = verifyWith((password) => password === MOCK_PASSWORD, [MOCK_PAM_SAYS]);

  const appInfo = (): AppInfo => ({
    os,
    desktopVersion: '0.0.0-mock',
    coreVersion: '0.0.0-mock',
    secrets: lockStore.secrets(),
    account: 'alex',
    host: 'workstation',
    auth,
    sessionEvents: SESSION_EVENTS[options.session ?? 'both'],
    testBuild: false,
    settingsNotice: null,
  });

  // The window, as far as the title bar can tell: maximized or not, and a resize event.
  let maximized = false;
  // The window's visibility facts (§4.12, B81), as far as this browser can say: the demo
  // window is naturally shown (`?window=hidden` asks the native pre-reveal state instead),
  // and the harness's sets are the later facts. `window_ready` replays them as the native
  // reveal publishes at its answer (src-tauri window_visibility.rs), so the page's gate
  // opens with no harness poke — and a hidden window replays hidden, never an invented show.
  let windowShown = options.window !== 'hidden';
  const toggleMaximize = async () => {
    maximized = !maximized;
    await emit('tauri://resize', { width: 1280, height: 800 });
    return null;
  };

  // A destructive plan's gesture, by the unlock's route: on the PAM route the field (a prompt
  // finds no agent), elsewhere the OS's own prompt (the field is refused). Each refusal here is
  // one after which Rust keeps the plan.
  const engine = createMockOps({
    delayMs: options.opDelayMs ?? 150,
    gesture: (password) => {
      if (auth.passwordField) {
        return password === undefined
          ? Promise.reject(unavailable('no_agent'))
          : verifyPassword(password);
      }
      return password === undefined
        ? Promise.resolve()
        : Promise.reject(unavailable('use_system_prompt'));
    },
    storeSecret: (password) =>
      password === undefined
        ? Promise.reject(unavailable('use_password_field'))
        : verifyStoreSecret(password),
  });
  current = engine;
  const store = mockStore();
  currentStore = store;
  const d3 = targetHandlers(engine, store);
  const lockStore = mockLock(
    engine,
    options.secrets ?? 'files',
    () => namesIn(store),
    options.vault === 'lost',
    options.rotation === 'running',
  );
  // Rust's gate for the store's secret: one back-off with the PAM field's, no PAM words.
  const verifyStoreSecret = verifyWith(lockStore.opens, []);
  const keyChangeStore = mockKeyChange({
    engine,
    mode: lockStore.mode,
    setMode: lockStore.setMode,
    rotationRunning: lockStore.rotationRunning,
    slots: lockStore.slots,
    verifyStoreSecret,
  });
  // As Rust's re-read: the lock follows the store first, then the page is told it changed.
  currentTerminalLock = async () => {
    lockStore.lockFromTerminal();
    const state = lock.locked ? lock : await transition('secrets_locked');
    await emit(STORE_CHANGED, null);
    return state;
  };
  currentTerminalUnlock = async () => {
    lockStore.unlockFromTerminal();
    const inEffect = settings.lockEnabled && auth.available;
    const state = lock.locked && !inEffect ? await transition(null) : lock;
    await emit(STORE_CHANGED, null);
    return state;
  };
  (window as unknown as { __mockTerminal?: MockTerminal }).__mockTerminal = {
    lockOn: mockLockFromTerminal,
    lockOff: mockUnlockFromTerminal,
  };

  // The held-IPC harness (WI-816): what the D.5 driver reaches from the page — the session
  // trace, genuine-fixture routing, the window's visibility along the real event path, a
  // settle for held reads and held operations, and the mock's own lock. Real UI and the real
  // wire do everything else.
  (window as unknown as { __mockD5?: MockD5Harness }).__mockD5 = {
    trace: () => mockD5().trace.map((entry) => ({ ...entry })),
    /** The read ids currently in flight (held or unheld) — exact per-ReadId expectations. */
    pending: () => [...mockD5().pendingReads.keys()].map(String).sort(),
    setCases: (target, partial) => {
      // The driver's D5CaseFixtures types are the closed-key check; this page boundary is
      // stringly (evaluate crosses it untyped). Genuine pack answers, routed, never rebuilt.
      mockD5().cases.set(target, { ...PROD_EU_CASES, ...partial } as Cases);
    },
    setWindowVisible: (visible) => {
      windowShown = visible;
      return emit(WINDOW_VISIBILITY, { visible, minimized: null });
    },
    settle: (id, outcome) => {
      const readId = Number(id);
      if (!Number.isSafeInteger(readId) || readId < 0) return;
      const held = mockD5().pendingReads.get(readId);
      if (held !== undefined) held.settle(outcome);
      else engine.settleRead(readId, outcome);
    },
    lockNow: () => lockNow(),
  };

  // The tray (WI-951/952): the cached read answers what the harness last set — a browser has
  // no native tray, so a fresh install starts at the truthful Unknown with no pending notice —
  // and a reply behaves as told. With no flow ever active (a fresh install, or `behave` back to
  // it) the reply refuses with the same codeless safe words Rust's unbound shell gives.
  let tray: TrayInfo = { capability: { status: 'unknown', reason: null }, closeNotice: null };
  let trayBehavior: 'hold' | 'ok' | { readonly error: UiError } = { error: NO_TRAY_FLOW };
  const trayHeld: { resolve: () => void; reject: (error: UiError) => void }[] = [];
  const trayTrace: { requestId: number; choice: TrayNoticeChoice }[] = [];
  // WI-953: the readiness lifecycle, native-faithful — ONE current registration per
  // generation, ids minted monotonically and never reused, ready/revoke matched against the
  // current id of the current generation under one synchronous transition, a replacement
  // dropping the old episode (and hinting), and a page retirement fencing every old id.
  let readinessGeneration = 1;
  let readinessCounter = 0;
  let currentRegistration: { id: number; generation: number; ready: boolean } | null = null;
  let readinessFailure: { which: 'prepare' | 'ready'; error: UiError } | null = null;
  const readinessTrace: { id: number; event: 'prepare' | 'ready' | 'revoke' | 'retire' }[] = [];
  const READINESS_REFUSED: UiError = {
    code: null,
    message: 'the readiness announcement was not accepted',
    help: null,
    causes: [],
    fields: {},
  };
  currentTray = {
    set: async (info) => {
      tray = structuredClone(info);
      await emit(TRAY_CHANGED, null);
    },
    behave: (behavior) => {
      trayBehavior = behavior;
    },
    answerHeld: (result) => {
      for (const held of trayHeld.splice(0)) {
        if (result === 'ok') held.resolve();
        else held.reject(result.error);
      }
    },
    trace: () => trayTrace.map((entry) => ({ ...entry })),
    failReadiness: (which, error) => {
      readinessFailure = { which, error };
    },
    retirePage: async () => {
      readinessGeneration += 1;
      const current = currentRegistration;
      currentRegistration = null;
      if (current !== null) readinessTrace.push({ id: current.id, event: 'retire' });
      await emit(TRAY_CHANGED, null);
    },
    readinessTrace: () => readinessTrace.map((entry) => ({ ...entry })),
  };

  const handlers: Record<string, Handler> = {
    app_info: appInfo,
    settings_get: () => settings,
    settings_set: async (args) => {
      settings = (args as { settings: Settings }).settings;
      // As Rust: a new idle time is the same lock reported anew, numbered and emitted.
      if (autoLockMinutes() !== lock.autoLockMinutes) {
        seq += 1;
        lock = { ...lock, autoLockMinutes: autoLockMinutes(), seq };
        await emit(LOCK_CHANGED, lock);
      }
      return settings;
    },
    lock_status: () => lock,
    lock_now: () => (settings.lockEnabled ? transition('manual') : lock),
    // As Rust: unlocked already, nothing is asked or checked.
    unlock: () => {
      if (!lock.locked) return lock;
      // D.4a T75: on a protected store the OS opens nothing; the field is the way.
      if (lockStore.secrets().protected) return Promise.reject(unavailable('use_password_field'));
      if (auth.passwordField) return Promise.reject(unavailable('no_agent'));
      return transition(null);
    },
    unlock_with_password: (args) => {
      if (!lock.locked) return lock;
      const typed = (args as { password?: unknown } | undefined)?.password;
      if (lockStore.secrets().protected)
        return verifyStoreSecret(typed).then(() => transition(null));
      if (!auth.passwordField) return Promise.reject(unavailable('use_system_prompt'));
      return verifyPassword(typed).then(() => transition(null));
    },
    activity: () => null,
    quit: () => {
      // Rust's quit cancels the page's own reads for good (WI-813): nothing new
      // answers, and nothing pending delivers after this.
      cancelAllReads();
      return null;
    },
    ...engine.handlers,
    // As Rust's reveal: the answer shows the window and publishes the visibility snapshot on
    // the frozen event. The page calls this only after its listener registered (reveal awaits
    // registration), so the replay lands: a naturally shown window's reads start with no
    // harness poke, and a window the harness hid replays hidden — the facts, never a show.
    window_ready: async () => {
      await emit(WINDOW_VISIBILITY, { visible: windowShown, minimized: null });
      return null;
    },
    theme_apply: () => null,
    ...d3,
    ...lockStore.handlers,
    ...keyChangeStore.handlers,
    copy_recovery_key: (args) => {
      const opId = (args as { opId?: number } | undefined)?.opId ?? -1;
      const fn = keyChangeStore.owns(opId)
        ? keyChangeStore.handlers.copy_recovery_key
        : lockStore.handlers.copy_recovery_key;
      return fn?.(args);
    },
    op_recovery_key_saved: (args) => {
      const opId = (args as { opId?: number } | undefined)?.opId ?? -1;
      const fn = keyChangeStore.owns(opId)
        ? keyChangeStore.handlers.op_recovery_key_saved
        : lockStore.handlers.op_recovery_key_saved;
      return fn?.(args);
    },
    // The D.5 commands (WI-813): live reads, node status, notifier and inbox — each
    // from in-memory state, cancellable and stateful where Rust is. The held-IPC
    // harness (WI-816) may keep the named kinds for its own settle.
    ...d5Handlers(engine, store, options.holdReads ?? []),
    // Replaces exactly four of D.3d's read answers and adds the clipboard (flows.ts).
    ...flowHandlers(engine, store, d3),
    // D.12 (WI-440): Cluster & node lifecycle handlers sharing MockStore + MockOps.
    ...lifecycleHandlers(engine, store),
    // The tray (WI-951): the cached read answers the harness's state — no probe — and the
    // reply behaves as the harness tells it; see MockTrayHarness.
    tray_info: () => structuredClone(tray),
    tray_notice_reply: (args) => {
      const { requestId, choice } = (args ?? {}) as {
        requestId?: unknown;
        choice?: unknown;
      };
      trayTrace.push({ requestId: Number(requestId), choice: choice as TrayNoticeChoice });
      if (trayBehavior === 'hold') {
        return new Promise<void>((resolve, reject) => trayHeld.push({ resolve, reject }));
      }
      if (trayBehavior === 'ok') return null;
      return Promise.reject(trayBehavior.error);
    },
    // WI-953: the readiness handshake, native-faithful. prepare mints the
    // next never-reused id and replaces the one current registration
    // (the old episode's authority dies with the replacement); ready and
    // revoke answer only the current id of the current generation — a
    // stale id is refused, or a truthful revoke no-op — and a revoke of
    // the current id hints, as the native does when a pipeline dies.
    tray_notice_prepare: async () => {
      if (readinessFailure?.which === 'prepare') {
        const { error } = readinessFailure;
        readinessFailure = null;
        return Promise.reject(error);
      }
      readinessCounter += 1;
      currentRegistration = {
        id: readinessCounter,
        generation: readinessGeneration,
        ready: false,
      };
      readinessTrace.push({ id: readinessCounter, event: 'prepare' });
      return readinessCounter;
    },
    tray_notice_ready: async (args) => {
      const registration = Number((args as { registration?: unknown } | undefined)?.registration);
      const current = currentRegistration;
      const currentMatch =
        current !== null &&
        current.id === registration &&
        current.generation === readinessGeneration;
      if (readinessFailure?.which === 'ready' && currentMatch) {
        const { error } = readinessFailure;
        readinessFailure = null;
        return Promise.reject(error);
      }
      if (!currentMatch) return Promise.reject(READINESS_REFUSED);
      currentRegistration = { ...current, ready: true };
      readinessTrace.push({ id: registration, event: 'ready' });
      return null;
    },
    tray_notice_revoke: async (args) => {
      const registration = Number((args as { registration?: unknown } | undefined)?.registration);
      const current = currentRegistration;
      if (current === null || current.id !== registration) return null;
      currentRegistration = null;
      readinessTrace.push({ id: registration, event: 'revoke' });
      await emit(TRAY_CHANGED, null);
      return null;
    },
    // WI-993: the browser has no native authorization to read and nothing
    // to ask — the honest `unsupported` state, and the ask refused with
    // the same state, exactly as the Linux native answers. WI-997: the
    // take's decision is native, so the browser mirrors that same refusal:
    // an unsupported route claims nothing — `showIntroduction` false,
    // always, no marker anywhere.
    notice_permission_read: () => 'unsupported',
    notice_permission_request: () => ({ asked: false, state: 'unsupported' }),
    notice_permission_introduction_take: () => ({ showIntroduction: false }),
    update_check: () => ({
      currentVersion: '0.2.0',
      available: false,
      latestVersion: null,
      publishedAt: null,
      notes: null,
      canAutoInstall: false,
      message: 'In-app update checks are disabled in browser preview.',
    }),
    update_install: () =>
      Promise.reject({
        code: null,
        message: 'In-app update installation is unavailable in browser preview.',
        help: null,
        causes: [],
        fields: {},
      } satisfies UiError),
    ...(options.tools === 'found' && {
      toolchain_status: () => structuredClone(MOCK_TOOLCHAIN_FOUND),
    }),
    'plugin:window|minimize': () => null,
    'plugin:window|toggle_maximize': toggleMaximize,
    'plugin:window|internal_toggle_maximize': toggleMaximize,
    'plugin:window|is_maximized': () => maximized,
    'plugin:window|start_dragging': () => null,
    // A browser has no opener: a new tab stands in for it.
    'plugin:opener|open_url': (args) => {
      window.open(String((args as { url: string }).url), '_blank', 'noopener');
      return null;
    },
  };

  mockWindows('main');
  mockIPC(
    (cmd, args) => {
      const handler = Object.hasOwn(handlers, cmd) ? handlers[cmd] : undefined;
      if (handler === undefined) return Promise.reject(`Command ${cmd} not found (mock IPC)`);
      // Rust's gate: plugin commands never pass it, app commands only the allowed ones.
      const gated =
        !cmd.startsWith('plugin:') && !(ALLOWED_WHILE_LOCKED as readonly string[]).includes(cmd);
      if (lock.locked && gated) {
        return Promise.reject(uiError(DESKTOP_ERROR_CODES.LOCKED, 'AppRafter is locked.'));
      }
      return handler(args);
    },
    { shouldMockEvents: true },
  );
}
