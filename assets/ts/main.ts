import { EYES, GAZES, isWimfovPayload, parseValues, summarize, type Eye, type Gaze, type WimfovPayload } from './fov/format.ts';
import { parseWimfovText, resultsFileName, type FovRecord } from './fov/wimfov.ts';
import { fovPlotSvg, overlaidPlotSvg, ringMaxFor, ZONES, type MaxOutline } from './plot.ts';

/** A session as loaded: its source file and original entry, kept so edits save losslessly. */
interface LoadedRecord extends FovRecord {
  file: string;
  entry: Record<string, unknown>;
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
const headsetToggle = el<HTMLFieldSetElement>('headset-toggle');
const headsetFilter = el<HTMLSelectElement>('headset-filter');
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
/** Target headset filenames (`VR_FOV_<model>.json`) that have edits or converted WIMFOV records ready to export. */
const unsavedModels = new Set<string>();
let selectedId: string | null = null;
let selectedModelFilter = '';
let mode: ViewMode = 'combined';
/** Method shown: the history and chart only list sessions measured this way. */
let gaze: Gaze = 'fixed';

const modelOf = (r: FovRecord): string => payloadFor(r, 'both').model || 'Unknown';
const gazeOf = (r: FovRecord): Gaze => payloadFor(r, 'both').gaze ?? 'fixed';
const pointsOf = (r: FovRecord): 4 | 8 | 16 => payloadFor(r, 'both').points ?? 16;

/** Sessions matching the selected headset filter (if any) and method, newest first. */
const shownRecords = (): LoadedRecord[] =>
  records.filter((r) => gazeOf(r) === gaze && (!selectedModelFilter || modelOf(r) === selectedModelFilter));

/**
 * The session in `list` from the same headset closest in time to `from`: the other
 * half of a straight-ahead + angular run.
 */
function counterpart(from: LoadedRecord, list: readonly LoadedRecord[]): LoadedRecord | undefined {
  const t = Date.parse(from.createdAt);
  const model = modelOf(from);
  let best: LoadedRecord | undefined;
  for (const r of list) {
    if (modelOf(r) !== model) continue;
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

function calibrationBadge(points: 4 | 8 | 16): HTMLElement {
  const span = document.createElement('span');
  span.className = `cal-badge cal-${points}`;
  span.textContent = points === 16 ? '16pt · Full' : points === 8 ? '8pt · Standard' : '4pt · Quick';
  span.title =
    points === 16
      ? 'All 16 directions measured'
      : points === 8
        ? '8 directions measured (cardinals + diagonals), 8 estimated'
        : '4 directions measured (cardinals only), 12 estimated';
  return span;
}

function calibrationSummary(points: 4 | 8 | 16): string {
  if (points === 16) return '16 points (Full — all directions measured)';
  if (points === 8) return '8 points (Standard — cardinals + diagonals; 8 estimated)';
  return '4 points (Quick — cardinals only; 12 estimated)';
}

/** Plots for the current view; plots shown together share one zoom so they compare directly. */
function figures(record: FovRecord): HTMLElement[] {
  const eyes: readonly Eye[] = mode === 'combined' ? ['both'] : ['left', 'right'];
  const values = eyes.map((eye) => parseValues(payloadFor(record, eye).values));
  const tmax = record.theoreticalMax;
  const outlines = tmax ? eyes.map((eye): MaxOutline => ({ stepDegrees: tmax.stepDegrees, angles: tmax[eye] })) : null;
  const shown = showMax.checked ? outlines : null;
  const ringMax = ringMaxFor([...values.flat(), ...(shown ?? []).flatMap((o) => o.angles)]);
  const measured = pointsOf(record);
  if (mode === 'overlaid') {
    const [left, right] = [values[0]!, values[1]!];
    const both = shown ? { left: shown[0]!, right: shown[1]! } : null;
    return [figure(overlaidPlotSvg(left, right, both, ringMax, measured), 'Left and right eye')];
  }
  return eyes.map((eye, i) => figure(fovPlotSvg(values[i]!, eye, shown?.[i] ?? null, ringMax, measured), EYE_TITLE[eye]));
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

function renderLegend(measuredPoints: number): void {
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
  const pointItems =
    measuredPoints < 16
      ? [
          item('<span class="dot-swatch"></span>', `Measured (${measuredPoints})`),
          item('<span class="dot-swatch est"></span>', `Estimated (${16 - measuredPoints})`),
        ]
      : [];
  legend.replaceChildren(
    ...measured,
    ...pointItems,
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

function renderHeadsetFilter(): void {
  const counts = new Map<string, number>();
  for (const r of records) {
    const m = modelOf(r);
    counts.set(m, (counts.get(m) ?? 0) + 1);
  }
  const models = [...counts.keys()].sort((a, b) => a.localeCompare(b));
  headsetToggle.hidden = models.length < 2;
  if (selectedModelFilter && !counts.has(selectedModelFilter)) {
    selectedModelFilter = '';
  }
  headsetFilter.replaceChildren(
    new Option(`All headsets (${records.length})`, '', selectedModelFilter === '', selectedModelFilter === ''),
    ...models.map((m) => new Option(`${m} (${counts.get(m)})`, m, m === selectedModelFilter, m === selectedModelFilter)),
  );
}

function render(): void {
  renderHeadsetFilter();
  const visible = shownRecords();
  let selected = visible.find((r) => r.id === selectedId);
  if (!selected && visible.length > 0) {
    selected = visible[0];
    selectedId = selected!.id;
  }

  for (const input of gazeToggle.querySelectorAll<HTMLInputElement>('input[name="gaze"]')) {
    input.checked = input.value === gaze;
    input.disabled = !records.some((r) => gazeOf(r) === input.value && (!selectedModelFilter || modelOf(r) === selectedModelFilter));
  }
  // Edit fields are only rewritten on selection, so typing never loses the caret.
  if (selected && notesInput.dataset.record !== selected.id) {
    notesInput.dataset.record = selected.id;
    notesInput.value = selected.notes;
    modelInput.value = payloadFor(selected, 'both').model;
  }
  renderEditState(selected);
  resultView.hidden = !selected;
  historyTable.hidden = visible.length === 0;
  if (selected) {
    const pts = pointsOf(selected);
    chart.classList.toggle('per-eye', mode === 'per-eye');
    showMax.disabled = !selected.theoreticalMax;
    plots.replaceChildren(...figures(selected));
    renderLegend(pts);
    const both = payloadFor(selected, 'both');
    const sourceText = selected.entry.id && String(selected.entry.id).startsWith('wimfov-') ? 'WIMFOV import' : 'VR FOV';
    fillList(chartInfo, [
      ['Model', both.model || 'unknown'],
      ['IPD', both.ipd ? `${(both.ipd / 100).toFixed(1)} mm` : 'unknown'],
      ['Date', new Date(selected.createdAt).toLocaleString()],
      ['Method', GAZE_TITLE[both.gaze ?? 'fixed']],
      ['Calibration', calibrationSummary(pts)],
      ['Source', sourceText],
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
    ...visible.map((r) => {
      const both = payloadFor(r, 'both');
      const s = summarize(parseValues(both.values));
      const row = document.createElement('tr');
      row.classList.toggle('selected', r.id === selectedId);
      const before = [new Date(r.createdAt).toLocaleString(), both.model || '—', GAZE_TITLE[both.gaze ?? 'fixed']];
      for (const text of before) row.insertCell().textContent = text;
      row.insertCell().append(calibrationBadge(pointsOf(r)));
      const after = [
        `${s.horizontal}°`,
        `${s.vertical}°`,
        overlapText(r),
        `${r.sphereCoverage.both.toFixed(1)}%`,
      ];
      for (const text of after) row.insertCell().textContent = text;
      const dbCell = row.insertCell();
      const statusLabel = (STATUS_TEXT[r.submission.status] ?? r.submission.status) + (r.submission.error ? ` (${r.submission.error})` : '');
      dbCell.append(statusLabel);
      if (r.submission.status === 'submitted' && r.submission.remoteId && /^fov_[A-Za-z0-9._:-]{12,124}$/.test(r.submission.remoteId)) {
        const shareLink = document.createElement('a');
        shareLink.href = `/?id=${encodeURIComponent(r.submission.remoteId)}`;
        shareLink.textContent = 'link';
        shareLink.addEventListener('click', (e) => e.stopPropagation());
        dbCell.append(' (', shareLink, ')');
      }
      row.addEventListener('click', () => {
        selectedId = r.id;
        render();
      });
      return row;
    }),
  );
}

function downloadName(record: LoadedRecord): string {
  return resultsFileName(modelOf(record));
}

function recordsForHeadset(model: string): LoadedRecord[] {
  return records
    .filter((r) => modelOf(r) === model)
    .sort((a, b) => a.createdAt.localeCompare(b.createdAt));
}

function renderEditState(selected: LoadedRecord | undefined): void {
  notesCount.textContent = `${notesInput.value.length}/${NOTES_MAX}`;
  modelReported.textContent = selected?.reportedModel ? `SteamVR: ${selected.reportedModel}` : '';
  const targetFile = selected ? downloadName(selected) : '';
  fileSave.hidden = !selected || !unsavedModels.has(targetFile);
  if (selected) {
    const count = recordsForHeadset(modelOf(selected)).length;
    fileSave.textContent = `Save ${targetFile} (${count} session${count === 1 ? '' : 's'})`;
  }
}

notesInput.addEventListener('input', () => {
  const selected = records.find((r) => r.id === selectedId);
  if (!selected) return;
  const notes = notesInput.value.slice(0, NOTES_MAX);
  selected.notes = notes;
  Reflect.set(selected.entry, 'notes', notes);
  unsavedModels.add(downloadName(selected));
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
  if (selectedModelFilter === current) selectedModelFilter = name;
  unsavedModels.add(resultsFileName(name));
  render();
});

fileSave.addEventListener('click', () => {
  const selected = records.find((r) => r.id === selectedId);
  if (!selected) return;
  const model = modelOf(selected);
  const targetFile = resultsFileName(model);
  const entries = recordsForHeadset(model).map((r) => r.entry);
  const url = URL.createObjectURL(new Blob([`${JSON.stringify(entries, null, 2)}\n`], { type: 'application/json' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = targetFile;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  unsavedModels.delete(targetFile);
  renderEditState(selected);
});

headsetFilter.addEventListener('change', () => {
  selectedModelFilter = headsetFilter.value;
  const list = shownRecords();
  if (!list.some((r) => r.id === selectedId)) {
    selectedId = list[0]?.id ?? null;
  }
  render();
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
  let convertedCount = 0;
  unsavedModels.clear();
  selectedModelFilter = '';
  delete notesInput.dataset.record;

  for (const file of files) {
    try {
      const text = await file.text();
      let nativeLoaded = false;

      // 1. Try native VR_FOV_*.json array first.
      try {
        const data: unknown = JSON.parse(text);
        if (Array.isArray(data) && data.some(isFovRecord)) {
          nativeLoaded = true;
          let valid = 0;
          for (const [entryIndex, entry] of data.entries()) {
            if (!isFovRecord(entry)) continue;
            valid++;
            const notes = typeof entry.notes === 'string' ? entry.notes.slice(0, NOTES_MAX) : '';
            const reportedModel = typeof entry.reportedModel === 'string' ? entry.reportedModel : undefined;
            loaded.push({
              ...entry,
              id: `${file.name}#${entryIndex}#${entry.id}`,
              notes,
              reportedModel,
              file: file.name,
              entry: entry as unknown as Record<string, unknown>,
            });
          }
          if (valid < data.length) problems.push(`${file.name}: ${data.length - valid} invalid skipped`);
        }
      } catch {
        // Not a single JSON value (e.g. WIMFOV .jsonl); fall through to WIMFOV converter.
      }

      // 2. Otherwise try converting WIMFOV (.jsonl or .json) into VR FOV format.
      if (!nativeLoaded) {
        const converted = parseWimfovText(text);
        if (converted.records.length === 0) {
          throw new Error('not a valid VR_FOV or WIMFOV file');
        }
        convertedCount += converted.records.length;
        for (const [idx, rec] of converted.records.entries()) {
          const entry = rec as unknown as Record<string, unknown>;
          loaded.push({ ...rec, id: `${file.name}#${idx}#${rec.id}`, file: file.name, entry });
          unsavedModels.add(resultsFileName(modelOf(rec)));
        }
        if (converted.skipped > 0) {
          problems.push(`${file.name}: ${converted.skipped} invalid WIMFOV line(s) skipped`);
        }
      }
    } catch (err) {
      problems.push(`${file.name}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  records = loaded.sort((a, b) => b.createdAt.localeCompare(a.createdAt));
  gaze = records[0] ? gazeOf(records[0]) : 'fixed';
  selectedId = records[0]?.id ?? null;
  const convertedNote = convertedCount > 0 ? ` (${convertedCount} converted from WIMFOV — use Save to export VR_FOV_*.json)` : '';
  loadStatus.textContent =
    `${records.length} session${records.length === 1 ? '' : 's'} from ${files.length} file${files.length === 1 ? '' : 's'}${convertedNote}.` +
    (problems.length ? ` ${problems.join('; ')}.` : '');
  render();
});

/** Loads a single unlisted submission when opened via a share link (`/?id=fov_...`). */
async function loadSharedLink(): Promise<void> {
  const sharedId = new URLSearchParams(window.location.search).get('id')?.trim();
  if (!sharedId || !/^fov_[A-Za-z0-9._:-]{12,124}$/.test(sharedId)) return;
  loadStatus.textContent = 'Loading shared measurement…';
  try {
    const res = await fetch(`/api/fov/${encodeURIComponent(sharedId)}`, { headers: { Accept: 'application/json' } });
    if (!res.ok) {
      loadStatus.textContent = res.status === 404 ? 'Shared measurement not found.' : `Could not load shared measurement (HTTP ${res.status}).`;
      return;
    }
    const entry: unknown = await res.json();
    if (!isFovRecord(entry)) {
      loadStatus.textContent = 'Shared measurement has an unexpected format.';
      return;
    }
    const notes = typeof entry.notes === 'string' ? entry.notes.slice(0, NOTES_MAX) : '';
    const reportedModel = typeof entry.reportedModel === 'string' ? entry.reportedModel : undefined;
    records = [
      {
        ...entry,
        id: `shared#0#${entry.id}`,
        notes,
        reportedModel,
        file: resultsFileName(payloadFor(entry, 'both').model || 'Unknown'),
        entry: entry as unknown as Record<string, unknown>,
      },
    ];
    gaze = gazeOf(records[0]!);
    selectedId = records[0]!.id;
    loadStatus.textContent = 'Loaded shared measurement from link.';
    render();
  } catch {
    loadStatus.textContent = 'Could not reach the server to load this shared link.';
  }
}

const accountPanel = el('account-panel');
const accountControls = el('account-controls');
const accountStatus = el('account-status');
const accountTokenBox = el('account-token-box');
const myUploadsTable = el<HTMLTableElement>('my-uploads');
const myUploadsBody = el<HTMLTableSectionElement>('my-uploads-body');

interface MeResponse {
  discordEnabled?: boolean;
  authenticated?: boolean;
  user?: { id: string; username: string };
  hasUploadToken?: boolean;
}

interface OwnedUpload {
  id: string;
  url: string;
  model: string;
  gaze: Gaze;
  points: 4 | 8 | 16;
  horizontalDeg: number;
  verticalDeg: number;
  createdAt: string;
}

function makeButton(label: string, cls: string, onClick: () => void): HTMLButtonElement {
  const b = document.createElement('button');
  b.type = 'button';
  b.className = cls;
  b.textContent = label;
  b.addEventListener('click', onClick);
  return b;
}

async function refreshMyUploads(): Promise<void> {
  const res = await fetch('/api/me/submissions', { headers: { Accept: 'application/json' } });
  if (!res.ok) {
    myUploadsTable.hidden = true;
    return;
  }
  const items = (await res.json()) as OwnedUpload[];
  myUploadsTable.hidden = items.length === 0;
  if (items.length === 0) {
    accountStatus.textContent = 'No linked uploads yet. Generate an upload token and add it to vr_fov_config.json to manage future uploads here.';
  }
  myUploadsBody.replaceChildren(
    ...items.map((item) => {
      const row = document.createElement('tr');
      const cols = [new Date(item.createdAt).toLocaleString(), item.model, GAZE_TITLE[item.gaze] ?? item.gaze];
      for (const text of cols) row.insertCell().textContent = text;
      row.insertCell().append(calibrationBadge(item.points));
      row.insertCell().textContent = `${item.horizontalDeg}°`;
      row.insertCell().textContent = `${item.verticalDeg}°`;

      const actions = document.createElement('div');
      actions.className = 'row-actions';
      const viewLink = document.createElement('a');
      viewLink.className = 'btn';
      viewLink.href = item.url;
      viewLink.textContent = 'View';
      const copyBtn = makeButton('Copy link', 'btn', () => {
        const fullUrl = new URL(item.url, window.location.origin).toString();
        void navigator.clipboard?.writeText(fullUrl);
        accountStatus.textContent = `Copied share link: ${fullUrl}`;
      });
      const delBtn = makeButton('Delete', 'btn btn-danger', async () => {
        if (!window.confirm(`Permanently delete ${item.model} (${new Date(item.createdAt).toLocaleString()})?`)) return;
        const delRes = await fetch(`/api/fov/${encodeURIComponent(item.id)}`, { method: 'DELETE' });
        if (delRes.ok) {
          accountStatus.textContent = 'Deleted upload.';
          const hadDeleted = records.some((r) => r.entry.id === item.id);
          if (hadDeleted) {
            records = records.filter((r) => r.entry.id !== item.id);
            if (!records.some((r) => r.id === selectedId)) {
              selectedId = records[0]?.id ?? null;
              delete notesInput.dataset.record;
            }
            render();
          }
          await refreshMyUploads();
        } else {
          accountStatus.textContent = `Failed to delete upload (HTTP ${delRes.status}).`;
        }
      });
      actions.append(viewLink, copyBtn, delBtn);
      row.insertCell().append(actions);
      return row;
    }),
  );
}

async function initAccountPanel(): Promise<void> {
  try {
    const res = await fetch('/api/me', { headers: { Accept: 'application/json' } });
    if (!res.ok) return;
    const me = (await res.json()) as MeResponse;
    if (!me.discordEnabled && !me.authenticated) return;

    accountPanel.hidden = false;
    accountTokenBox.hidden = true;

    if (!me.authenticated || !me.user) {
      myUploadsTable.hidden = true;
      accountStatus.textContent = 'Sign in with Discord to generate a personal app upload token and manage or delete your unlisted uploads.';
      const loginLink = document.createElement('a');
      loginLink.className = 'btn btn-discord';
      loginLink.href = '/auth/discord/login';
      loginLink.textContent = 'Sign in with Discord';
      accountControls.replaceChildren(loginLink);
      return;
    }

    const userLabel = document.createElement('span');
    userLabel.className = 'hint';
    userLabel.textContent = `Signed in as ${me.user.username}`;

    const tokenBtn = makeButton(me.hasUploadToken ? 'Rotate app token' : 'Generate app token', 'btn', async () => {
      const r = await fetch('/api/me/token', { method: 'POST' });
      if (!r.ok) {
        accountStatus.textContent = `Could not generate token (HTTP ${r.status}).`;
        return;
      }
      const data = (await r.json()) as { token: string };
      accountTokenBox.hidden = false;
      const p = document.createElement('p');
      p.textContent = 'Copy this token now (shown once) and add it to app/vr_fov_config.json as "uploadToken":';
      const code = document.createElement('code');
      code.textContent = data.token;
      const copyTok = makeButton('Copy token', 'btn', () => {
        void navigator.clipboard?.writeText(data.token);
        accountStatus.textContent = 'Upload token copied to clipboard.';
      });
      accountTokenBox.replaceChildren(p, code, document.createTextNode(' '), copyTok);
      tokenBtn.textContent = 'Rotate app token';
    });

    const revokeBtn = makeButton('Revoke token', 'btn', async () => {
      if (!window.confirm('Revoke your current vr-fov.exe upload token?')) return;
      const r = await fetch('/api/me/token', { method: 'DELETE' });
      if (r.ok) {
        accountTokenBox.hidden = true;
        accountStatus.textContent = 'Upload token revoked.';
        tokenBtn.textContent = 'Generate app token';
      }
    });

    const logoutBtn = makeButton('Sign out', 'btn', async () => {
      await fetch('/auth/logout', { method: 'POST' });
      await initAccountPanel();
    });

    accountControls.replaceChildren(userLabel, tokenBtn, revokeBtn, logoutBtn);
    accountStatus.textContent = '';
    await refreshMyUploads();
  } catch {
    // Offline/static viewer mode: keep account panel hidden.
  }
}

render();
void loadSharedLink();
void initAccountPanel();
