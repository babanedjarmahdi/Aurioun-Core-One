/**
 * Universal Language Foundation — Multilingual Normalizer
 *
 * Provides deterministic text normalization, digit transliteration, Unicode cleanup,
 * and dialectal phoneme standardization for Modern Standard Arabic, Algerian Darija,
 * French, and English without any external dependencies.
 */

const DIGIT_MAP = {
  '٠': '0', '١': '1', '٢': '2', '٣': '3', '٤': '4',
  '٥': '5', '٦': '6', '٧': '7', '٨': '8', '٩': '9',
  '۰': '0', '۱': '1', '۲': '2', '۳': '3', '۴': '4',
  '۵': '5', '۶': '6', '۷': '7', '۸': '8', '۹': '9',
};

/**
 * Transliterates Eastern Arabic and Perso-Arabic numerals to Western ASCII digits.
 * Also standardizes Arabic decimal and thousands separators.
 *
 * @param {string} text
 * @returns {string} Text with Western digits
 */
export function toWest(text) {
  if (text == null) return '';
  return String(text)
    .replace(/[٠-٩۰-۹]/g, (d) => DIGIT_MAP[d])
    .replace(/٫/g, '.')
    .replace(/[،,]/g, ' ');
}

/**
 * Normalizes general text: strips Arabic diacritics (tashkeel), tatweel (kashida),
 * cleans non-standard Unicode marks, and normalizes whitespace.
 *
 * @param {string} text
 * @param {object} [options={}]
 * @param {boolean} [options.lowercase=true] Whether to lowercase Latin characters
 * @param {boolean} [options.stripTatweel=true] Whether to remove Arabic kashida/tatweel (_)
 * @returns {string}
 */
export function normalizeText(text, options = {}) {
  if (text == null) return '';
  const { lowercase = true, stripTatweel = true } = options;

  let result = String(text)
    // Strip Arabic diacritics (tashkeel: fathah, dammah, kasrah, sukun, shaddah, etc.)
    .replace(/[\u064B-\u0652]/g, '')
    // Strip Quranic annotations and special decorative marks
    .replace(/[\u0600-\u0605\u06DD\u08E2\u066A\u066B\u066C]/g, ' ')
    // Strip zero-width characters and invisible joiners
    .replace(/[\u200B-\u200F\uFEFF]/g, '');

  if (stripTatweel) {
    // Tatweel / Kashida (\u0640)
    result = result.replace(/\u0640/g, '');
  }

  // Normalize underscores and multiple whitespaces
  result = result.replace(/_+/g, ' ').replace(/\s+/g, ' ').trim();

  if (lowercase) {
    result = result.toLowerCase();
  }

  return result;
}

/**
 * Standardizes Arabic letter variants (hamzas, taa marbuta, alif maksura)
 * to maximize lexical matching robustness across dialects and search indices.
 *
 * @param {string} text
 * @returns {string}
 */
export function normalizeArabicLetters(text) {
  if (text == null) return '';
  return String(text)
    .replace(/[\u064B-\u0652]/g, '') // remove tashkeel
    .replace(/\u0640/g, '')           // remove tatweel
    .replace(/[أإآٱ]/g, 'ا')          // normalize alif variants
    .replace(/ة/g, 'ه')               // taa marbuta to haa
    .replace(/ى/g, 'ي')               // alif maksura to yaa
    .replace(/\s+/g, ' ')
    .trim();
}

/**
 * Strips diacritical accents from Latin characters (e.g., French é, à, ç, ê -> e, a, c, e).
 *
 * @param {string} text
 * @returns {string}
 */
export function stripAccents(text) {
  if (text == null) return '';
  return String(text)
    .normalize('NFD')
    .replace(/[\u0300-\u036f]/g, '');
}

/**
 * Normalizes Algerian Darija dialectal nuances:
 * - Collapses character elongation (e.g., 'بزااااف' -> 'بزاف')
 * - Unifies dialectal phoneme representations (e.g., 'ڨ' -> 'ق' or preserved variant)
 * - Normalizes dialectal negation particles (e.g., 'ماكانش', 'ماكاش', 'مكاش' -> standardized)
 *
 * @param {string} text
 * @returns {string}
 */
export function normalizeDarija(text) {
  if (text == null) return '';

  let res = normalizeText(text, { lowercase: true });

  // Collapse repeated Arabic characters (more than 2 consecutive occurrences -> 1)
  // e.g., 'بزااااف' -> 'بزاف', 'شباااابة' -> 'شبابة'
  res = res.replace(/([\u0600-\u06FF])\1{2,}/g, '$1');

  // Standardize common phonetic variants: Persian/Maghrebi Kaf/Gaf 'ڨ' to 'ق' for root matching
  res = res.replace(/ڨ/g, 'ق');

  // Standardize dialectal negation variations: 'مكاش', 'ماكاش' -> 'ماكانش'
  res = res.replace(/(^|[^\p{L}\p{N}])(?:ماكاش|مكاش)(?=$|[^\p{L}\p{N}])/gu, '$1ماكانش');

  return res.trim();
}
