/**
 * Shared Normalization Utilities
 *
 * Core language normalization primitives are provided by @terraflow/language-foundation
 * and re-exported here for backwards compatibility across the monorepo.
 */

export {
  toWest,
  normalizeText,
  normalizeArabicLetters,
} from '../../language-foundation/src/index.js';

import { toWest } from '../../language-foundation/src/index.js';

/**
 * Robust extraction of surface area from listing title, name, or description.
 * Supports hectares (هكتار), square meters (م², م2, متر مربع, متر, م), and dimension products (10*40, 14 م على 14).
 */
export function parseAreaFromName(name) {
  return parseAreaFromText(name);
}

export function parseAreaFromText(text) {
  if (!text) return null;
  // Decimal comma between digits ("80,5 m²", "٨٠٫٥") -> decimal point, before toWest()
  // turns commas into spaces.
  const t = toWest(String(text).replace(/([0-9٠-٩]),([0-9٠-٩])/g, '$1.$2').replace(/٫/g, '.'));

  // 1. Hectares (Arabic, French, English). Only a number written next to the unit counts;
  //    an unrelated number elsewhere in the text (a phone, a price) is never used.
  const ha = t.match(/(\d+(?:\.\d+)?)\s*(?:هكتارات|هكتار|hectares?|ha)(?![\p{L}\p{N}])/iu);
  if (ha) return Math.round(parseFloat(ha[1]) * 10000); // 1 ha = 10,000 m²
  if (/هكتار|hectare/i.test(t)) return null;

  // 2. Explicit dimension product (e.g. 10*40, 10x40, 14 م على 14)
  const dimProduct = t.match(/(\d+(?:\.\d+)?)\s*(?:[*xX×]|م?\s*على\s*)\s*(\d+(?:\.\d+)?)/);
  if (dimProduct) {
    const w = parseFloat(dimProduct[1]);
    const l = parseFloat(dimProduct[2]);
    if (w >= 3 && w <= 500 && l >= 3 && l <= 500) {
      return Math.round(w * l);
    }
  }

  // 3. Explicit unit (Arabic or Latin script): 240م², 150م, 300 متر مربع, 80m2, 80 m², 80m²,
  //    80 m^2, 80 sqm, 80 sq m, 80 mètres carrés, 80 metres carres, 80 m.
  const unit = new RegExp(
    String.raw`(\d+(?:\.\d+)?)\s*(?:` +
      String.raw`م²|م2|متر\s*مربع|امتار|أمتار|متر|م(?=\s|$|[,،.+)])` +
      String.raw`|m\s*²|m\s*2(?!\d)|m\^2|sq\.?\s*m(?![\p{L}])|sqm|square\s*met(?:er|re)s?` +
      String.raw`|m[eè]tres?\s*carr[eé]s?|meters?|metres?|m(?![\p{L}\p{N}])` +
      ')',
    'giu',
  );
  // First unit-bearing number in a plausible range ("6 امتار" of frontage is skipped).
  for (const unitMatch of t.matchAll(unit)) {
    const val = parseFloat(unitMatch[1]);
    if (val >= 10 && val <= 1000000) return Math.round(val);
  }

  // 4. Fallback to bare number only if reasonable area magnitude
  const m = t.match(/^(\d+(?:\.\d+)?)\s*$/);
  if (m) {
    const val = parseFloat(m[1]);
    if (val >= 20 && val <= 50000) return Math.round(val);
  }

  return null;
}

/**
 * Extracts and cleans Algerian telephone numbers from unstructured text.
 * Matches 05, 06, 07, 09 numbers with arbitrary dots, dashes, spaces, and country prefixes (+213, 00213).
 *
 * @param {string} text
 * @returns {string|null} Standard 10-digit Algerian phone number (e.g. "0674005933")
 */
export function parsePhoneNumber(text) {
  if (!text) return null;
  const normalized = toWest(text);
  const m = normalized.match(/(?:(?:\+213|00213|0)\s*[5679](?:[\s.-]*\d){8})/);
  if (!m) return null;

  const digits = m[0].replace(/\D/g, '');
  if (digits.startsWith('213') && digits.length === 12) {
    return '0' + digits.slice(3);
  }
  if (digits.startsWith('00213') && digits.length === 14) {
    return '0' + digits.slice(5);
  }
  if (digits.length === 10 && /^0[5679]/.test(digits)) {
    return digits;
  }
  return null;
}
