/**
 * Measurement point layout, identical to WIMFOV's value order.
 *
 * ```
 *            0
 *     8      |      15
 *   4        |        7
 *  9         |         14
 * 1 -------- + -------- 3
 * 10         |         13
 *   5        |        6
 *    11      |      12
 *            2
 * ```
 * Indices 0-3 are cardinals, 4-7 diagonals, 8-15 the points in between.
 */
export const POINT_COUNT = 16;

/** Direction of each value index in degrees, clockwise from straight up (0 = up, 90 = right). */
export const AZIMUTHS: readonly number[] = [
  0, 270, 180, 90,
  315, 225, 135, 45,
  337.5, 292.5, 247.5, 202.5, 157.5, 112.5, 67.5, 22.5,
];

/** Unit direction on the image plane for an azimuth: x right, y up. */
export function azimuthVector(azimuthDeg: number): { x: number; y: number } {
  const a = (azimuthDeg * Math.PI) / 180;
  return { x: Math.sin(a), y: Math.cos(a) };
}
