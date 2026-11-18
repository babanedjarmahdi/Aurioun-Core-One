// Reference outputs from the JavaScript rule engine, for parity tests of the native port.
//   node tools/reference.mjs <listing-rules version dir> <texts.jsonl> <out.jsonl>
// Each input line: {"text": "..."}; each output line: {"text", "out": <extraction as the ACP server returns it>}.
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
const [dir, inPath, outPath] = process.argv.slice(2);
const { createMlmRuntime } = await import(pathToFileURL(path.join(dir, 'lib/mlm/src/index.js')).href);
const rt = createMlmRuntime();
const lines = fs.readFileSync(inPath, 'utf8').split('\n').filter((l) => l.trim());
const out = [];
for (const l of lines) {
  const { text } = JSON.parse(l);
  const r = await rt.extract({ name: '', description: text });
  out.push(JSON.stringify({ text, out: {
    property_type: r.property_type, status: r.status, deed_type: r.deed_type, location: r.location, area_m2: r.area_m2,
    price_in_million: r.price_in_million, price_per_meter: r.price_per_meter, phone: r.phone, confidence: r._mlm.confidence,
  } }));
}
fs.writeFileSync(outPath, out.join('\n') + '\n');
console.error(`${out.length} references written`);
