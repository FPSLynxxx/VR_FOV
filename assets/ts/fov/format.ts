import { POINT_COUNT } from './layout.ts';

export type Eye = 'left' | 'right' | 'both';

export const EYES: readonly Eye[] = ['left', 'right', 'both'];

/** Where the eye looked: `fixed` at the center (normal FOV), `follow` at the indicator (angular FOV). */
export type Gaze = 'fixed' | 'follow';

export const GAZES: readonly Gaze[] = ['fixed', 'follow'];

/**
 * Result payload in the WIMFOV format (https://boll.itch.io/wimfov, "Log File") plus
 * `eye`, `gaze` and `points`, as the app (`app/src/fov.rs`) writes and submits it.
 */
export interface WimfovPayload {
  /** Comma-separated whole-degree angles, ordered per `AZIMUTHS`. */
  values: string;
  /** Headset model. */
  model: string;
  /** Headset platform. */
  family: string;
  /** Distance between the eye positions in units of 10 micrometers (63 mm = 6300). */
  ipd: number;
  /** FoV zoom factor x1000. */
  zoom: number;
  /** Which eyes saw the indicator. */
  eye: Eye;
  /** Measuring method; absent in files from before it existed, which were `fixed`. */
  gaze?: Gaze;
  /**
   * Points measured, always the first indices: 16, or with fast measure 8 (cardinals and
   * diagonals) or 4 (cardinals); the rest are estimated from their neighbours. Absent in
   * files from before it existed, which measured 16.
   */
  points?: 4 | 8 | 16;
}

export const MIN_ANGLE = 0;
export const MAX_ANGLE = 180;

function assertValues(values: readonly number[]): void {
  if (values.length !== POINT_COUNT) {
    throw new Error(`Expected ${POINT_COUNT} values, got ${values.length}`);
  }
  for (const v of values) {
    if (!Number.isInteger(v) || v < MIN_ANGLE || v > MAX_ANGLE) {
      throw new Error(`Invalid angle ${v}: expected whole degrees in [${MIN_ANGLE}, ${MAX_ANGLE}]`);
    }
  }
}

export function parseValues(values: string): number[] {
  const parsed = values.split(',').map((s) => {
    const trimmed = s.trim();
    return trimmed === '' ? Number.NaN : Number(trimmed);
  });
  assertValues(parsed);
  return parsed;
}

export function isWimfovPayload(x: unknown): x is WimfovPayload {
  if (typeof x !== 'object' || x === null) return false;
  const p = x as Record<string, unknown>;
  if (
    typeof p.values !== 'string' ||
    typeof p.model !== 'string' ||
    typeof p.family !== 'string' ||
    !Number.isInteger(p.ipd) ||
    !Number.isInteger(p.zoom) ||
    !EYES.includes(p.eye as Eye) ||
    !(p.gaze === undefined || GAZES.includes(p.gaze as Gaze)) ||
    !(p.points === undefined || p.points === 4 || p.points === 8 || p.points === 16)
  ) {
    return false;
  }
  try {
    parseValues(p.values);
    return true;
  } catch {
    return false;
  }
}

export interface FovSummary {
  /** Left (1) + right (3). */
  horizontal: number;
  /** Up (0) + down (2). */
  vertical: number;
  /** Up-left (4) + down-right (6). */
  diagonalDown: number;
  /** Up-right (7) + down-left (5). */
  diagonalUp: number;
}

export function summarize(values: readonly number[]): FovSummary {
  assertValues(values);
  const v = values as number[];
  return {
    horizontal: v[1]! + v[3]!,
    vertical: v[0]! + v[2]!,
    diagonalDown: v[4]! + v[6]!,
    diagonalUp: v[7]! + v[5]!,
  };
}
