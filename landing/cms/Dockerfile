# SPDX-License-Identifier: FSL-1.1-Apache-2.0
#
# landing-cms image — Payload 3 + Next 15 in standalone output
# mode. Runtime is Node 24 Alpine; Sharp's musl native binary
# ships with @img/sharp-libvips-linuxmusl-x64.
#
# Build context: the workspace root `landing/` (same as
# landing-web).
#
#   docker build -f landing/cms/Dockerfile -t landing-cms landing/
#
# DATABASE_URL + PAYLOAD_SECRET + SMTP_* are runtime-only — the
# build doesn't need them. payload.config.ts reads them lazily
# when getPayload() is called from an API route.

# -----------------------------------------------------------------
# Stage 1: build the Next.js + Payload bundle
# -----------------------------------------------------------------
FROM oven/bun:1.4-alpine AS builder
WORKDIR /landing

# Build deps for Sharp's prebuilt musl binaries.
RUN apk add --no-cache libc6-compat

COPY package.json bun.lock tsconfig.base.json ./
COPY web/package.json web/package.json
COPY cms/package.json cms/package.json

RUN bun install --frozen-lockfile

COPY cms cms

# The CMS bundles the shared phase registry at build time
# (waitlistPhaseOptions.ts and the Roadmap `num` validate import it
# across the web/ workspace). Only web/package.json is copied above, so
# the registry file itself must be present for the Next build to
# resolve + inline it — it stays the single source
# (landing/web/src/data/phases.json); nothing is kept at runtime.
COPY web/src/data/phases.json web/src/data/phases.json

# Next standalone output writes to cms/.next/standalone with the
# workspace root as the tracing base (set in next.config.mjs).
RUN cd cms && bun run build

# Bundle the content-seed script into one self-contained ESM file the
# runtime image runs with plain node (no bun, no payload CLI). ESM
# (not CJS) because Payload's lexical richtext uses top-level await.
# Native deps (sharp, pg) stay external — they resolve from the
# standalone node_modules at runtime. NODE_ENV=production is set so
# bun inlines it into the bundle (it inlines process.env.NODE_ENV at
# build time); otherwise the Payload adapter takes the dev branch and
# tries to `pushDevSchema` via drizzle-kit, which is absent at runtime.
# The post-deploy Job runs this once as `node cms/seed.mjs` (SEED_IF_EMPTY=1).
RUN cd cms && NODE_ENV=production bun build src/seed/seed.ts --target=node --format=esm \
      --external sharp --external pg --outfile /landing/seed.mjs

# Next's file-tracer (nft) does not reliably copy a handful of
# Payload's runtime deps into the standalone tree: they are required
# only from lazily-loaded Payload code paths (upload SSRF guard →
# undici, realtime → ws, schema validation → ajv) that nft cannot
# follow through Bun's symlinked `.bun` store. They survive a glibc
# build but are dropped on this Alpine/musl one, 500ing the admin
# with MODULE_NOT_FOUND. The standalone `cms/seed.mjs` bundle also
# marks `pg` and `sharp` as external, so they (and their full
# transitive closures, e.g. `pg-types`, `postgres-*`, `split2`,
# `@img/*`, `detect-libc`, `semver`) must sit on `/app/cms/node_modules`.
# Walk Bun's store with a BFS and stage each package dereferenced into
# `/landing/runtime-deps`; keep this version-agnostic and cover
# transitive-only deps (`ws`, `ajv`). `@builder.io/partytown` is
# intentionally skipped — it is an optional Next dep, never installed
# nor executed by the admin.
RUN bun -e '
import fs from "node:fs";
import path from "node:path";
const out = "/landing/runtime-deps";
const bunStore = "/landing/node_modules/.bun";
fs.mkdirSync(out, { recursive: true });
const roots = ["undici", "ws", "ajv", "pg", "sharp"];
const seen = new Set();
const q = [];
function enqueue(nmDir) {
  if (fs.existsSync(nmDir)) q.push(nmDir);
}
function stagePkg(entryPath, pkgName) {
  if (seen.has(pkgName)) return;
  let real;
  try { real = fs.realpathSync(entryPath); } catch { return; }
  if (!fs.statSync(real).isDirectory()) return;
  seen.add(pkgName);
  const dest = path.join(out, pkgName);
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  fs.cpSync(real, dest, { recursive: true, dereference: true });
  const marker = "/node_modules/";
  const idx = real.lastIndexOf(marker);
  if (idx !== -1) enqueue(real.slice(0, idx) + marker);
}
function scan(nmDir) {
  for (const ent of fs.readdirSync(nmDir)) {
    if (ent === ".bin" || ent === ".bun" || ent === "@types") continue;
    const p = path.join(nmDir, ent);
    if (ent.startsWith("@")) {
      try {
        if (!fs.statSync(p).isDirectory()) continue;
      } catch {
        continue;
      }
      for (const sub of fs.readdirSync(p)) stagePkg(path.join(p, sub), `${ent}/${sub}`);
    } else {
      stagePkg(p, ent);
    }
  }
}
for (const r of roots) {
  const cmsPath = path.join("/landing/cms/node_modules", r);
  if (fs.existsSync(cmsPath)) {
    stagePkg(cmsPath, r);
    continue;
  }
  const matches = fs.readdirSync(bunStore).filter((d) => d.startsWith(`${r}@`));
  for (const m of matches) {
    enqueue(path.join(bunStore, m, "node_modules"));
    break;
  }
}
while (q.length > 0) scan(q.shift());
for (const r of roots) {
  if (!fs.existsSync(path.join(out, r))) {
    console.error(`FATAL: runtime-dep ${r} missing after staging`);
    process.exit(1);
  }
}
console.log(`staged ${seen.size} runtime-dep package(s)`);
'

# -----------------------------------------------------------------
# Stage 2: minimal Node runtime
# -----------------------------------------------------------------
# Node pins its LTS MAJOR, not a minor: fixes (security releases included)
# ship only on the line's newest minor, so a minor pin would freeze this
# publicly reachable runtime. scripts/upstream-pins.json `image-node`.
FROM node:24-alpine AS runtime
WORKDIR /app

ENV NODE_ENV=production
# Default port — overridden by LANDING_CMS_PORT at runtime when set.
ENV PORT=3000
ENV HOSTNAME=0.0.0.0

# Sharp's musl runtime dependency.
RUN apk add --no-cache libc6-compat

# Next standalone with outputFileTracingRoot=landing/ emits the
# server tree under standalone/cms/ next to a sibling
# standalone/node_modules/ store. Each package symlink inside
# standalone/cms/node_modules points at `../../node_modules/.bun/…`
# (Bun's hoisted store), which only resolves while cms/ and
# node_modules/ remain siblings. So copy the WHOLE standalone tree
# verbatim and launch cms/server.js from the root — do NOT flatten
# cms/ into /app, or those `../../` symlinks overshoot to
# /node_modules and `require('next')` fails at runtime.
COPY --from=builder /landing/cms/.next/standalone /app
# Next standalone deliberately omits static/ and public/. server.js
# does process.chdir(__dirname), so they must sit under the app
# subdir. The public/ directory MUST exist in the source tree;
# landing/cms/public/robots.txt is the floor.
COPY --from=builder /landing/cms/.next/static /app/cms/.next/static
COPY --from=builder /landing/cms/public /app/cms/public
# Payload runtime deps nft drops from the Alpine standalone build
# (see builder stage), staged with their dependency closures so
# `require('undici'|'ws'|'ajv')` from the admin bundle resolves —
# /app/cms/.next/server/... walks up to /app/cms/node_modules. Merges
# alongside the standalone's own next/react/pg/graphql symlinks.
COPY --from=builder /landing/runtime-deps /app/cms/node_modules

# Content-seed artifact (see builder stage): the bundled seed script +
# the fallback JSONs it reads. The post-deploy Job runs it once:
#   node cms/seed.mjs        (SEED_IF_EMPTY=1 → never clobbers edits)
# SEED_FALLBACK_DIR is baked because the bundle can't resolve its own
# runtime path; the CMS server itself ignores this env.
ENV SEED_FALLBACK_DIR=/app/cms/seed-data
COPY --from=builder /landing/seed.mjs /app/cms/seed.mjs
COPY web/src/data/fallback /app/cms/seed-data

EXPOSE 3000

HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
  CMD wget -q -O /dev/null http://localhost:${PORT}/admin || exit 1

CMD ["node", "cms/server.js"]
