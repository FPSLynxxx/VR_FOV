import assert from 'node:assert/strict';
import { readdir, readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { isWimfovPayload, parseValues, summarize } from '../assets/ts/fov/format.ts';
import { AZIMUTHS } from '../assets/ts/fov/layout.ts';

const values = [50, 48, 56, 47, 51, 52, 53, 49, 40, 41, 42, 43, 44, 45, 46, 39];

test('index order follows the WIMFOV diagram', () => {
  // 0 up, 1 left, 2 down, 3 right; 4 up-left, 5 down-left, 6 down-right, 7 up-right.
  assert.deepEqual(AZIMUTHS.slice(0, 8), [0, 270, 180, 90, 315, 225, 135, 45]);
  // 8 sits between up and up-left, 15 between up-right and up.
  assert.equal(AZIMUTHS[8], 337.5);
  assert.equal(AZIMUTHS[15], 22.5);
});

test('accepts the payload the app writes', () => {
  // Same payload as app/src/fov.rs payload_matches_wimfov_shape.
  const p = { values: values.join(','), model: 'Index', family: 'OpenVR', ipd: 6312, zoom: 1000, eye: 'left', gaze: 'follow' };
  assert.ok(isWimfovPayload(p));
  assert.deepEqual(parseValues(p.values), values);
});

test('rejects incomplete or fractional values', () => {
  assert.throws(() => parseValues(values.slice(1).join(',')));
  assert.throws(() => parseValues(values.map((v) => v + 0.5).join(',')));
  assert.throws(() => parseValues(`,${values.slice(1).join(',')}`));
  assert.equal(isWimfovPayload({ values: `,${values.slice(1).join(',')}`, model: '', family: '', ipd: 0, zoom: 1000, eye: 'both' }), false);
  assert.equal(isWimfovPayload({ values: '1,2,3', model: '', family: '', ipd: 0, zoom: 1000, eye: 'both' }), false);
  assert.equal(isWimfovPayload({ values: values.join(','), model: '', family: '', ipd: 0, zoom: 1000, eye: 'center' }), false);
  assert.equal(isWimfovPayload({ values: values.join(','), model: '', family: '', ipd: 0, zoom: 1000, eye: 'both', gaze: 'peek' }), false);
});

test('payloads from before the gaze field still load', () => {
  assert.ok(isWimfovPayload({ values: values.join(','), model: 'Index', family: 'OpenVR', ipd: 6312, zoom: 1000, eye: 'both' }));
});

test('summary sums opposite directions', () => {
  assert.deepEqual(summarize(values), { horizontal: 48 + 47, vertical: 50 + 56, diagonalDown: 51 + 53, diagonalUp: 49 + 52 });
});

test('sample results files hold valid payloads', async () => {
  const dir = new URL('./fixtures/', import.meta.url);
  const names = (await readdir(dir)).filter((n) => /^VR_FOV_.+\.json$/.test(n));
  assert.equal(names.length, 5);
  for (const name of names) {
    const records = JSON.parse(await readFile(new URL(name, dir), 'utf8'));
    // Every headset has a straight-ahead and an angular session; Index also a fast one.
    const methods = records.map((r: { payloads: { gaze: string; points: number }[] }) => `${r.payloads[0]!.gaze}/${r.payloads[0]!.points}`);
    assert.deepEqual(methods.slice(0, 2), ['fixed/16', 'follow/16']);
    for (const r of records) {
      assert.deepEqual(r.payloads.map((p: { eye: string }) => p.eye), ['left', 'right', 'both']);
      for (const p of r.payloads) assert.ok(isWimfovPayload(p), `${name} ${p.eye}`);
    }
  }
});
