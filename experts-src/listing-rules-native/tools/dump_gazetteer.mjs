// Writes the place-name tables the rule engine uses (from the listing-rules JS sources) to
// src/gazetteer.json, the data the native port embeds.
//   node tools/dump_gazetteer.mjs <listing-rules version dir> > src/gazetteer.json
import path from 'node:path';
import { pathToFileURL } from 'node:url';
const dir = process.argv[2];
const m = await import(pathToFileURL(path.join(dir, 'lib/shared/src/geo/algeria-admin.js')).href);
const out = {
  wilayas: m.ALGERIA_WILAYAS.map((w) => ({ code: w.code, name_ar: w.name_ar, name_fr: w.name_fr })),
  communes: m.ALGERIA_COMMUNES.map((c) => ({ wilaya_code: c.wilaya_code, name_ar: c.name_ar, name_fr: c.name_fr, aliases: c.aliases || [] })),
  neighborhoods: m.LOCAL_NEIGHBORHOODS.map((n) => ({ canonical: n.canonical, aliases: n.aliases || [], wilaya_code: n.wilaya_code })),
};
process.stdout.write(JSON.stringify(out, null, 1) + '\n');
