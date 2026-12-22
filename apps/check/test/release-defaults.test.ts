// The release values the page judges by (src/core/release.ts) equal
// release/defaults.toml, as the Rust crates' tests hold theirs (that file's
// header). The values stay in code; this test fails if the two differ.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { chainByKey } from '../src/core/chains.ts';
import { releaseFor } from '../src/core/release.ts';

const DEFAULTS = new URL('../../../release/defaults.toml', import.meta.url);

/**
 * The value of `key` in table `[table]` of a TOML file of plain
 * `key = value` lines: an integer, or a one-line array of integers.
 * Throws if the table or key is missing, so a renamed key fails the test.
 */
function tomlValue(text: string, table: string, key: string): number | number[] {
  let current = '';
  for (const raw of text.split('\n')) {
    const line = raw.replace(/#.*$/, '').trim();
    if (line === '') continue;
    const t = /^\[([A-Za-z0-9_.-]+)\]$/.exec(line);
    if (t) {
      current = t[1]!;
      continue;
    }
    if (current !== table) continue;
    const kv = /^([A-Za-z0-9_-]+)\s*=\s*(.+)$/.exec(line);
    if (!kv || kv[1] !== key) continue;
    const v = kv[2]!.trim();
    if (/^[0-9][0-9_]*$/.test(v)) return Number(v.replaceAll('_', ''));
    const arr = /^\[([0-9_,\s]*)\]$/.exec(v);
    if (arr) {
      return arr[1]!
        .split(',')
        .map((s) => s.trim())
        .filter((s) => s !== '')
        .map((s) => Number(s.replaceAll('_', '')));
    }
    throw new Error(`[${table}] ${key}: not an integer or a one-line integer array: ${v}`);
  }
  throw new Error(`release/defaults.toml has no [${table}] ${key}`);
}

const num = (v: number | number[]): number => {
  assert.equal(typeof v, 'number', 'an integer');
  return v as number;
};

test('the Sepolia preview release equals release/defaults.toml', () => {
  const text = readFileSync(DEFAULTS, 'utf8');
  const lookup = releaseFor(chainByKey('sepolia')!);
  assert.ok(lookup.ok, 'Sepolia has a release');
  const r = lookup.release;
  assert.equal(r.minDonationBps, num(tomlValue(text, 'donation', 'min_bps')), '[donation] min_bps');
  assert.equal(r.confirmWindow, num(tomlValue(text, 'terms', 'confirm_window_secs')), '[terms] confirm_window_secs');
  const levels = tomlValue(text, 'terms', 'refund_levels_percent');
  assert.ok(Array.isArray(levels) && levels.length > 0, '[terms] refund_levels_percent is a list');
  assert.equal(r.lastRungBuyerBps, levels.at(-1)! * 100, 'the last of [terms] refund_levels_percent, in basis points');
});

test('a missing or malformed key fails instead of passing', () => {
  const text = '[donation]\nmin_bps = 300 # G2\n\n[terms]\nrefund_levels_percent = [0, 50, 100]\nodd = "x"\n';
  assert.equal(tomlValue(text, 'donation', 'min_bps'), 300);
  assert.deepEqual(tomlValue(text, 'terms', 'refund_levels_percent'), [0, 50, 100]);
  assert.throws(() => tomlValue(text, 'terms', 'confirm_window_secs'), /no \[terms\] confirm_window_secs/);
  assert.throws(() => tomlValue(text, 'trial', 'min_bps'), /no \[trial\] min_bps/);
  assert.throws(() => tomlValue(text, 'terms', 'odd'), /not an integer/);
});
