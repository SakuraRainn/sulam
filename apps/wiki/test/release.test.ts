// The release the install guide installs is written once, in
// src/lib/release.ts (docs/design/release.md, "Release workflow", step 7).

import assert from 'node:assert/strict';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

import { RELEASE, releaseUrl } from '../src/lib/release.ts';

const src = fileURLToPath(new URL('../src', import.meta.url));

function files(dir: string): string[] {
  const found: string[] = [];
  for (const f of readdirSync(dir)) {
    const p = join(dir, f);
    if (statSync(p).isDirectory()) found.push(...files(p));
    else found.push(p);
  }
  return found;
}

test('the release names a version, its tag and 64-hex hashes', () => {
  assert.match(RELEASE.version, /^\d+\.\d+\.\d+$/);
  assert.equal(RELEASE.tag, `v${RELEASE.version}`);
  assert.equal(RELEASE.download, `https://github.com/SakuraRainn/sulam/releases/download/${RELEASE.tag}`);
  for (const [arch, i] of Object.entries(RELEASE.installers)) {
    assert.equal(i.name, `sulam-${RELEASE.version}-linux-${arch}`);
    assert.ok(i.name.startsWith(RELEASE.installerPattern));
    assert.match(i.sha256, /^[0-9a-f]{64}$/, `${arch}: not a SHA-256`);
  }
  assert.equal(releaseUrl('SHA256SUMS'), `${RELEASE.download}/SHA256SUMS`);
});

test('the next release is not the current one: at a version bump, the main page notice is read again', () => {
  assert.match(RELEASE.next, /^\d+\.\d+\.\d+$/);
  assert.notEqual(RELEASE.next, RELEASE.version);
});

test('no page writes a release version or download URL by hand', () => {
  const version = new RegExp(`(?<![0-9.])v?${RELEASE.version.replaceAll('.', '\\.')}(?![0-9])`);
  for (const f of files(src)) {
    if (f.endsWith(join('lib', 'release.ts'))) continue;
    const text = readFileSync(f, 'utf8');
    const name = relative(src, f);
    assert.doesNotMatch(text, /releases\/download\/v/, `${name}: a release URL written by hand`);
    assert.doesNotMatch(text, version, `${name}: the release version written by hand`);
  }
});
