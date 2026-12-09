import type { Eye } from './fov/format.ts';
import { AZIMUTHS, azimuthVector } from './fov/layout.ts';

/**
 * SVG plots of measurements as the wearer sees them (up is up, right is right), over
 * typical human vision zones. Combined plots label the full-width total for each axis on
 * the right half; per-eye plots label every point around the full circle; the overlaid plot
 * draws both eyes on one sphere, tinting what each eye sees alone and what both see.
 *
 * The outer ring is fixed in pixels and its angle (`ringMax`) zooms to the data, so the
 * outline fills the plot; everything is clipped to that ring, labels sit outside it.
 */
const SIZE = 640;
const C = SIZE / 2;
/** Pixel radius of the outer ring; the rest of the canvas holds the labels. */
const R = 250;
const LEADER_END = R + 8;
const LABEL_R = R + 22;

/** Grey vision zones, outermost first: radius in degrees, opacity. */
export const ZONES = [
  { name: 'Far-peripheral', opacity: 0.07 },
  { name: 'Mid-peripheral', radius: 60, opacity: 0.08 },
  { name: 'Near-peripheral', radius: 30, opacity: 0.1 },
  { name: 'Parafovea', radius: 4, opacity: 0.2 },
  { name: 'Fovea', radius: 2.5, opacity: 0.35 },
] as const;

/**
 * Typical monocular field of the right eye in degrees: 100 temporal, 60 nasal, 60 up,
 * 75 down, as an ellipse. The left eye is mirrored.
 */
const MONOCULAR = { cx: 20, cy: 7.5, rx: 80, ry: 67.5 };

const n = (v: number): string => (Math.round(v * 10) / 10).toString();

/** Outer ring angle for the given angles: 10° of headroom, whole tens, 50° to 110°. */
export function ringMaxFor(angles: Iterable<number>): number {
  return Math.min(110, Math.max(50, Math.ceil((Math.max(0, ...angles) + 10) / 10) * 10));
}

/** Angle from straight ahead every `stepDegrees` of azimuth, clockwise from straight up. */
export interface MaxOutline {
  stepDegrees: number;
  angles: readonly number[];
}

/** Pixel geometry for one zoom. */
interface Geometry {
  ringMax: number;
  /** Pixels per degree. */
  s: number;
  /** Point at `radiusPx` pixels from the center along `azimuth`. */
  at(azimuth: number, radiusPx: number): [number, number];
  /** Point `deg` degrees from straight ahead along `azimuth`. */
  point(azimuth: number, deg: number): [number, number];
}

function geometry(ringMax: number): Geometry {
  const s = R / ringMax;
  const at = (azimuth: number, radiusPx: number): [number, number] => {
    const v = azimuthVector(azimuth);
    return [C + v.x * radiusPx, C - v.y * radiusPx];
  };
  return { ringMax, s, at, point: (azimuth, deg) => at(azimuth, deg * s) };
}

/**
 * Values keyed and sorted by azimuth, with their plot points; `measured` keeps only the
 * first `count` indices (fast measure interpolates the rest), which get dots and labels.
 */
function outline(g: Geometry, values: readonly number[], count: number) {
  const byAzimuth = new Map(values.map((deg, i) => [AZIMUTHS[i]!, deg]));
  const sorted = [...byAzimuth.entries()].sort((a, b) => a[0] - b[0]);
  const measured = sorted.filter(([az]) => AZIMUTHS.indexOf(az) < count);
  const estimated = sorted.filter(([az]) => AZIMUTHS.indexOf(az) >= count);
  return {
    byAzimuth,
    sorted,
    measured,
    points: sorted.map(([az, deg]) => g.point(az, deg)),
    measuredPoints: measured.map(([az, deg]) => g.point(az, deg)),
    estimatedPoints: estimated.map(([az, deg]) => g.point(az, deg)),
  };
}

/** Opening tags, white panel, and the clipped vision zones. `padX` widens the canvas for wide labels. */
function open(g: Geometry, id: string, eye: Eye, extraDefs = '', padX = 0): string[] {
  const ellipse = (side: 1 | -1): string =>
    `<ellipse cx="${n(C + side * MONOCULAR.cx * g.s)}" cy="${n(C + MONOCULAR.cy * g.s)}" rx="${n(MONOCULAR.rx * g.s)}" ry="${n(MONOCULAR.ry * g.s)}"/>`;
  const farShapes = eye === 'left' ? ellipse(-1) : eye === 'right' ? ellipse(1) : ellipse(-1) + ellipse(1);
  const parts = [
    `<svg viewBox="${-padX} 0 ${SIZE + 2 * padX} ${SIZE}" xmlns="http://www.w3.org/2000/svg" class="fov-plot" role="img">`,
    `<defs><clipPath id="sphere-${id}"><circle cx="${C}" cy="${C}" r="${R}"/></clipPath>${extraDefs}</defs>`,
    `<rect x="${-padX}" width="${SIZE + 2 * padX}" height="${SIZE}" rx="8" fill="#fff"/>`,
    `<g clip-path="url(#sphere-${id})">`,
    // Group opacity so the binocular overlap is not darker than either eye alone.
    `<g fill="#000" opacity="${ZONES[0].opacity}">${farShapes}</g>`,
  ];
  for (const zone of ZONES.slice(1)) {
    if ('radius' in zone) {
      parts.push(`<circle cx="${C}" cy="${C}" r="${n(zone.radius * g.s)}" fill="#000" opacity="${zone.opacity}"/>`);
    }
  }
  return parts;
}

/** 10° rings and the axes, drawn over the measured fill. */
function grid(g: Geometry): string[] {
  const parts: string[] = [];
  for (let deg = 10; deg < g.ringMax; deg += 10) {
    parts.push(`<circle cx="${C}" cy="${C}" r="${n(deg * g.s)}" class="${deg % 30 === 0 ? 'ring-major' : 'ring'}"/>`);
  }
  parts.push(
    `<line x1="${C}" y1="${C - R}" x2="${C}" y2="${C + R}" class="ring"/>`,
    `<line x1="${C - R}" y1="${C}" x2="${C + R}" y2="${C}" class="ring"/>`,
  );
  return parts;
}

function maxPolygon(g: Geometry, max: MaxOutline, cls: string): string {
  const points = max.angles.map((deg, i) => g.point(i * max.stepDegrees, deg));
  return `<polygon points="${points.map(([x, y]) => `${n(x)},${n(y)}`).join(' ')}" class="${cls}"/>`;
}

/** Ends the clipped group, then draws the outer ring and its angle labels. */
function closeSphere(g: Geometry): string[] {
  const parts = ['</g>', `<circle cx="${C}" cy="${C}" r="${R}" class="frame"/>`];
  // Ring angles below the left half of the horizontal axis.
  for (let deg = 30; deg <= g.ringMax; deg += 30) {
    parts.push(`<text x="${n(C - deg * g.s + 4)}" y="${C + 16}" class="ring-label">${deg}°</text>`);
  }
  if (g.ringMax % 30 !== 0) {
    parts.push(`<text x="${C - R + 4}" y="${C + 16}" class="ring-label">${g.ringMax}°</text>`);
  }
  return parts;
}

/** Dashed leader from the outline at `fromDeg` to a label outside the ring; `text` is trusted markup. */
function leaderLabel(g: Geometry, azimuth: number, fromDeg: number, text: string): string {
  const [x1, y1] = g.point(azimuth, fromDeg);
  const [x2, y2] = g.at(azimuth, LEADER_END);
  const [tx, ty] = g.at(azimuth, LABEL_R);
  const sx = azimuthVector(azimuth).x;
  const anchor = Math.abs(sx) < 0.2 ? 'middle' : sx > 0 ? 'start' : 'end';
  return (
    `<line x1="${n(x1)}" y1="${n(y1)}" x2="${n(x2)}" y2="${n(y2)}" class="leader"/>` +
    `<text x="${n(tx)}" y="${n(ty)}" text-anchor="${anchor}" dominant-baseline="middle" class="label">${text}</text>`
  );
}

const dots = (points: [number, number][], cls = 'dot'): string[] =>
  points.map(([x, y]) => `<circle cx="${n(x)}" cy="${n(y)}" r="3.5" class="${cls}"/>`);

/** `measured`: points actually measured (`WimfovPayload.points`); the others are interpolated. */
export function fovPlotSvg(values: readonly number[], eye: Eye, max: MaxOutline | null, ringMax: number, measured: number): string {
  const g = geometry(ringMax);
  const o = outline(g, values, measured);
  const parts = open(g, eye, eye);
  parts.push(`<path d="${smoothPath(o.points)}" class="fov"/>`, ...grid(g));
  if (max) parts.push(maxPolygon(g, max, 'max'));
  parts.push(...closeSphere(g));

  if (eye === 'both') {
    // Point values inside the shape, axis totals outside on the right half.
    for (const [az, deg] of o.measured) {
      const [x, y] = g.at(az, deg * g.s - 18);
      parts.push(`<text x="${n(x)}" y="${n(y)}" text-anchor="middle" dominant-baseline="middle" class="value">${deg}°</text>`);
    }
    for (const [az, deg] of o.measured.filter(([az]) => az < 180)) {
      parts.push(leaderLabel(g, az, deg, `${deg + o.byAzimuth.get(az + 180)!}°`));
    }
  } else {
    for (const [az, deg] of o.measured) parts.push(leaderLabel(g, az, deg, `${deg}°`));
  }

  parts.push(...dots(o.estimatedPoints, 'dot-est'), ...dots(o.measuredPoints), '</svg>');
  return parts.join('');
}

/**
 * Left and right eye on one sphere: each eye's own area tinted in its colour, the area both
 * see (the right outline clipped to the left one) in the FOV green, labels as `left · right`.
 */
export function overlaidPlotSvg(
  left: readonly number[],
  right: readonly number[],
  max: { left: MaxOutline; right: MaxOutline } | null,
  ringMax: number,
  measured: number,
): string {
  const g = geometry(ringMax);
  const l = outline(g, left, measured);
  const r = outline(g, right, measured);
  const leftPath = smoothPath(l.points);
  const rightPath = smoothPath(r.points);
  // Paired labels are about twice as wide as single ones.
  const parts = open(g, 'overlaid', 'both', `<clipPath id="overlaid-left"><path d="${leftPath}"/></clipPath>`, 56);
  parts.push(
    `<path d="${leftPath}" class="fov-left"/>`,
    `<path d="${rightPath}" class="fov-right"/>`,
    `<path d="${rightPath}" clip-path="url(#overlaid-left)" class="fov-shared"/>`,
    ...grid(g),
    `<path d="${leftPath}" class="outline-left"/>`,
    `<path d="${rightPath}" class="outline-right"/>`,
  );
  if (max) parts.push(maxPolygon(g, max.left, 'max-left'), maxPolygon(g, max.right, 'max-right'));
  parts.push(...closeSphere(g));
  for (const [az, degL] of l.measured) {
    const degR = r.byAzimuth.get(az)!;
    const text = `<tspan class="left">${degL}</tspan><tspan class="sep"> · </tspan><tspan class="right">${degR}°</tspan>`;
    parts.push(leaderLabel(g, az, Math.max(degL, degR), text));
  }
  parts.push(
    ...dots(l.estimatedPoints, 'dot-est-left'),
    ...dots(r.estimatedPoints, 'dot-est-right'),
    ...dots(l.measuredPoints, 'dot-left'),
    ...dots(r.measuredPoints, 'dot-right'),
    '</svg>',
  );
  return parts.join('');
}

/** Closed Catmull-Rom spline through the points, as cubic Beziers; passes through every point. */
function smoothPath(points: [number, number][]): string {
  const p = (i: number): [number, number] => points[(i + points.length) % points.length]!;
  let d = `M${n(p(0)[0])},${n(p(0)[1])}`;
  for (let i = 0; i < points.length; i++) {
    const [a, b, c, e] = [p(i - 1), p(i), p(i + 1), p(i + 2)];
    const c1 = [b[0] + (c[0] - a[0]) / 6, b[1] + (c[1] - a[1]) / 6];
    const c2 = [c[0] - (e[0] - b[0]) / 6, c[1] - (e[1] - b[1]) / 6];
    d += ` C${n(c1[0]!)},${n(c1[1]!)} ${n(c2[0]!)},${n(c2[1]!)} ${n(c[0])},${n(c[1])}`;
  }
  return `${d} Z`;
}
