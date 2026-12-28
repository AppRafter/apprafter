// SPDX-FileCopyrightText: 2026 AppRafter contributors
// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//
// Stages dereferenced runtime dependencies (and their transitive closures)
// from Bun's symlinked store into `/landing/runtime-deps` for the Alpine
// standalone CMS image. Invoked from `landing/cms/Dockerfile` builder stage.

import fs from 'node:fs';
import path from 'node:path';

const roots = process.argv.slice(2);
if (roots.length === 0) {
  console.error('FATAL: usage: stage-runtime-deps.mjs <pkg> [<pkg> ...]');
  process.exit(1);
}

const out = '/landing/runtime-deps';
const bunStore = '/landing/node_modules/.bun';
fs.mkdirSync(out, { recursive: true });

const seen = new Set();
const q = [];

function enqueue(nmDir) {
  if (fs.existsSync(nmDir)) q.push(nmDir);
}

function stagePkg(entryPath, pkgName) {
  if (seen.has(pkgName)) return;
  let real;
  try {
    real = fs.realpathSync(entryPath);
  } catch {
    return;
  }
  if (!fs.statSync(real).isDirectory()) return;
  seen.add(pkgName);
  const dest = path.join(out, pkgName);
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  fs.cpSync(real, dest, { recursive: true, dereference: true });
  const marker = '/node_modules/';
  const idx = real.lastIndexOf(marker);
  if (idx !== -1) enqueue(real.slice(0, idx) + marker);
}

function scan(nmDir) {
  for (const ent of fs.readdirSync(nmDir)) {
    if (ent === '.bin' || ent === '.bun' || ent === '@types') continue;
    const p = path.join(nmDir, ent);
    if (ent.startsWith('@')) {
      try {
        if (!fs.statSync(p).isDirectory()) continue;
      } catch {
        continue;
      }
      for (const sub of fs.readdirSync(p)) {
        stagePkg(path.join(p, sub), `${ent}/${sub}`);
      }
    } else {
      stagePkg(p, ent);
    }
  }
}

for (const r of roots) {
  const cmsPath = path.join('/landing/cms/node_modules', r);
  if (fs.existsSync(cmsPath)) {
    stagePkg(cmsPath, r);
    continue;
  }
  const matches = fs.readdirSync(bunStore).filter((d) => d.startsWith(`${r}@`));
  for (const m of matches) {
    enqueue(path.join(bunStore, m, 'node_modules'));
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
