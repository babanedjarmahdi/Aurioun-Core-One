/**
 * Universal Language Foundation — Domain-Agnostic Quantity & Measurement Parser
 *
 * Extracts and normalizes structured quantities (areas, lengths, currencies, volumes)
 * from multilingual text without domain bias.
 */

import { toWest } from './normalizer.js';

/**
 * Extracts dimension products (e.g., "10x40", "12*15", "14 م على 14").
 *
 * @param {string} text
 * @returns {Array<{ type: 'area_dimension', width: number, length: number, standardValue: number, unit: 'm2', raw: string }>}
 */
export function extractDimensionProducts(text) {
  if (!text) return [];
  const normalized = toWest(text);
  const results = [];

  const dimRegex = /(\d+(?:\.\d+)?)\s*(?:[*xX]|م?\s*على\s*)\s*(\d+(?:\.\d+)?)/g;
  let match;
  while ((match = dimRegex.exec(normalized)) !== null) {
    const w = parseFloat(match[1]);
    const l = parseFloat(match[2]);
    if (w > 0 && l > 0 && w <= 50000 && l <= 50000) {
      results.push({
        type: 'area_dimension',
        width: w,
        length: l,
        standardValue: Math.round(w * l * 100) / 100,
        unit: 'm2',
        raw: match[0],
      });
    }
  }

  return results;
}

/**
 * Extracts surface areas with units (e.g., "240m²", "150 م2", "2.5 hectare", "5 هكتار").
 *
 * @param {string} text
 * @returns {Array<{ type: 'area', value: number, standardValue: number, unit: string, standardUnit: 'm2', raw: string }>}
 */
export function extractSurfaceAreas(text) {
  if (!text) return [];
  const normalized = toWest(text);
  const results = [];

  // 1. Hectares / هكتار
  const haRegex = /(\d+(?:\.\d+)?)\s*(?:هكتار|hectares?|ha)(?=$|[^\p{L}\p{N}])/gui;
  let m;
  while ((m = haRegex.exec(normalized)) !== null) {
    const val = parseFloat(m[1]);
    results.push({
      type: 'area',
      value: val,
      standardValue: Math.round(val * 10000), // 1 ha = 10,000 m²
      unit: 'hectare',
      standardUnit: 'm2',
      raw: m[0],
    });
  }

  // 2. Square meters / م² / م2 / متر مربع
  const sqRegex = /(\d+(?:\.\d+)?)\s*(?:م²|م2|متر\s*مربع|m²|m2|sqm)(?=$|[^\p{L}\p{N}])/gui;
  while ((m = sqRegex.exec(normalized)) !== null) {
    const val = parseFloat(m[1]);
    results.push({
      type: 'area',
      value: val,
      standardValue: Math.round(val),
      unit: 'm2',
      standardUnit: 'm2',
      raw: m[0],
    });
  }

  return results;
}

/**
 * Extracts monetary / financial amounts (e.g., "35000000 DZD", "3.5 milliards", "450 millions", "5000 €").
 *
 * @param {string} text
 * @returns {Array<{ type: 'currency', value: number, standardValue: number, currency: string, raw: string }>}
 */
export function extractCurrencies(text) {
  if (!text) return [];
  const normalized = toWest(text);
  const results = [];

  // North African Maghreb & Algerian currency multipliers
  // 1 milliard centimes = 10,000,000 DZD
  // 1 million centimes = 10,000 DZD
  const dzdMultiplierRegex = /(\d+(?:\.\d+)?)\s*(ملايير|مليار|milliards?|ملايين|مليون|millions?)\s*(?:سنتيم|centimes?)?(?=$|[^\p{L}\p{N}])/gui;
  let m;
  while ((m = dzdMultiplierRegex.exec(normalized)) !== null) {
    const num = parseFloat(m[1]);
    const scale = m[2].toLowerCase();
    const isMilliard = /ملايير|مليار|milliard/i.test(scale);
    const multiplier = isMilliard ? 10000000 : 10000; // in DZD (centimes scale)
    results.push({
      type: 'currency',
      value: num,
      standardValue: Math.round(num * multiplier),
      currency: 'DZD',
      scale: isMilliard ? 'milliard_centimes' : 'million_centimes',
      raw: m[0],
    });
  }

  // International currencies: EUR, USD, GBP, DZD (exact)
  const intlCurrencyRegex = /(\d+(?:\.\d+)?)\s*(?:€|\$|£|EUR|USD|GBP|DZD|DA|دج)(?=$|[^\p{L}\p{N}])/gui;
  while ((m = intlCurrencyRegex.exec(normalized)) !== null) {
    const num = parseFloat(m[1]);
    const rawMatch = m[0];
    let curr = 'DZD';
    if (/€|EUR/i.test(rawMatch)) curr = 'EUR';
    else if (/\$|USD/i.test(rawMatch)) curr = 'USD';
    else if (/£|GBP/i.test(rawMatch)) curr = 'GBP';

    results.push({
      type: 'currency',
      value: num,
      standardValue: num,
      currency: curr,
      raw: rawMatch,
    });
  }

  return results;
}

/**
 * Universal extractor combining all quantity extractors.
 *
 * @param {string} text
 * @returns {{ areas: any[], dimensions: any[], currencies: any[] }}
 */
export function extractQuantities(text) {
  return {
    areas: extractSurfaceAreas(text),
    dimensions: extractDimensionProducts(text),
    currencies: extractCurrencies(text),
  };
}
