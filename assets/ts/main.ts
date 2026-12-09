import { EYES, GAZES, isWimfovPayload, parseValues, summarize, type Eye, type Gaze, type WimfovPayload } from './fov/format.ts';
import { fovPlotSvg, overlaidPlotSvg, ringMaxFor, ZONES, type MaxOutline } from './plot.ts';

type PerEye<T> = Record<Eye, T>;

/** One entry of an app results file (`VR_FOV_<model>.json`): one session, per eye then combined. */
interface FovRecord {
  id: string;
  createdAt: string;
  payloads: WimfovPayload[];
  /** Horizontal span seen by both eyes, from the per-eye center horizontal values. */
  stereoOverlap: { degrees: number; percent: number };
  /** Percent of the full sphere inside each measured outline. */
  sphereCoverage: PerEye<number>;
  /**
   * Render frustum reach per azimuth (every `stepDegrees`, clockwise from up) from the
   * headset's SteamVR configuration; absent for sessions imported from WIMFOV.
   */
  theoreticalMax?: { stepDegrees: number } & PerEye<number[]>;
  /** Up to `NOTES_MAX` characters, edited here and saved back to the results file. */
  notes: string;
  /** SteamVR's model once the payloads' `model` was renamed here; absent otherwise. */
  reportedModel?: string;
  /** `pending` only appears in files from before submission became manual; it means `local`. */
  submission: { status: 'local' | 'pending' | 'submitted' | 'failed'; error?: string };
}

/** A session as loaded: its file and the file's original entry, kept so edits save losslessly. */
interface LoadedRecord extends FovRecord {
  file: string;
  entry: object;
}

const NOTES_MAX = 100;

type ViewMode = 'combined' | 'per-eye' | 'overlaid';
const VIEW_MODES: readonly ViewMode[] = ['combined', 'per-eye', 'overlaid'];

function el<T extends HTMLElement>(id: string): T {
  const node = document.getElementById(id);
  if (!node) throw new Error(`Missing #${id}`);
  return node as T;
}

const fileInput = el<HTMLInputElement>('results-file');
const loadStatus = el('load-status');
const resultView = el('result-view');
const viewToggle = el<HTMLFieldSetElement>('view-toggle');
const gazeToggle = el<HTMLFieldSetElement>('gaze-toggle');
const showMax = el<HTMLInputElement>('show-max');
const chart = el('chart');
const plots = el('plots');
const legend = el('legend');
const chartInfo = el('chart-info');
const payloadPre = el('payload');
const notesInput = el<HTMLTextAreaElement>('notes');
const notesCount = el('notes-count');
const modelInput = el<HTMLInputElement>('model');
const modelReported = el('model-reported');
const fileSave = el<HTMLButtonElement>('file-save');
const historyTable = el<HTMLTableElement>('history');
const historyBody = el<HTMLTableSectionElement>('history-body');

const STATUS_TEXT: Record<FovRecord['submission']['status'], string> = {
  local: 'Local only',
  pending: 'Local only',
  submitted: 'Submitted',
  failed: 'Failed',
};
const EYE_TITLE: Record<Eye, string> = { left: 'Left eye', right: 'Right eye', both: 'Both eyes' };
const GAZE_TITLE: Record<Gaze, string> = { fixed: 'Straight ahead', follow: 'Angular (gaze)' };

let records: LoadedRecord[] = [];
/** Loaded files by name, with their parsed entries in file order. */
const loadedFiles = new Map<string, unknown[]>();
/** Files whose notes changed since loading or the last save. */
const unsaved = new Set<string>();
let selectedId: string | null = null;
let mode: ViewMode = 'combined';
/** Method shown: the history and chart only list sessions measured this way. */
let gaze: Gaze = 'fixed';

const gazeOf = (r: FovRecord): Gaze => payloadFor(r, 'both').gaze ?? 'fixed';

/** Sessions measured with the selected method, newest first. */
const shownRecords = (): LoadedRecord[] => records.filter((r) => gazeOf(r) === gaze);

/**
 * The session in `list` from the same file and headset closest in time to `from`: the other
 * half of a straight-ahead + angular run.
 */
function counterpart(from: LoadedRecord, list: readonly LoadedRecord[]): LoadedRecord | undefined {
  const t = Date.parse(from.createdAt);
  const model = payloadFor(from, 'both').model;
  let best: LoadedRecord | undefined;
  for (const r of list) {
    if (r.file !== from.file || payloadFor(r, 'both').model !== model) continue;
    if (!best || Math.abs(Date.parse(r.createdAt) - t) < Math.abs(Date.parse(best.createdAt) - t)) best = r;
  }
  return best;
}

const isNumber = (v: unknown): v is number => typeof v === 'number' && Number.isFinite(v);
const isNumberArray = (v: unknown): boolean => Array.isArray(v) && v.length > 0 && v.every(isNumber);

/** Whether `x` has a `left`, `right` and `both` value passing `check`. */
function hasEyes(x: unknown, check: (v: unknown) => boolean): boolean {
  return typeof x === 'object' && x !== null && EYES.every((eye) => check(Reflect.get(x, eye)));
}

function isFovRecord(x: unknown): x is FovRecord {
  if (
    typeof x !== 'object' ||
    x === null ||
    !('id' in x && typeof x.id === 'string') ||
    !('createdAt' in x && typeof x.createdAt === 'string') ||
    !('submission' in x && typeof x.submission === 'object' && x.submission !== null) ||
    !('payloads' in x && Array.isArray(x.payloads) && x.payloads.every(isWimfovPayload)) ||
    !(
      'stereoOverlap' in x &&
      typeof x.stereoOverlap === 'object' &&
      x.stereoOverlap !== null &&
      'degrees' in x.stereoOverlap &&
      typeof x.stereoOverlap.degrees === 'number' &&
      'percent' in x.stereoOverlap &&
      typeof x.stereoOverlap.percent === 'number'
    ) ||
    !('sphereCoverage' in x && hasEyes(x.sphereCoverage, isNumber)) ||
    ('theoreticalMax' in x &&
      !(
        hasEyes(x.theoreticalMax, isNumberArray) &&
        typeof x.theoreticalMax === 'object' &&
        x.theoreticalMax !== null &&
        'stepDegrees' in x.theoreticalMax &&
        isNumber(x.theoreticalMax.stepDegrees) &&
        x.theoreticalMax.stepDegrees > 0
      ))
  ) {
    return false;
  }
  const eyes = new Set(x.payloads.map((p: WimfovPayload) => p.eye));
  return eyes.has('left') && eyes.has('right') && eyes.has('both');
}

function payloadFor(record: FovRecord, eye: Eye): WimfovPayload {
  return record.payloads.find((p) => p.eye === eye)!;
}

/** Plots for the current view; plots shown together share one zoom so they compare directly. */
function figures(record: FovRecord): HTMLElement[] {
  const eyes: readonly Eye[] = mode === 'combined' ? ['both'] : ['left', 'right'];
  const values = eyes.map((eye) => parseValues(payloadFor(record, eye).values));
  const tmax = record.theoreticalMax;
  const outlines = tmax ? eyes.map((eye): MaxOutline => ({ stepDegrees: tmax.stepDegrees, angles: tmax[eye] })) : null;
  const shown = showMax.checked ? outlines : null;
  const ringMax = ringMaxFor([...values.flat(), ...(shown ?? []).flatMap((o) => o.angles)]);
  const measured = payloadFor(record, 'both').points ?? 16;
  if (mode === 'overlaid') {
    const [left, right] = [values[0]!, values[1]!];
    const both = shown ? { left: shown[0]!, right: shown[1]! } : null;
    return [figure(overlaidPlotSvg(left, right, both, ringMax, measured), 'Left and right eye')];
  }
  return eyes.map((eye, i) => figure(fovPlotSvg(values[i]!, eye, shown?.[i] ?? null, ringMax, measured), EYE_TITLE[eye]));
}

/** Method, plus "fast" when only the cardinals and diagonals were measured. */
function methodText(record: FovRecord): string {
  const both = payloadFor(record, 'both');
  const fast = both.points !== undefined && both.points < 16 ? `, fast (${both.points} points)` : '';
  return GAZE_TITLE[both.gaze ?? 'fixed'] + fast;
}

/** `svg` is markup built only from numbers and fixed strings. */
function figure(svg: string, title: string): HTMLElement {
  const fig = document.createElement('figure');
  fig.innerHTML = svg;
  const caption = document.createElement('figcaption');
  caption.textContent = title;
  fig.append(caption);
  return fig;
}

function overlapText(record: FovRecord): string {
  return `${record.stereoOverlap.degrees}° (${record.stereoOverlap.percent.toFixed(1)}%)`;
}

/** Theoretical max horizontal and vertical width from the stored outline, if recorded. */
function maxText(record: FovRecord): string {
  if (!record.theoreticalMax) return 'not recorded';
  const { stepDegrees, both } = record.theoreticalMax;
  const at = (azimuth: number): number => both[Math.round(azimuth / stepDegrees) % both.length]!;
  return `H ${(at(90) + at(270)).toFixed(1)}° V ${(at(0) + at(180)).toFixed(1)}° (render frustum)`;
}

function renderLegend(): void {
  const item = (swatch: string, text: string): HTMLElement => {
    const li = document.createElement('li');
    li.innerHTML = swatch;
    li.append(text);
    return li;
  };
  // Zones are drawn nested, so each one appears as all outer layers stacked.
  let clear = 1;
  const zoneItems = ZONES.map((z) => {
    clear *= 1 - z.opacity;
    return item(`<span class="swatch" style="opacity:${(1 - clear).toFixed(2)}"></span>`, z.name);
  });
  const measured =
    mode === 'overlaid'
      ? [
          item('<span class="swatch left"></span>', 'Left eye only'),
          item('<span class="swatch right"></span>', 'Right eye only'),
          item('<span class="swatch fov"></span>', 'Seen by both'),
          item('<span class="line max-left"></span><span class="line max-right"></span>', 'Theoretical max (left, right)'),
        ]
      : [item('<span class="swatch fov"></span>', 'Measured FOV'), item('<span class="line max"></span>', 'Theoretical max')];
  legend.replaceChildren(
    ...measured,
    ...zoneItems,
    item('<span class="line"></span>', '10°'),
    item('<span class="line major"></span>', '30°'),
  );
}

function fillList(list: HTMLElement, rows: [string, string][]): void {
  list.replaceChildren(
    ...rows.map(([k, v]) => {
      const row = document.createElement('div');
      const dt = document.createElement('dt');
      dt.textContent = k;
      const dd = document.createElement('dd');
      dd.textContent = v;
      row.append(dt, dd);
      return row;
    }),
  );
}

function render(): void {
  const selected = shownRecords().find((r) => r.id === selectedId);
  for (const input of gazeToggle.querySelectorAll<HTMLInputElement>('input[name="gaze"]')) {
    input.checked = input.value === gaze;
    input.disabled = !records.some((r) => gazeOf(r) === input.value);
  }
  // Edit fields are only rewritten on selection, so typing never loses the caret.
  if (selected && notesInput.dataset.record !== selected.id) {
    notesInput.dataset.record = selected.id;
    notesInput.value = selected.notes;
    modelInput.value = payloadFor(selected, 'both').model;
  }
  renderEditState(selected);
  resultView.hidden = !selected;
  historyTable.hidden = records.length === 0;
  if (selected) {
    chart.classList.toggle('per-eye', mode === 'per-eye');
    showMax.disabled = !selected.theoreticalMax;
    plots.replaceChildren(...figures(selected));
    renderLegend();
    const both = payloadFor(selected, 'both');
    fillList(chartInfo, [
      ['Model', both.model || 'unknown'],
      ['IPD', both.ipd ? `${(both.ipd / 100).toFixed(1)} mm` : 'unknown'],
      ['Date', new Date(selected.createdAt).toLocaleString()],
      ['Method', methodText(selected)],
      ['Stereo overlap', overlapText(selected)],
      ...(['both', 'left', 'right'] as const).map((eye): [string, string] => {
        const s = summarize(parseValues(payloadFor(selected, eye).values));
        return [EYE_TITLE[eye], `H ${s.horizontal}° V ${s.vertical}°, ${selected.sphereCoverage[eye].toFixed(1)}% of sphere`];
      }),
      ['Theoretical max', maxText(selected)],
    ]);
    payloadPre.textContent = JSON.stringify(selected.payloads, null, 2);
  }

  historyBody.replaceChildren(
    ...shownRecords().map((r) => {
      const both = payloadFor(r, 'both');
      const s = summarize(parseValues(both.values));
      const row = document.createElement('tr');
      row.classList.toggle('selected', r.id === selectedId);
      const cells = [
        new Date(r.createdAt).toLocaleString(),
        both.model || '—',
        methodText(r),
        `${s.horizontal}°`,
        `${s.vertical}°`,
        overlapText(r),
        `${r.sphereCoverage.both.toFixed(1)}%`,
        (STATUS_TEXT[r.submission.status] ?? r.submission.status) + (r.submission.error ? ` (${r.submission.error})` : ''),
      ];
      for (const text of cells) row.insertCell().textContent = text;
      row.addEventListener('click', () => {
        selectedId = r.id;
        render();
      });
      return row;
    }),
  );
}

function downloadName(record: LoadedRecord): string {
  const model = payloadFor(record, 'both').model;
  const suffix = model.replace(/[^A-Za-z0-9-]+/g, '_').replace(/^_+|_+$/g, '') || 'Unknown';
  return `VR_FOV_${suffix}.json`;
}

function renderEditState(selected: LoadedRecord | undefined): void {
  notesCount.textContent = `${notesInput.value.length}/${NOTES_MAX}`;
  modelReported.textContent = selected?.reportedModel ? `SteamVR: ${selected.reportedModel}` : '';
  fileSave.hidden = !selected || !unsaved.has(selected.file);
  if (selected) fileSave.textContent = `Save ${downloadName(selected)}`;
}

notesInput.addEventListener('input', () => {
  const selected = records.find((r) => r.id === selectedId);
  if (!selected) return;
  const notes = notesInput.value.slice(0, NOTES_MAX);
  selected.notes = notes;
  Reflect.set(selected.entry, 'notes', notes);
  unsaved.add(selected.file);
  renderEditState(selected);
});

/**
 * Renames the headset in every session of the selected one's file that has its name: each
 * payload's `model`, keeping SteamVR's name in `reportedModel` (dropped again when the name
 * goes back to it). The app gives later sessions of that headset the new name too.
 */
modelInput.addEventListener('input', () => {
  const selected = records.find((r) => r.id === selectedId);
  const name = modelInput.value.trim();
  if (!selected || !name) return;
  const current = payloadFor(selected, 'both').model;
  for (const r of records) {
    if (r.file !== selected.file || payloadFor(r, 'both').model !== current) continue;
    const reported = r.reportedModel ?? current;
    // Payload objects are shared with the file's entry, so this edits both.
    for (const p of r.payloads) p.model = name;
    r.reportedModel = name === reported ? undefined : reported;
    if (r.reportedModel === undefined) Reflect.deleteProperty(r.entry, 'reportedModel');
    else Reflect.set(r.entry, 'reportedModel', reported);
  }
  unsaved.add(selected.file);
  render();
});

fileSave.addEventListener('click', () => {
  const selected = records.find((r) => r.id === selectedId);
  const data = selected && loadedFiles.get(selected.file);
  if (!selected || !data) return;
  // The download follows the edited model; the loaded file remains an independent source.
  const url = URL.createObjectURL(new Blob([`${JSON.stringify(data, null, 2)}\n`], { type: 'application/json' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = downloadName(selected);
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  unsaved.delete(selected.file);
  renderEditState(selected);
});

viewToggle.addEventListener('change', ({ target }) => {
  if (target instanceof HTMLInputElement && target.name === 'view') {
    mode = VIEW_MODES.find((m) => m === target.value) ?? 'combined';
  }
  render();
});

gazeToggle.addEventListener('change', ({ target }) => {
  if (!(target instanceof HTMLInputElement) || target.name !== 'gaze') return;
  const current = records.find((r) => r.id === selectedId);
  gaze = GAZES.find((g) => g === target.value) ?? 'fixed';
  const list = shownRecords();
  selectedId = (current && counterpart(current, list)?.id) ?? list[0]?.id ?? null;
  render();
});

fileInput.addEventListener('change', async () => {
  const files = [...(fileInput.files ?? [])];
  if (files.length === 0) return;
  const loaded: LoadedRecord[] = [];
  const problems: string[] = [];
  loadedFiles.clear();
  unsaved.clear();
  delete notesInput.dataset.record;
  for (const file of files) {
    try {
      const data: unknown = JSON.parse(await file.text());
      if (!Array.isArray(data)) throw new Error('expected a JSON array of results');
      loadedFiles.set(file.name, data);
      let valid = 0;
      for (const [entryIndex, entry] of data.entries()) {
        if (!isFovRecord(entry)) continue;
        valid++;
        // Include entry index so legacy files with duplicate record IDs never collide.
        const notes = typeof entry.notes === 'string' ? entry.notes.slice(0, NOTES_MAX) : '';
        const reportedModel = typeof entry.reportedModel === 'string' ? entry.reportedModel : undefined;
        loaded.push({ ...entry, id: `${file.name}#${entryIndex}#${entry.id}`, notes, reportedModel, file: file.name, entry });
      }
      if (valid < data.length) problems.push(`${file.name}: ${data.length - valid} invalid skipped`);
    } catch (err) {
      problems.push(`${file.name}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  records = loaded.sort((a, b) => b.createdAt.localeCompare(a.createdAt));
  gaze = records[0] ? gazeOf(records[0]) : 'fixed';
  selectedId = records[0]?.id ?? null;
  loadStatus.textContent =
    `${records.length} session${records.length === 1 ? '' : 's'} from ${files.length} file${files.length === 1 ? '' : 's'}.` +
    (problems.length ? ` ${problems.join('; ')}.` : '');
  render();
});

render();
