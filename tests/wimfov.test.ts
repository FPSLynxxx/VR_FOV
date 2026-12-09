import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import {
  convertWimfovEntry,
  groupRecordsByHeadset,
  parseWimfovText,
  resultsFileName,
} from '../assets/ts/fov/wimfov.ts';
import { fovPlotSvg } from '../assets/ts/plot.ts';

test('converts imports/wimfov/wimfov_raw.jsonl identically to reference VR_FOV_Index.json', async () => {
  const rawJsonl = await readFile(new URL('../imports/wimfov/wimfov_raw.jsonl', import.meta.url), 'utf8');
  const refIndex = JSON.parse(
    await readFile(new URL('../imports/wimfov/VR_FOV_Index.json', import.meta.url), 'utf8'),
  ) as Array<{
    id: string;
    createdAt: string;
    payloads: unknown[];
    stereoOverlap: { degrees: number; percent: number };
    sphereCoverage: { left: number; right: number; both: number };
  }>;

  const { records, skipped } = parseWimfovText(rawJsonl);
  assert.equal(skipped, 0);
  assert.equal(records.length, 16);

  const grouped = groupRecordsByHeadset(records);
  assert.ok(grouped.has('VR_FOV_Index.json'));
  assert.ok(grouped.has('VR_FOV_Beyond.json'));
  assert.ok(grouped.has('VR_FOV_Pimax_Crystal.json'));

  const indexRecords = grouped.get('VR_FOV_Index.json')!;
  assert.equal(indexRecords.length, refIndex.length);
  for (const ref of refIndex) {
    const match = indexRecords.find((r) => r.id === ref.id);
    assert.ok(match, `missing ${ref.id}`);
    assert.equal(match.createdAt, ref.createdAt);
    assert.deepEqual(match.payloads, ref.payloads);
    assert.deepEqual(match.stereoOverlap, ref.stereoOverlap);
    assert.deepEqual(match.sphereCoverage, ref.sphereCoverage);
  }
});

test('converts single-entry WIMFOV log JSON and rejects malformed input', () => {
  const rec = convertWimfovEntry({
    values: '50,48,56,47,51,52,53,49,40,41,42,43,44,45,46,39',
    model: 'Valve Index',
    family: 'OpenVR',
    ipd: 6300,
    zoom: 1000,
  });
  assert.ok(rec);
  assert.equal(rec.payloads.length, 3);
  assert.equal(resultsFileName(rec.payloads[0]!.model), 'VR_FOV_Valve_Index.json');
  assert.equal(rec.notes, 'Imported from WIMFOV (combined log)');

  assert.equal(convertWimfovEntry({ points: '1,2,3|4,5,6', model: 'Bad' }), null);
  assert.equal(convertWimfovEntry(null), null);
});

test('fovPlotSvg visually differentiates 4, 8, and 16 point calibrations with estimated markers', () => {
  const vals = [50, 48, 56, 47, 51, 52, 53, 49, 40, 41, 42, 43, 44, 45, 46, 39];
  const countMatches = (svg: string, cls: string) => (svg.match(new RegExp(`class="${cls}"`, 'g')) ?? []).length;

  const svg16 = fovPlotSvg(vals, 'both', null, 70, 16);
  assert.equal(countMatches(svg16, 'dot'), 16);
  assert.equal(countMatches(svg16, 'dot-est'), 0);

  const svg8 = fovPlotSvg(vals, 'both', null, 70, 8);
  assert.equal(countMatches(svg8, 'dot'), 8);
  assert.equal(countMatches(svg8, 'dot-est'), 8);

  const svg4 = fovPlotSvg(vals, 'both', null, 70, 4);
  assert.equal(countMatches(svg4, 'dot'), 4);
  assert.equal(countMatches(svg4, 'dot-est'), 12);
});
