import { mkdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { groupRecordsByHeadset, parseWimfovText, type FovRecord } from '../assets/ts/fov/wimfov.ts';

function usage(): never {
  console.error(
    'Usage: npm run convert-wimfov -- <input.jsonl|input.json> [--out <dir>] [--merge]\n' +
      '  --out <dir>   Output directory for VR_FOV_<model>.json files (default: ./results)\n' +
      '  --merge       Merge into existing VR_FOV_<model>.json files (deduplicating by id)',
  );
  process.exit(1);
}

async function main(): Promise<void> {
  const args = process.argv.slice(2);
  let inputPath = '';
  let outDir = path.resolve('results');
  let merge = false;

  for (let i = 0; i < args.length; i++) {
    const arg = args[i]!;
    if (arg === '--out' && i + 1 < args.length) {
      outDir = path.resolve(args[++i]!);
    } else if (arg === '--merge') {
      merge = true;
    } else if (arg === '-h' || arg === '--help') {
      usage();
    } else if (!arg.startsWith('-') && !inputPath) {
      inputPath = path.resolve(arg);
    } else {
      usage();
    }
  }

  if (!inputPath) usage();

  const text = await readFile(inputPath, 'utf8');
  const { records, skipped, warnings } = parseWimfovText(text);
  if (records.length === 0) {
    console.error(`No valid WIMFOV entries found in ${inputPath} (skipped: ${skipped}).`);
    process.exit(1);
  }

  await mkdir(outDir, { recursive: true });
  const grouped = groupRecordsByHeadset(records);

  for (const [fileName, incoming] of grouped) {
    const destPath = path.join(outDir, fileName);
    let finalRecords: FovRecord[] = incoming;

    if (merge) {
      try {
        const existingRaw = await readFile(destPath, 'utf8');
        const existing = JSON.parse(existingRaw) as FovRecord[];
        if (Array.isArray(existing)) {
          const seen = new Set(existing.map((r) => r.id));
          finalRecords = [...existing, ...incoming.filter((r) => !seen.has(r.id))];
        }
      } catch {
        // File does not exist yet; write incoming directly.
      }
    }

    await writeFile(destPath, `${JSON.stringify(finalRecords, null, 2)}\n`, 'utf8');
    console.log(`Wrote ${finalRecords.length} session(s) -> ${destPath}`);
  }

  if (skipped > 0) {
    console.warn(`Skipped ${skipped} invalid entry/entries.${warnings.length ? ` (${warnings.join('; ')})` : ''}`);
  }
}

await main();
