// SPDX-FileCopyrightText: 2026 AppRafter contributors
// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//
// landing/web smoke — lock down the Astro scaffold + design-token
// invariants so an accidental delete or drift is caught in CI before
// it lands on apprafter.dev.

import { describe, expect, test } from 'bun:test';
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { cueTokenize } from './src/lib/cue-highlight';

const ROOT = import.meta.dir;

describe('landing/web scaffold', () => {
  test('astro + svelte configs present', () => {
    expect(existsSync(join(ROOT, 'astro.config.ts'))).toBe(true);
    expect(existsSync(join(ROOT, 'svelte.config.js'))).toBe(true);
  });

  test('self-hosted Roboto WOFF2 files committed', () => {
    for (const w of ['400', '500', '700']) {
      expect(existsSync(join(ROOT, `public/fonts/roboto-${w}.woff2`))).toBe(true);
    }
    for (const w of ['400', '500']) {
      expect(existsSync(join(ROOT, `public/fonts/roboto-mono-${w}.woff2`))).toBe(true);
    }
  });

  test('Apache-2.0 attribution for Roboto present', () => {
    const license = readFileSync(join(ROOT, 'public/fonts/LICENSE-Roboto.txt'), 'utf8');
    expect(license).toContain('Apache License');
  });

  test('design tokens include accent + dark/light theme split', () => {
    const tokens = readFileSync(join(ROOT, 'src/styles/tokens.css'), 'utf8');
    expect(tokens).toContain(':root');
    // tokens.css aligns colons — match accent regardless of intervening whitespace.
    expect(tokens).toMatch(/--accent:\s+#14b8a6/);
    expect(tokens).toContain("[data-theme='light']");
    expect(tokens).toMatch(/--bg:\s+#0a0e1a/);
    expect(tokens).toMatch(/--bg:\s+#fafafa/);
  });

  test('theme init script flips data-theme on <html>', () => {
    const init = readFileSync(join(ROOT, 'src/lib/theme-init.ts'), 'utf8');
    expect(init).toContain('THEME_INIT_SCRIPT');
    expect(init).toContain('data-theme');
    expect(init).toContain('apprafter-theme');
  });
});

describe('hero section pieces', () => {
  test('all four hero source files exist', () => {
    for (const f of [
      'src/components/hero/Hero.astro',
      'src/components/hero/HeroCodeBlock.astro',
      'src/components/hero/CodeCopyButton.svelte',
      'src/components/hero/WaitlistForm.svelte',
    ]) {
      expect(existsSync(join(ROOT, f))).toBe(true);
    }
  });

  test('hero copy uses the BRIEF v2.2 headline + license + status badge', () => {
    // Phase H moved hero copy from Hero.astro into the
    // landingHero.json fallback (mirroring the Payload global).
    const heroJson = readFileSync(join(ROOT, 'src/data/fallback/landingHero.json'), 'utf8');
    expect(heroJson).toContain('€5 VPS');
    // The hero states the licensing posture, and states it accurately.
    // It used to pin the literal string "Open source", which is what the
    // owner deliberately moved away from — FSL-1.1-Apache-2.0 is
    // source-available, not OSI open source, and the hero's own footnote
    // has always said so. A pin on the old wording is now a guard against
    // the correction rather than for it, so what is pinned is the claim
    // the licence supports.
    expect(heroJson).toContain('Source Available');
    expect(heroJson.toLowerCase()).not.toContain('open source');
    // ADR 0032 license string — must NOT slip back to FSL-1.1-MIT.
    expect(heroJson).toContain('FSL-1.1-Apache-2.0');
    expect(heroJson).not.toContain('FSL-1.1-MIT');
    // Status badge — honesty pass (2026-06-15): Phase 2 shipped, Tier 1 live,
    // Tier 2 + managed still in development (no "shipped on Tier 2" claim).
    expect(heroJson).toContain('v0.2 · Phase 2 shipped');
    expect(heroJson).not.toContain('shipped on Tier 1 and Tier 2');
    // Hero CUE manifest is valid against schemas/v1alpha1 (see Task 1):
    // correct env forms + public hostname, none of the old invalid syntax.
    expect(heroJson).toContain('claim.pg.url');
    expect(heroJson).toContain('secret: \\"stripe/api-key\\"');
    expect(heroJson).toContain('hostname: \\"billing.example.com\\"');
    expect(heroJson).not.toContain('public:  true');
    expect(heroJson).not.toContain('claim.pg.uri');
    expect(heroJson).not.toContain('network: \\"vpn\\"');
  });

  test('no fallback restates the licence as "open source"', () => {
    // The correction above is not the hero's alone — the SEO fields, the
    // value props, the footer and the terms page each state the posture
    // too. They diverged once: the owner fixed the wording in Payload,
    // the fallbacks kept the old string, and a fallback-built release
    // overwrote the CMS-built image, so the site silently said
    // "Open source" again. The fallbacks are the copy of record whenever
    // the CMS is unreachable, so the claim is pinned across all of them.
    // The abbreviation makes the same claim: a standalone "OSS" token
    // (case-sensitive, on word boundaries) once named the self-hosted
    // platform in the comparison and roadmap copy, so it is rejected too.
    const dir = join(ROOT, 'src/data/fallback');
    const offenders = readdirSync(dir)
      .filter((f) => f.endsWith('.json'))
      .filter((f) => {
        const copy = readFileSync(join(dir, f), 'utf8');
        return /open[- ]source/i.test(copy) || /\bOSS\b/.test(copy);
      });
    expect(offenders).toEqual([]);
  });

  test('waitlist form POSTs to /api/waitlist-signups + renders interest checkboxes + handles preselect', () => {
    const wl = readFileSync(join(ROOT, 'src/components/hero/WaitlistForm.svelte'), 'utf8');
    expect(wl).toContain('/api/waitlist-signups');
    expect(wl).toContain('PUBLIC_CMS_URL');
    expect(wl).toContain("'waitlist:toggle'");
    // new: interests are submitted + the toggle carries an optional preselect
    expect(wl).toContain('interests');
    expect(wl).toContain('preselect');
    expect(wl).toContain('scrollIntoView');
  });
});

describe('page shell (Phase G)', () => {
  test('BaseLayout owns <head>, og:*, twitter:*, JSON-LD slot', () => {
    const layoutPath = join(ROOT, 'src/components/layout/BaseLayout.astro');
    expect(existsSync(layoutPath)).toBe(true);
    const layout = readFileSync(layoutPath, 'utf8');
    // Required <head> surface.
    expect(layout).toContain('<title>');
    expect(layout).toContain('og:site_name');
    expect(layout).toContain('og:image');
    expect(layout).toContain('twitter:card');
    expect(layout).toContain('rel="canonical"');
    expect(layout).toContain('rel="preload"');
    // Allows page-specific head injection (JSON-LD).
    expect(layout).toContain('<slot name="head" />');
  });

  test('index.astro emits Organization + SoftwareApplication JSON-LD', () => {
    const idx = readFileSync(join(ROOT, 'src/pages/index.astro'), 'utf8');
    // Quote style follows Biome's single-quote formatting; assert
    // the type values rather than the exact quoting.
    expect(idx).toMatch(/'@type':\s*'Organization'/);
    expect(idx).toMatch(/'@type':\s*'SoftwareApplication'/);
    expect(idx).toContain('application/ld+json');
  });
});

describe('favicon — well-formed, theme-adaptive, cache-busted', () => {
  const svg = readFileSync(join(ROOT, 'public/favicon.svg'), 'utf8');

  test('no double-hyphen inside any XML comment (regression)', () => {
    // `--` inside <!-- --> makes the SVG not well-formed XML; the browser
    // refuses to parse it and the favicon silently breaks.
    const commentBodies = [...svg.matchAll(/<!--([\s\S]*?)-->/g)].map((m) => m[1]);
    expect(commentBodies.length).toBeGreaterThan(0);
    for (const body of commentBodies) {
      expect(body).not.toContain('--');
    }
  });

  test('transparent + theme-adaptive + on-palette', () => {
    expect(svg).toContain('prefers-color-scheme'); // mark follows OS theme
    expect(svg).toContain('#14b8a6'); // brand accent kept on the roof
    expect(svg).not.toContain('#03110e'); // off-palette foreground gone
    expect(svg).not.toContain('<rect'); // no filled tile — transparent
  });

  test('a legacy favicon.ico is shipped for bare-root browser probes', () => {
    expect(existsSync(join(ROOT, 'public/favicon.ico'))).toBe(true);
  });

  test('BaseLayout cache-busts every icon + og ref through assetVersion', () => {
    const layout = readFileSync(join(ROOT, 'src/components/layout/BaseLayout.astro'), 'utf8');
    expect(layout).toContain('assetVersion');
    // each icon href carries a content-hash ?v= query
    expect(layout).toMatch(/\/favicon\.svg\?v=/);
    expect(layout).toMatch(/assetVersion\('favicon\.ico'\)/);
    expect(layout).toMatch(/assetVersion\('favicon-16\.png'\)/);
    expect(layout).toMatch(/assetVersion\('apple-touch-icon\.png'\)/);
    // og:image is versioned too (local assets only)
    expect(layout).toContain('ogImageVersioned');
  });
});

describe('polish — sitemap, robots, 404, legal stubs (Phase I)', () => {
  test('robots.txt allows everything + advertises sitemap', () => {
    const r = readFileSync(join(ROOT, 'public/robots.txt'), 'utf8');
    expect(r).toContain('User-agent: *');
    expect(r).toContain('Allow: /');
    expect(r).toContain('Sitemap: https://apprafter.dev/sitemap-index.xml');
  });

  test('Astro sitemap integration registered in astro.config.ts', () => {
    const cfg = readFileSync(join(ROOT, 'astro.config.ts'), 'utf8');
    expect(cfg).toContain('@astrojs/sitemap');
    expect(cfg).toContain('sitemap()');
  });

  test('404 + privacy + terms pages present + carry noindex robots meta', () => {
    for (const page of ['404.astro', 'privacy.astro', 'terms.astro']) {
      const p = join(ROOT, 'src/pages', page);
      expect(existsSync(p)).toBe(true);
      const src = readFileSync(p, 'utf8');
      expect(src).toContain('noindex');
    }
  });

  test('Privacy + Terms reference ADR 0032 / FSL-1.1-Apache-2.0 instead of MIT', () => {
    for (const page of ['privacy.astro', 'terms.astro']) {
      const src = readFileSync(join(ROOT, 'src/pages', page), 'utf8');
      expect(src).not.toContain('FSL-1.1-MIT');
    }
    const terms = readFileSync(join(ROOT, 'src/pages/terms.astro'), 'utf8');
    expect(terms).toContain('FSL-1.1-Apache-2.0');
  });
});

describe('content sections (Phase F)', () => {
  test('all eight section source files exist', () => {
    for (const f of [
      'src/components/sections/ValueProps.astro',
      'src/components/sections/ScalingJourney.astro',
      'src/components/sections/TierLadder.astro',
      'src/components/sections/Comparison.astro',
      'src/components/sections/BoringTech.astro',
      'src/components/sections/Advantages.astro',
      'src/components/sections/Roadmap.astro',
      'src/components/sections/BootstrapStrip.astro',
    ]) {
      expect(existsSync(join(ROOT, f))).toBe(true);
    }
  });

  test('roadmap phase ids are stable anchors for comparison cross-links', () => {
    // The slug formula lives in src/lib/phase-anchor.ts (id-derived,
    // R2) and the link target lives in comparison.json — both must
    // agree on the same id anchor. The old label-derived slug doubled
    // to #roadmap-phase-phase-8; that must never come back.
    const cmpJson = readFileSync(join(ROOT, 'src/data/fallback/comparison.json'), 'utf8');
    const roadmap = readFileSync(join(ROOT, 'src/components/sections/Roadmap.astro'), 'utf8');
    expect(cmpJson).toContain('#roadmap-phase-federation');
    expect(cmpJson).not.toContain('#roadmap-phase-phase-8');
    expect(roadmap).toContain('phaseAnchor');
    expect(roadmap).not.toContain('roadmap-phase-phase');
  });

  test('PRES-02: every unreleased boringTech item carries a phase chip', () => {
    const bt = readFileSync(join(ROOT, 'src/components/sections/BoringTech.astro'), 'utf8');
    for (const name of [
      'Talos Linux',
      'ClickHouse',
      'OpenBao',
      'Backstage',
      'Kamaji + Capsule',
      'MCP server with agentic safety gate',
      'NATS-based audit log layer on top of kine',
    ]) {
      expect(bt).toContain(name);
    }
    expect(bt).toContain('<PhaseChip id={itemPhase[item.name]!} />');
    const btJson = readFileSync(join(ROOT, 'src/data/fallback/boringTech.json'), 'utf8');
    expect(btJson).not.toContain('Hard multi-tenancy (Phase 5)');
  });

  test('all section eyebrows are unique (no copy-paste collisions)', () => {
    // Every section's eyebrow lives in its fallback JSON — ValueProps
    // moved its previously-hardcoded "Why AppRafter" into the CMS
    // global + fallback in the CMS-copy migration, so all seven read
    // uniformly. Assert the set has the right size — no duplicates.
    const sectionJsons = [
      'valueProps',
      'scalingJourney',
      'tierLadder',
      'comparison',
      'boringTech',
      'advantages',
      'roadmap',
    ];
    const eyebrows = new Set<string>();
    for (const name of sectionJsons) {
      const data = JSON.parse(readFileSync(join(ROOT, `src/data/fallback/${name}.json`), 'utf8'));
      expect(data.eyebrow).toBeTruthy();
      expect(eyebrows.has(data.eyebrow)).toBe(false);
      eyebrows.add(data.eyebrow);
    }
    // 7 sections, 7 unique eyebrows.
    expect(eyebrows.size).toBe(7);
  });
});

describe('CMS client (Phase H)', () => {
  test('lib/cms.ts exposes one getter per Payload global', () => {
    const cms = readFileSync(join(ROOT, 'src/lib/cms.ts'), 'utf8');
    const getters = [
      'getSiteSettings',
      'getLandingHero',
      'getValueProps',
      'getScalingJourney',
      'getTierLadder',
      'getComparison',
      'getTransparency',
      'getBoringTech',
      'getAdvantages',
      'getRoadmap',
      'getBootstrapStrip',
      'getFooterContent',
      'getWaitlistCopy',
    ];
    for (const g of getters) {
      expect(cms).toContain(`export const ${g}`);
    }
    // Dev fallback path + prod fail-loudly path both wired.
    expect(cms).toContain('import.meta.glob');
    expect(cms).toContain('PROD');
    expect(cms).toContain('DEV');
  });

  test('fallback JSON for each global is present', () => {
    const files = [
      'siteSettings',
      'landingHero',
      'valueProps',
      'scalingJourney',
      'tierLadder',
      'comparison',
      'transparency',
      'boringTech',
      'advantages',
      'roadmap',
      'bootstrapStrip',
      'footer',
      'waitlistCopy',
    ];
    for (const f of files) {
      expect(existsSync(join(ROOT, `src/data/fallback/${f}.json`))).toBe(true);
    }
  });

  test('renderCopyright {{year}} substitution helper is exported from cms.ts', () => {
    // The runtime function relies on Vite's import.meta.glob and
    // can't be loaded under Bun test directly — assert its source
    // shape instead.
    const cms = readFileSync(join(ROOT, 'src/lib/cms.ts'), 'utf8');
    expect(cms).toMatch(/export function renderCopyright\(/);
    expect(cms).toContain('{{year}}');
  });

  test('LANDING_USE_FALLBACK=1 opts the prod build into JSON fallbacks', () => {
    // Docker build sets this so the image is reproducible without
    // a reachable Payload at image-build time.
    const cms = readFileSync(join(ROOT, 'src/lib/cms.ts'), 'utf8');
    expect(cms).toContain('LANDING_USE_FALLBACK');
    expect(cms).toContain('USE_FALLBACK');
  });
});

describe('Application manifests — prod + preview pair', () => {
  // Walk-fix 2026-05-25: temporarily pinned to :latest while
  // the landing-promote-to-prod.yml + landing-preview-build.yml
  // workflows haven't yet seeded :prod / :preview tags in
  // ghcr. The registry currently carries only :latest +
  // landing-vX.Y.Z, so pinning to :prod / :preview produces
  // ImagePullBackOff on real clusters. Revisit once the
  // promotion workflows fire and the manifests can flip back
  // to their proper rolling-tag conventions.
  test('Application.cue (prod) pins landing-web image + carries apprafter.dev hostname label', () => {
    const m = readFileSync(join(ROOT, 'apprafter/Application.cue'), 'utf8');
    expect(m).toContain('name:      "landing-web"');
    expect(m).toContain('"ghcr.io/apprafter/landing-web:latest"');
    expect(m).toContain('"apprafter.io/hostname":  "apprafter.dev"');
  });

  test('Application-preview.cue pins landing-web image + carries preview.apprafter.dev label', () => {
    const m = readFileSync(join(ROOT, 'apprafter/Application-preview.cue'), 'utf8');
    expect(m).toContain('name:      "landing-web-preview"');
    // The preview stream, and specifically NOT `:latest`. Production
    // watches `:latest`, so a preview host pinned there serves what is
    // already public — and the inspection the promotion flow exists for
    // would be inspecting the live site. The manifest carried `:latest`
    // for its whole life and this assertion was what let it.
    expect(m).toContain('"ghcr.io/apprafter/landing-web:preview"');
    expect(m).not.toContain('"ghcr.io/apprafter/landing-web:latest"');
    expect(m).toContain('"apprafter.io/hostname": "preview.apprafter.dev"');
    // Same package so `cue vet ./apprafter/` covers both files in
    // one pass.
    expect(m).toContain('package apprafter');
  });
});

describe('container build surface (Phase J+)', () => {
  test('Dockerfile + Caddyfile present for web', () => {
    expect(existsSync(join(ROOT, 'Dockerfile'))).toBe(true);
    expect(existsSync(join(ROOT, 'Caddyfile'))).toBe(true);
  });

  test('web Dockerfile builds via fallback by default + accepts the override args', () => {
    const df = readFileSync(join(ROOT, 'Dockerfile'), 'utf8');
    // Default ARGs match the release path (release-landing.yml).
    expect(df).toMatch(/ARG LANDING_USE_FALLBACK=1/);
    expect(df).toMatch(/ARG LANDING_CMS_URL=https:\/\/cms\.apprafter\.dev/);
    expect(df).toMatch(/ARG PUBLIC_CMS_URL=https:\/\/cms\.apprafter\.dev/);
    // Rebuild path (rebuild-landing-web.yml) overrides the first
    // two — verify the build-arg surface exists.
    expect(df).toContain('ENV LANDING_USE_FALLBACK=${LANDING_USE_FALLBACK}');
    expect(df).toContain('ENV LANDING_CMS_URL=${LANDING_CMS_URL}');
    // Two-stage: bun builder + caddy runtime.
    expect(df).toMatch(/FROM oven\/bun.*AS builder/);
    expect(df).toMatch(/FROM caddy.*AS runtime/);
  });

  test('Caddyfile serves dist + 404 fallback + immutable cache for assets', () => {
    const cf = readFileSync(join(ROOT, 'Caddyfile'), 'utf8');
    expect(cf).toContain('/usr/share/caddy');
    expect(cf).toContain('try_files {path} {path}/index.html =404');
    expect(cf).not.toContain('try_files {path} {path}/ /404.html');
    expect(cf).toContain('handle_errors');
    expect(cf).toContain('/404.html');
    expect(cf).toContain('encode gzip zstd');
    expect(cf).toMatch(/\/fonts\/\*.*immutable/);
  });
});

describe('cue-highlight build-time tokenizer', () => {
  test('keyword + string + number + comment classes attach', () => {
    // The tokenizer matches sections.jsx (renderCue) behaviour:
    // comments are only highlighted when they begin a line; inline
    // trailing // tokens fall back to plain idents. That's fine for
    // the one CUE snippet we ship in hero.
    const html = cueTokenize('apiVersion: "foo"\n// trailing\nreplicas: 3');
    expect(html).toContain('<span class="tok-key">apiVersion</span>');
    expect(html).toContain('<span class="tok-str">&quot;foo&quot;</span>');
    expect(html).toContain('<span class="tok-num">3</span>');
    expect(html).toContain('<span class="tok-cmt">// trailing</span>');
  });

  test('every output line is wrapped in a <div> for stable line height', () => {
    const html = cueTokenize('a: 1\nb: 2\nc: 3');
    const lines = (html.match(/<div/g) ?? []).length;
    expect(lines).toBe(3);
  });

  test('escapes HTML metacharacters in identifiers and strings', () => {
    const html = cueTokenize('x: "<script>"');
    expect(html).not.toContain('<script>');
    expect(html).toContain('&lt;script&gt;');
  });
});

describe('honesty pass — tiers (2026-06-15)', () => {
  test('Tier 2 is no longer marked Available now; carries Phase 3', () => {
    const tl = readFileSync(join(ROOT, 'src/data/fallback/tierLadder.json'), 'utf8');
    const data = JSON.parse(tl);
    const t2 = data.cards.find((c: { num: string }) => c.num === 'Tier 2');
    expect(t2.status).toBe('roadmap');
    expect(t2.statusText).toContain('Phase 3');
    expect(t2.statusText).not.toContain('Available now');
  });

  test('TierLadder renders a waitlist button that dispatches the toggle with a preselect', () => {
    const c = readFileSync(join(ROOT, 'src/components/sections/TierLadder.astro'), 'utf8');
    expect(c).toContain('waitlist:toggle');
    expect(c).toContain('preselect');
    expect(c).toContain('data-preselect');
    // only T1 lights the stair now
    expect(c).toContain('n <= 1');
    expect(c).not.toContain('n <= 2');
  });

  test('advantages no longer claims Tier 2 / JetStream as available today', () => {
    const a = readFileSync(join(ROOT, 'src/data/fallback/advantages.json'), 'utf8');
    expect(a).not.toContain('Today: Tier 1 + Tier 2');
    expect(a).not.toContain('Works today on Tier 2 and above');
    expect(a).not.toContain('Today: Postgres · JetStream · Redis');
    expect(a).toContain('Phase 3');
  });

  test('scaling journey no longer says Tier 2 is ready at signup', () => {
    const s = readFileSync(join(ROOT, 'src/data/fallback/scalingJourney.json'), 'utf8');
    expect(s).not.toContain('Tier 1 and Tier 2 ready at signup');
    expect(s).toContain('ships in Phase 3');
  });

  test('roadmap leads with Phase 3 (production multi-node + observability)', () => {
    const data = JSON.parse(readFileSync(join(ROOT, 'src/data/fallback/roadmap.json'), 'utf8'));
    expect(data.phases[0].num).toBe('Phase 3');
    expect(data.phases[0].title).toContain('Production multi-node');
    // The federation entry must still be present — comparison.json
    // cross-links its anchor. 2.23c dropped the `+`; the label and the
    // registry moved in one commit, so this asserts the new spelling and
    // would fail on a half-done sweep.
    expect(JSON.stringify(data)).toContain('Phase 8');
    expect(JSON.stringify(data)).not.toContain('Phase 8+');
  });

  test('waitlist copy carries the 5 phase-keyed interests', () => {
    const data = JSON.parse(
      readFileSync(join(ROOT, 'src/data/fallback/waitlistCopy.json'), 'utf8'),
    );
    expect(data.interestsLabel).toBeTruthy();
    const keys = data.interests.map((i: { key: string }) => i.key).sort();
    expect(keys).toEqual(['managed', 'observability', 'tier2', 'tier3', 'tier4']);
  });

  test('Comparison plans table has a Managed waitlist button preselecting managed', () => {
    const c = readFileSync(join(ROOT, 'src/components/sections/Comparison.astro'), 'utf8');
    expect(c).toContain('waitlist:toggle');
    expect(c).toContain("preselect: 'managed'");
  });

  test('valueProps no longer present-tense-claims jetstream or Tier 2 HA', () => {
    const vp = readFileSync(join(ROOT, 'src/data/fallback/valueProps.json'), 'utf8');
    expect(vp).not.toContain('needs.jetstream');
    expect(vp).toContain('Phase 3');
  });

  test('deferred local-dev / dev-mode is not claimed anywhere in user-facing copy', () => {
    for (const f of ['advantages', 'boringTech', 'valueProps', 'scalingJourney']) {
      const s = readFileSync(join(ROOT, `src/data/fallback/${f}.json`), 'utf8').toLowerCase();
      expect(s).not.toContain('local dev');
      expect(s).not.toContain('dev mode');
      expect(s).not.toContain('k3d');
    }
  });

  test('kine+NATS replayable audit log is framed as R&D / on request (NATS is the definite Phase 3 item)', () => {
    const a = readFileSync(join(ROOT, 'src/data/fallback/advantages.json'), 'utf8');
    const r = readFileSync(join(ROOT, 'src/data/fallback/roadmap.json'), 'utf8');
    const bt = readFileSync(join(ROOT, 'src/data/fallback/boringTech.json'), 'utf8');
    // no "out of the box" / "ships in Phase 3" certainty for the kine audit log
    expect(a).not.toContain('out of the box');
    expect(a).toMatch(/R&D|on request|exploratory/i);
    // roadmap: NATS is definite; the kine audit log is qualified as exploratory/on-request
    expect(r).toContain('NATS JetStream');
    expect(r).toMatch(/exploratory|on request|R&D/i);
    // the boringTech "audit log on top of kine" entry is no longer an opt-in upgrade promise
    expect(bt).not.toContain('opt-in upgrade on Tier 1');
  });
});

describe('download surface (2.23b)', () => {
  const installer = () => readFileSync(join(ROOT, 'public/install.sh'), 'utf8');

  test('the installer is published — public/ is copied verbatim, so this path IS the URL', () => {
    expect(existsSync(join(ROOT, 'public/install.sh'))).toBe(true);
    expect(installer()).toContain('SPDX-License-Identifier');
  });

  test('every published target triple is handled, and the unpublished one is refused by name', () => {
    // Kept in step with the matrix in .github/workflows/release-cli.yml.
    const sh = installer();
    for (const triple of [
      'x86_64-unknown-linux-gnu',
      'x86_64-apple-darwin',
      'aarch64-apple-darwin',
    ]) {
      expect(sh).toContain(triple);
    }
    // Linux ARM is deliberately not built. Offering a link that 404s is
    // worse than saying so.
    expect(sh).toMatch(/Linux\/aarch64/);
    expect(sh).toMatch(/build from source/i);
  });

  test('the installer NEVER asks GitHub for /releases/latest and paginates past fixed windows', () => {
    // THE bug this whole surface exists to fix. Six workflows publish
    // releases into this monorepo, so /releases/latest returns the newest
    // across ALL series and the download URL built from it 404s; a fixed
    // 30-release window also breaks under bursts of desktop/chart releases.
    const sh = installer();
    // Comment lines are excluded: the header explains WHY /releases/latest
    // and fixed windows fail and has to be allowed to name them.
    const code = sh
      .split('\n')
      .filter((l) => !l.trimStart().startsWith('#'))
      .join('\n');
    expect(code).not.toContain('releases/latest');
    expect(code).not.toContain('per_page=30');
    expect(code).toContain('releases?per_page=100&page=$page');
    expect(code).toContain('^v[0-9]+\\.[0-9]+\\.[0-9]+$');
  });

  test('install.sh passes POSIX syntax check and resolves past a 100-entry non-CLI page', async () => {
    const shPath = join(ROOT, 'public/install.sh');
    const syntax = spawnSync('sh', ['-n', shPath], { encoding: 'utf8' });
    expect(syntax.status).toBe(0);

    const requestedPages: string[] = [];
    const page1 = Array.from({ length: 100 }, (_, i) => ({
      tag_name: i % 2 === 0 ? `desktop/v0.1.${i}` : `platform-stack/v0.2.${i}`,
    }));
    const page2 = [{ tag_name: 'v0.2.80' }];
    const server = Bun.serve({
      port: 0,
      hostname: '127.0.0.1',
      fetch(req) {
        const url = new URL(req.url);
        if (url.pathname === '/repos/AppRafter/apprafter/releases') {
          const page = url.searchParams.get('page') ?? '1';
          const perPage = url.searchParams.get('per_page') ?? '';
          requestedPages.push(`${perPage}:${page}`);
          return Response.json(page === '1' ? page1 : page2);
        }
        return new Response('missing fixture asset', { status: 404 });
      },
    });
    try {
      const apiBase = `http://127.0.0.1:${server.port}`;
      const proc = Bun.spawn(['sh', shPath], {
        env: {
          ...process.env,
          APPRAFTER_GITHUB_API_URL: apiBase,
          APPRAFTER_GITHUB_DOWNLOAD_URL: `${apiBase}/download`,
        },
        stdout: 'pipe',
        stderr: 'pipe',
      });
      const [status, stderr] = await Promise.all([proc.exited, new Response(proc.stderr).text()]);
      expect(status).toBe(1);
      expect(requestedPages).toEqual(['100:1', '100:2']);
      expect(stderr).toContain('newest CLI release is v0.2.80');
      expect(stderr).toContain('could not download');
    } finally {
      server.stop(true);
    }
  });

  test('nothing is installed that was not verified', () => {
    const sh = installer();
    expect(sh).toContain('.sha256');
    // Both spellings: macOS ships shasum, most Linux images ship sha256sum.
    expect(sh).toContain('shasum -a 256 -c');
    expect(sh).toContain('sha256sum -c');
    // And the branch that matters most: no checksum tool must REFUSE,
    // never shrug. A script that reports success without verifying is
    // the one outcome this may not have.
    expect(sh).toMatch(/neither shasum nor sha256sum/);
  });

  test('the section is reachable both ways, from one component', () => {
    expect(existsSync(join(ROOT, 'src/components/sections/Download.astro'))).toBe(true);
    expect(readFileSync(join(ROOT, 'src/pages/index.astro'), 'utf8')).toContain('<Download />');
    const page = readFileSync(join(ROOT, 'src/pages/download.astro'), 'utf8');
    expect(page).toContain('<Download />');
    expect(readFileSync(join(ROOT, 'src/components/sections/Download.astro'), 'utf8')).toContain(
      'id="download"',
    );
  });

  test('no version is baked into the download markup', () => {
    // `landingHero.json`'s statusBadge is the cautionary tale: a version
    // in the source goes stale silently, and the gates around it compare
    // it to the CMS rather than to reality. Every asset link here is
    // resolved client-side, so there is nothing to go stale.
    const section = readFileSync(join(ROOT, 'src/components/sections/Download.astro'), 'utf8');
    // The rendered element only: the frontmatter and the script carry
    // comments that NAME the tags this rule is about (`v0.1.0-mvp`,
    // `operator/v0.1.134`), and a check that cannot tell an explanation
    // from a claim would force those comments out.
    const from = section.indexOf('<section');
    const to = section.indexOf('</section>');
    expect(from).toBeGreaterThan(-1);
    expect(to).toBeGreaterThan(from);
    expect(section.slice(from, to)).not.toMatch(/v\d+\.\d+\.\d+/);
    expect(section).toContain('releases?per_page=${perPage}&page=${page}');
    expect(section).not.toContain('per_page=30');
    expect(section).toContain('!r?.draft');
  });

  test('desktop installers, desktop/v tag resolution, and unsigned notes are present', () => {
    const section = readFileSync(join(ROOT, 'src/components/sections/Download.astro'), 'utf8');
    expect(section).toContain('AppRafter Desktop');
    expect(section).toContain('desktop\\/v\\d+\\.\\d+\\.\\d+');
    for (const kind of ['deb', 'rpm', 'appimage', 'dmg', 'exe', 'msi']) {
      expect(section).toContain('data-desktop-kind={item.kind}');
      expect(section).toContain(`'${kind}-sha'`);
    }
    expect(section).toContain('com.apple.quarantine');
    expect(section).toContain('SmartScreen');
    expect(section).toContain('https://docs.apprafter.dev/operator-guide/desktop-app/');
  });

  test('Linux CLI glibc 2.28 floor is documented in install.sh and Download.astro (WI-397)', () => {
    const sh = installer();
    const section = readFileSync(join(ROOT, 'src/components/sections/Download.astro'), 'utf8');
    expect(sh).toContain('glibc >= 2.28');
    expect(section).toContain('glibc 2.28');
  });
});
