/**
 * Universal Intelligence Engine — Language Foundation (Layer B)
 *
 * Re-exports core multilingual normalization, language detection,
 * tokenization, and domain-agnostic quantity extraction.
 */

export {
  toWest,
  normalizeText,
  normalizeArabicLetters,
  stripAccents,
  normalizeDarija,
} from './normalizer.js';

export {
  detectLanguage,
} from './lang-detector.js';

export {
  tokenize,
  extractNgrams,
  extractTermFrequencies,
  extractNegations,
} from './tokenizer.js';

export {
  extractQuantities,
  extractSurfaceAreas,
  extractDimensionProducts,
  extractCurrencies,
} from './quantities.js';
