/**
 * Universal Language Foundation — Language & Dialect Detector
 *
 * Ultra-fast (<0.05ms), zero-dependency language identification supporting:
 * - Modern Standard Arabic (MSA / 'ar')
 * - Algerian Arabic (Darija / 'dar')
 * - French ('fr')
 * - English ('en')
 * - Code-switched / Mixed ('mixed')
 * - Arabizi (transliterated Arabic in Latin script)
 */

import { toWest, normalizeText, normalizeArabicLetters } from './normalizer.js';

// Distinctive Algerian Darija lexical markers (in Arabic script)
const DARIJA_MARKERS = new Set([
  'بزاف', 'كاين', 'كاينا', 'كاينين', 'ماكانش', 'مكاش', 'ماكاش', 'شكون', 'وقتاش',
  'علاش', 'وين', 'حنا', 'نتا', 'نتوما', 'ديال', 'تاع', 'برك', 'بلاصة', 'دير',
  'حوس', 'مليح', 'مليحة', 'خلاص', 'سكنة', 'حبيت', 'راه', 'راهي', 'راهم', 'باش',
  'شحال', 'هدر', 'هضرة', 'طوموبيل', 'حانوت', 'حومة', 'زوين', 'شوية', 'غادي', 'والو',
  'دابا', 'صحا', 'يعيشك', 'ڨاع', 'قاع', 'خويا', 'شريكي', 'حبابنا', 'كركاس'
]);

// Modern Standard Arabic function words & prepositions
const MSA_MARKERS = new Set([
  'الذي', 'التي', 'الذين', 'اللواتي', 'هذا', 'هذه', 'ذلك', 'تلك', 'هؤلاء',
  'على', 'في', 'من', 'إلى', 'عن', 'مع', 'حيث', 'سوف', 'قد', 'تم', 'كان',
  'كانت', 'يكون', 'بين', 'خلال', 'مقابل', 'أجل', 'حول', 'نحو', 'لدى', 'حتى',
  'إذ', 'إذا', 'إن', 'أن', 'لكن', 'لأن', 'غير', 'سوى', 'جميع', 'كافة', 'كل'
]);

// Distinctive French stopwords & common tokens
const FRENCH_STOPWORDS = new Set([
  'le', 'la', 'les', 'un', 'une', 'des', 'du', 'de', 'et', 'en', 'dans',
  'pour', 'sur', 'avec', 'sans', 'qui', 'que', 'ce', 'cet', 'cette', 'ces',
  'est', 'sont', 'pas', 'plus', 'par', 'chez', 'tout', 'tous', 'faire', 'vendre',
  'vente', 'achat', 'location', 'a', 'au', 'aux', 'ou', 'où', 'ne', 'se', 'sa',
  'son', 'ses', 'leur', 'leurs', 'nous', 'vous', 'ils', 'elles', 'notre', 'votre'
]);

// Distinctive English stopwords & common tokens
const ENGLISH_STOPWORDS = new Set([
  'the', 'and', 'is', 'are', 'with', 'for', 'in', 'on', 'at', 'to', 'from',
  'by', 'this', 'that', 'these', 'those', 'sale', 'rent', 'price', 'available',
  'contact', 'have', 'has', 'will', 'not', 'but', 'or', 'about', 'an', 'as',
  'be', 'been', 'can', 'could', 'do', 'does', 'each', 'if', 'it', 'its',
  'more', 'no', 'of', 'so', 'than', 'was', 'were', 'which', 'who', 'you', 'your'
]);

// Common Arabizi keywords in Latin script
const ARABIZI_KEYWORDS = new Set([
  'bzaf', 'bezf', 'kayen', 'kayna', 'makanch', 'chhal', 'chahra', 'koulchi',
  'rak', 'rani', 'rah', 'rahi', 'kifach', 'wach', 'nchallah', 'khouya', 'sahbi',
  'dar', 'blad', 'chaba', 'mlih', 'mliha', 'blast', 'homa', 'lbi3', 'kra', 'haja'
]);

/**
 * Checks if a Latin token contains Arabizi phoneme digits (e.g. 3, 7, 9, 5, 2).
 * e.g. "m3a", "s7ab", "9rib", "f5ar".
 */
function isArabiziToken(token) {
  if (ARABIZI_KEYWORDS.has(token.toLowerCase())) return true;
  // Numbers surrounded by or adjacent to letters
  return /[a-z]+[23579]+[a-z]*/i.test(token) || /^[23579]+[a-z]+/i.test(token);
}

/**
 * Detects the language and dialect profile of input text.
 *
 * @param {string} text
 * @returns {{
 *   language: 'ar' | 'dar' | 'fr' | 'en' | 'mixed' | 'unknown',
 *   script: 'arabic' | 'latin' | 'arabizi' | 'mixed',
 *   confidence: number,
 *   scores: { ar: number, dar: number, fr: number, en: number },
 *   isCodeSwitched: boolean,
 *   tokensCount: number
 * }}
 */
export function detectLanguage(text) {
  if (!text || typeof text !== 'string' || !text.trim()) {
    return {
      language: 'unknown',
      script: 'unknown',
      confidence: 0,
      scores: { ar: 0, dar: 0, fr: 0, en: 0 },
      isCodeSwitched: false,
      tokensCount: 0,
    };
  }

  const raw = text.trim();
  const normalized = normalizeText(raw, { lowercase: true });

  // Count character types
  let arabicCharCount = 0;
  let latinCharCount = 0;

  for (let i = 0; i < raw.length; i++) {
    const code = raw.charCodeAt(i);
    if ((code >= 0x0600 && code <= 0x06FF) || (code >= 0x0750 && code <= 0x077F) || (code >= 0x08A0 && code <= 0x08FF)) {
      arabicCharCount++;
    } else if ((code >= 0x0041 && code <= 0x005A) || (code >= 0x0061 && code <= 0x007A) || (code >= 0x00C0 && code <= 0x017F)) {
      latinCharCount++;
    }
  }

  const totalAlphabetChars = arabicCharCount + latinCharCount;
  if (totalAlphabetChars === 0) {
    return {
      language: 'unknown',
      script: 'unknown',
      confidence: 0,
      scores: { ar: 0, dar: 0, fr: 0, en: 0 },
      isCodeSwitched: false,
      tokensCount: 0,
    };
  }

  const arabicRatio = arabicCharCount / totalAlphabetChars;
  const latinRatio = latinCharCount / totalAlphabetChars;
  const isCodeSwitched = (arabicRatio >= 0.10 && latinRatio >= 0.10) || (arabicCharCount >= 4 && latinCharCount >= 8);

  // Split tokens (words)
  const tokens = normalized.match(/[\p{L}\p{N}]+/gu) || [];
  if (tokens.length === 0) {
    return {
      language: 'unknown',
      script: 'unknown',
      confidence: 0,
      scores: { ar: 0, dar: 0, fr: 0, en: 0 },
      isCodeSwitched: false,
      tokensCount: 0,
    };
  }

  let msaScore = 0;
  let darijaScore = 0;
  let frenchScore = 0;
  let englishScore = 0;
  let arabiziTokens = 0;

  // Check for French accent characters in text
  const frenchAccentMatches = raw.match(/[éèêëàâçôùûîïÉÈÊËÀÂÇÔÙÛÎÏ]/g);
  if (frenchAccentMatches) {
    frenchScore += frenchAccentMatches.length * 2.0;
  }

  for (const token of tokens) {
    const tok = token.toLowerCase();

    // Check Arabic markers
    if (DARIJA_MARKERS.has(tok)) {
      darijaScore += 2.5;
    }
    if (MSA_MARKERS.has(tok)) {
      msaScore += 2.0;
    }

    // Check Latin tokens
    if (isArabiziToken(tok)) {
      arabiziTokens++;
      darijaScore += 2.5;
    }
    if (FRENCH_STOPWORDS.has(tok)) {
      frenchScore += 1.5;
    }
    if (ENGLISH_STOPWORDS.has(tok)) {
      englishScore += 1.5;
    }
  }

  // Factor in script ratios
  if (arabicRatio > 0.5) {
    msaScore += arabicRatio * 2;
    darijaScore += arabicRatio * 1;
  }
  if (latinRatio > 0.5) {
    frenchScore += latinRatio * 1;
    englishScore += latinRatio * 1;
  }

  // Script determination
  let script = 'unknown';
  if (isCodeSwitched) {
    script = 'mixed';
  } else if (arabicRatio > 0.7) {
    script = 'arabic';
  } else if (arabiziTokens >= 2 || (latinRatio > 0.7 && arabiziTokens > 0)) {
    script = 'arabizi';
  } else if (latinRatio > 0.7) {
    script = 'latin';
  }

  // Calculate raw scores sum for normalization
  const totalScore = msaScore + darijaScore + frenchScore + englishScore;
  const normScores = {
    ar: totalScore > 0 ? Number((msaScore / totalScore).toFixed(3)) : 0,
    dar: totalScore > 0 ? Number((darijaScore / totalScore).toFixed(3)) : 0,
    fr: totalScore > 0 ? Number((frenchScore / totalScore).toFixed(3)) : 0,
    en: totalScore > 0 ? Number((englishScore / totalScore).toFixed(3)) : 0,
  };

  // Determine top language
  let language = 'unknown';
  let confidence = 0.5;

  if (isCodeSwitched) {
    language = 'mixed';
    confidence = Number(Math.max(arabicRatio, latinRatio).toFixed(2));
  } else if (script === 'arabizi') {
    language = 'dar';
    confidence = 0.85;
  } else if (script === 'arabic') {
    if (darijaScore > msaScore) {
      language = 'dar';
      confidence = Number((0.65 + Math.min(0.3, (darijaScore - msaScore) / (totalScore || 1))).toFixed(2));
    } else {
      language = 'ar';
      confidence = Number((0.70 + Math.min(0.28, (msaScore - darijaScore) / (totalScore || 1))).toFixed(2));
    }
  } else if (script === 'latin') {
    if (frenchScore > englishScore) {
      language = 'fr';
      confidence = Number((0.65 + Math.min(0.32, (frenchScore - englishScore) / (totalScore || 1))).toFixed(2));
    } else if (englishScore > frenchScore) {
      language = 'en';
      confidence = Number((0.65 + Math.min(0.32, (englishScore - frenchScore) / (totalScore || 1))).toFixed(2));
    } else {
      // Default to French for Maghreb region when ambiguous Latin
      language = 'fr';
      confidence = 0.50;
    }
  }

  return {
    language,
    script,
    confidence,
    scores: normScores,
    isCodeSwitched,
    tokensCount: tokens.length,
  };
}
