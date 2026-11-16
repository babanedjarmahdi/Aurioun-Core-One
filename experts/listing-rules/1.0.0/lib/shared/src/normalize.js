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
  const normalized = toWest(text);

  // 1. Hectare support
  if (/هكتار/.test(normalized)) {
    const m = normalized.match(/(\d+(?:\.\d+)?)\s*هكتار/);
    if (m) return Math.round(parseFloat(m[1]) * 10000); // 1 هكتار = 10,000 m²
    const mBare = normalized.match(/(\d+(?:\.\d+)?)/);
    if (mBare) return Math.round(parseFloat(mBare[1]) * 10000);
    return null;
  }

  // 2. Explicit dimension product (e.g. 10*40, 10x40, 14 م على 14)
  const dimProduct = normalized.match(/(\d+(?:\.\d+)?)\s*(?:[*xX]|م?\s*على\s*)\s*(\d+(?:\.\d+)?)/);
  if (dimProduct) {
    const w = parseFloat(dimProduct[1]);
    const l = parseFloat(dimProduct[2]);
    if (w >= 3 && w <= 500 && l >= 3 && l <= 500) {
      return Math.round(w * l);
    }
  }

  // 3. Explicit unit match (e.g. 240م², 150م, 300 متر مربع, 425 م)
  const unitMatch = normalized.match(/(\d+(?:\.\d+)?)\s*(?:م²|م2|متر\s*مربع|متر|م(?:\s|$|[,،.\+]))/);
  if (unitMatch) {
    const val = parseFloat(unitMatch[1]);
    if (val >= 10 && val <= 1000000) return Math.round(val);
  }

  // 4. Fallback to bare number only if reasonable area magnitude
  const m = normalized.match(/^(\d+(?:\.\d+)?)\s*$/);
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
