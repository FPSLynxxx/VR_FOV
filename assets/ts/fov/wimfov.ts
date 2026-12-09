import { isWimfovPayload, parseValues, type Eye, type WimfovPayload } from './format.ts';
import { AZIMUTHS, POINT_COUNT } from './layout.ts';

export type PerEye<T> = Record<Eye, T>;

/** One session in a VR FOV results file (`VR_FOV_<model>.json`). */
export interface FovRecord {
  id: string;
  createdAt: string;
  payloads: WimfovPayload[];
  stereoOverlap: { degrees: number; percent: number };
  sphereCoverage: PerEye<number>;
  theoreticalMax?: { stepDegrees: number } & PerEye<number[]>;
  notes: string;
  reportedModel?: string;
  submission: { status: 'local' | 'pending' | 'submitted' | 'failed'; error?: string; remoteId?: string };
}

export interface WimfovConversionResult {
  records: FovRecord[];
  skipped: number;
  warnings: string[];
}

const NOTES_MAX = 100;
const SUBSTEPS = 64;

/** Matches `app/src/store.rs::results_file_name`. */
export function resultsFileName(model: string): string {
  const suffix = model.replace(/[^A-Za-z0-9-]+/g, '_').replace(/^_+|_+$/g, '') || 'Unknown';
  return `VR_FOV_${suffix}.json`;
}

function round1(v: number): number {
  return Math.round(v * 10) / 10;
}

/** Matches `app/src/fov.rs::combine`. */
export function combineEyes(left: readonly number[], right: readonly number[]): number[] {
  return left.map((lv, i) => Math.max(lv, right[i]!));
}

/** Matches `app/src/fov.rs::StereoOverlap::new`. */
export function computeStereoOverlap(left: readonly number[], right: readonly number[]): { degrees: number; percent: number } {
  const degrees = Math.min(left[1]!, right[1]!) + Math.min(left[3]!, right[3]!);
  const total = Math.max(left[1]!, right[1]!) + Math.max(left[3]!, right[3]!);
  const percent = total === 0 ? 0 : round1((degrees * 100) / total);
  return { degrees, percent };
}

/** Matches `app/src/fov.rs::sphere_coverage`. */
export function computeSphereCoverage(values: readonly number[]): number {
  const outline = AZIMUTHS.map((a, i): [number, number] => [a, values[i]!]).sort((a, b) => a[0] - b[0]);
  let solid = 0;
  for (let i = 0; i < outline.length; i++) {
    const [a0, t0] = outline[i]!;
    const [a1, t1] = outline[(i + 1) % outline.length]!;
    const diffDeg = (((a1 - a0) % 360) + 360) % 360;
    const span = ((diffDeg * Math.PI) / 180) / SUBSTEPS;
    for (let k = 0; k < SUBSTEPS; k++) {
      const f = (k + 0.5) / SUBSTEPS;
      const angleRad = ((t0 + (t1 - t0) * f) * Math.PI) / 180;
      solid += (1 - Math.cos(angleRad)) * span;
    }
  }
  return round1((solid / (4 * Math.PI)) * 100);
}

function normalizeTimestamp(raw: unknown): string {
  if (typeof raw !== 'string' || !raw.trim()) {
    return new Date().toISOString().replace(/\.\d{3}Z$/, 'Z');
  }
  const s = raw.trim();
  // WIMFOV DB exports use "YYYY-MM-DD HH:MM:SS" (UTC).
  if (/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/.test(s)) {
    return s.replace(' ', 'T') + 'Z';
  }
  const parsed = Date.parse(s);
  if (!Number.isNaN(parsed)) {
    return new Date(parsed).toISOString().replace(/\.\d{3}Z$/, 'Z');
  }
  return s;
}

function parseIntField(raw: unknown, fallback: number): number {
  if (typeof raw === 'number' && Number.isFinite(raw)) return Math.round(raw);
  if (typeof raw === 'string' && /^-?\d+$/.test(raw.trim())) return Number.parseInt(raw.trim(), 10);
  return fallback;
}

function fallbackId(model: string, createdAt: string, leftStr: string): string {
  // Deterministic FNV-1a 32-bit hash for WIMFOV entries without an explicit `sid`.
  let hash = 0x811c9dc5;
  const input = `${model}|${createdAt}|${leftStr}`;
  for (let i = 0; i < input.length; i++) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return `wimfov-${(hash >>> 0).toString(16).padStart(8, '0')}`;
}

/**
 * Converts a single WIMFOV object into a VR FOV `FovRecord`.
 * Supports:
 * 1. WIMFOV database/JSONL format (`points: "<left>|<right>"`, `created`, `ipd`, `model`, `sid`, `note`)
 * 2. WIMFOV Log File format (`values: "<16 ints>"` or `"<left>|<right>"`, `model`, `family`, `ipd`, `zoom`)
 */
export function convertWimfovEntry(entry: unknown): FovRecord | null {
  if (typeof entry !== 'object' || entry === null) return null;
  const obj = entry as Record<string, unknown>;

  const rawPoints = typeof obj.points === 'string' ? obj.points : typeof obj.values === 'string' ? obj.values : null;
  if (!rawPoints) return null;

  let leftVals: number[];
  let rightVals: number[];
  let singleCombined = false;

  if (rawPoints.includes('|')) {
    const parts = rawPoints.split('|');
    if (parts.length !== 2) return null;
    try {
      leftVals = parseValues(parts[0]!);
      rightVals = parseValues(parts[1]!);
    } catch {
      return null;
    }
  } else {
    // Native WIMFOV log file with a single combined 16-value string.
    try {
      const combined = parseValues(rawPoints);
      leftVals = combined;
      rightVals = combined;
      singleCombined = true;
    } catch {
      return null;
    }
  }

  const bothVals = combineEyes(leftVals, rightVals);
  const model = typeof obj.model === 'string' && obj.model.trim() ? obj.model.trim() : 'Unknown';
  const family = typeof obj.family === 'string' && obj.family.trim() ? obj.family.trim() : 'Unknown';
  const ipd = Math.max(0, parseIntField(obj.ipd, 0));
  const zoom = Math.max(1, parseIntField(obj.zoom, 1000));
  const createdAt = normalizeTimestamp(obj.created ?? obj.createdAt);
  const rawSid = typeof obj.sid === 'string' && obj.sid.trim() ? obj.sid.trim() : null;
  const id = rawSid ? `wimfov-${rawSid}` : fallbackId(model, createdAt, leftVals.join(','));

  const rawNote = typeof obj.note === 'string' ? obj.note : typeof obj.notes === 'string' ? obj.notes : '';
  const defaultNote = singleCombined && !rawNote ? 'Imported from WIMFOV (combined log)' : rawNote;
  const notes = defaultNote.trim().slice(0, NOTES_MAX);

  const makePayload = (vals: readonly number[], eye: Eye): WimfovPayload => ({
    values: vals.join(','),
    model,
    family,
    ipd,
    zoom,
    eye,
    gaze: 'fixed',
    points: POINT_COUNT as 16,
  });

  const payloads = [makePayload(leftVals, 'left'), makePayload(rightVals, 'right'), makePayload(bothVals, 'both')];
  if (!payloads.every(isWimfovPayload)) return null;

  return {
    id,
    createdAt,
    payloads,
    stereoOverlap: computeStereoOverlap(leftVals, rightVals),
    sphereCoverage: {
      left: computeSphereCoverage(leftVals),
      right: computeSphereCoverage(rightVals),
      both: computeSphereCoverage(bothVals),
    },
    notes,
    submission: { status: 'local' },
  };
}

/**
 * Parses a WIMFOV `.jsonl` or `.json` (single object or array) string into VR FOV records.
 */
export function parseWimfovText(text: string): WimfovConversionResult {
  const trimmed = text.trim();
  if (!trimmed) return { records: [], skipped: 0, warnings: [] };

  const rawItems: unknown[] = [];
  const warnings: string[] = [];
  let skipped = 0;

  // Try whole-file JSON first (array or single object), then fall back to JSONL.
  let parsedAsWholeJson = false;
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (Array.isArray(parsed)) {
      rawItems.push(...parsed);
      parsedAsWholeJson = true;
    } else if (typeof parsed === 'object' && parsed !== null) {
      rawItems.push(parsed);
      parsedAsWholeJson = true;
    }
  } catch {
    // Fall through to JSONL parsing.
  }

  if (!parsedAsWholeJson) {
    const lines = trimmed.split(/\r?\n/);
    for (let i = 0; i < lines.length; i++) {
      const line = lines[i]!.trim();
      if (!line) continue;
      try {
        rawItems.push(JSON.parse(line));
      } catch {
        skipped++;
        warnings.push(`line ${i + 1}: invalid JSON`);
      }
    }
  }

  const records: FovRecord[] = [];
  for (const item of rawItems) {
    const rec = convertWimfovEntry(item);
    if (rec) records.push(rec);
    else skipped++;
  }

  return { records, skipped, warnings };
}

/** Groups records by their canonical `VR_FOV_<model>.json` filename. */
export function groupRecordsByHeadset(records: readonly FovRecord[]): Map<string, FovRecord[]> {
  const grouped = new Map<string, FovRecord[]>();
  for (const r of records) {
    const model = r.payloads.find((p) => p.eye === 'both')?.model ?? r.payloads[0]?.model ?? 'Unknown';
    const file = resultsFileName(model);
    const list = grouped.get(file) ?? [];
    list.push(r);
    grouped.set(file, list);
  }
  return grouped;
}
