// Unit tests for the listing-rules Expert's parsers.   node --test experts/listing-rules/1.1.0/test
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseAreaFromText } from '../lib/shared/src/normalize.js';
import { lookupToponymFromText } from '../lib/shared/src/geo/algeria-admin.js';
import { createMlmRuntime } from '../lib/mlm/src/index.js';

test('area: Latin-script units', () => {
  const cases = {
    'Appartement F3 80m2': 80,
    'Appartement F3 80 m2': 80,
    'surface 80 m²': 80,
    'surface 80m²': 80,
    '80 M2 centre ville': 80,
    '120 m^2': 120,
    '95 sqm flat': 95,
    '95 sq m flat': 95,
    '150 square meters': 150,
    'terrain de 300 mètres carrés': 300,
    'terrain de 300 metres carres': 300,
    'villa 250 m avec jardin': 250,
    '80,5 m² au sol': 81,
    'terrain 2 ha': 20000,
    'ferme 1,5 hectares': 15000,
  };
  for (const [text, want] of Object.entries(cases)) assert.equal(parseAreaFromText(text), want, text);
});

test('area: Arabic-script units still work', () => {
  assert.equal(parseAreaFromText('فيلا 240م² للبيع'), 240);
  assert.equal(parseAreaFromText('ارض 300 متر مربع'), 300);
  assert.equal(parseAreaFromText('قطعة ٤٠٠م'), 400);
  assert.equal(parseAreaFromText('مزرعة نخيل 2 هكتار'), 20000);
  assert.equal(parseAreaFromText('ارض 10*24'), 240);
});

test('area: no unit-bearing number means no area', () => {
  assert.equal(parseAreaFromText('شقة F3 للكراء هاتف 0770123456'), null);
  assert.equal(parseAreaFromText('مزرعة هكتار للبيع هاتف 0661998877'), null); // no number next to the unit
  assert.equal(parseAreaFromText('prix 6 millions, mm'), null);
  assert.equal(parseAreaFromText('5 mn de la plage'), null);
  assert.equal(parseAreaFromText(''), null);
});

test('location: a generic "city centre" is not a place', () => {
  assert.equal(lookupToponymFromText('شقة للكراء في وسط المدينة'), null);
  assert.equal(lookupToponymFromText('قصر غرداية')?.canonical, 'غرداية');
  assert.equal(lookupToponymFromText('فيلا في حي البهجة')?.canonical, 'حي البهجة');
});

test('status and deed: French forms', async () => {
  const rt = createMlmRuntime();
  const ex = (t) => rt.extract({ name: '', description: t });
  assert.equal((await ex('Appartement F3 à louer centre ville')).status, 'للإيجار');
  assert.equal((await ex('Appartement F3 a louer')).status, 'للإيجار');
  assert.equal((await ex('Studio en location meublé')).status, 'للإيجار');
  assert.equal((await ex('Villa à vendre avec jardin')).status, 'متوفر');
  assert.equal((await ex('Terrain pour échange')).status, 'مبادلة');
  assert.equal((await ex('Villa acte notarié')).deed_type, 'acte_notarie');
  assert.equal((await ex('Terrain avec livret foncier')).deed_type, 'livret_foncier');
  assert.equal((await ex('Maison acte sous seing privé')).deed_type, 'acte_sous_seing_prive');
  assert.equal((await ex('Terrain, acte non précisé')).deed_type, 'non_specifie');
  assert.equal((await ex('Relocation of the office')).status, 'متوفر'); // "location" inside a word
});

test('extract: full listing in Latin script', async () => {
  const r = await createMlmRuntime().extract({ name: '', description: 'شقة F3 للكراء في وسط المدينة 80m2 هاتف 0770123456' });
  assert.equal(r.area_m2, 80);
  assert.equal(r.location, null);
  assert.equal(r.phone, '0770123456');
  assert.equal(r.status, 'للإيجار');
});

test('price: Arabic, French and English units, decimal commas (1.1.0)', async () => {
  const rt = createMlmRuntime();
  const cases = {
    'فيلا R+1 300م 4 ملايير': 4000,
    'فيلا السعر 3,5 مليار': 3500,
    'شقة 900 مليون': 900,
    'Vends appartement F4 120 m² à Oran, prix 2000 millions': 2000,
    'Villa 3,5 milliards Alger': 3500,
    'Land 500 m2 in Tlemcen, price 1500 million': 1500,
    'Villa 1.2 billion': 1200,
  };
  for (const [text, want] of Object.entries(cases)) {
    const r = await rt.extract({ name: '', description: text });
    assert.equal(r.price_in_million, want, text);
  }
});
