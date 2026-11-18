/**
 * Universal Language Foundation — Multilingual Tokenizer & Linguistic Utilities
 *
 * Provides:
 * - Word & sub-entity tokenization for Arabic, French, and English
 * - N-gram generation (unigrams, bigrams, trigrams)
 * - Term frequency analysis
 * - Negation particle & scope extraction across Arabic, French, and English
 */

import { toWest, normalizeText } from './normalizer.js';

/**
 * Tokenizes text into tokens while preserving domain compounds and alphanumeric markers.
 *
 * @param {string} text
 * @param {object} [options={}]
 * @param {boolean} [options.lowercase=true] Lowercase Latin tokens
 * @param {boolean} [options.transliterateDigits=true] Transliterate Eastern digits
 * @param {boolean} [options.preservePunctuation=false] Include punctuation as separate tokens
 * @returns {string[]}
 */
export function tokenize(text, options = {}) {
  if (!text) return [];
  const {
    lowercase = true,
    transliterateDigits = true,
    preservePunctuation = false,
  } = options;

  let cleaned = transliterateDigits ? toWest(text) : String(text);
  cleaned = normalizeText(cleaned, { lowercase });

  if (preservePunctuation) {
    // Separate punctuation tokens
    cleaned = cleaned.replace(/([.,\/#!$%\^&\*;:{}=\-_`~()؟،!?:])/g, ' $1 ');
  }

  // Tokenize words, numbers, and composite tokens (e.g., "120m²", "f4", "0550112233")
  const tokens = cleaned.match(/[\p{L}\p{N}²³*xX\-_@.]+/gu) || [];
  return tokens.filter((t) => t.length > 0);
}

/**
 * Generates contiguous N-grams from a list of tokens.
 *
 * @param {string[]} tokens
 * @param {number} [n=2] N-gram size
 * @param {string} [separator=' '] Token joiner
 * @returns {string[]}
 */
export function extractNgrams(tokens, n = 2, separator = ' ') {
  if (!tokens || tokens.length < n || n < 1) return [];
  const ngrams = [];
  for (let i = 0; i <= tokens.length - n; i++) {
    ngrams.push(tokens.slice(i, i + n).join(separator));
  }
  return ngrams;
}

/**
 * Calculates term frequencies for a list of tokens or a text string.
 *
 * @param {string|string[]} input
 * @returns {{ terms: string[], frequencies: Record<string, number>, totalTokens: number }}
 */
export function extractTermFrequencies(input) {
  const tokens = Array.isArray(input) ? input : tokenize(input);
  const frequencies = {};

  for (const token of tokens) {
    frequencies[token] = (frequencies[token] || 0) + 1;
  }

  return {
    terms: Object.keys(frequencies),
    frequencies,
    totalTokens: tokens.length,
  };
}

// Negation patterns across MSA, Darija, French, and English
const NEGATION_PATTERNS = [
  // Arabic & Darija (with optional proclitic conjunctions و/ف)
  { pattern: /(?:^|[^\p{L}\p{N}]|[وف])(ماكانش|ماكاش|مكاش|ماشي|بدون|من غير|غير|ليس|لا|ما)\s+([\p{L}\p{N}]+)/gui, lang: 'ar_dar' },
  // French
  { pattern: /(?:^|[^\p{L}\p{N}])(ne\s+[\p{L}]+\s+pas|sans|aucun|aucune|jamais|non)\s+([\p{L}\p{N}]+)/gui, lang: 'fr' },
  // English
  { pattern: /(?:^|[^\p{L}\p{N}])(not|no|without|never|neither|none)\s+([\p{L}\p{N}]+)/gui, lang: 'en' },
];

/**
 * Extracts negation particles and their immediate syntactic scope.
 * Essential for accurate intent classification and attribute qualification (e.g. "not for rent", "بدون وسيط").
 *
 * @param {string} text
 * @returns {Array<{ particle: string, scope: string, match: string, index: number }>}
 */
export function extractNegations(text) {
  if (!text) return [];
  const normalized = toWest(text);
  const results = [];

  for (const { pattern } of NEGATION_PATTERNS) {
    let match;
    const regex = new RegExp(pattern.source, pattern.flags);
    while ((match = regex.exec(normalized)) !== null) {
      results.push({
        particle: match[1].trim(),
        scope: match[2].trim(),
        match: match[0].trim(),
        index: match.index,
      });
    }
  }

  return results;
}
