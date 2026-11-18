/**
 * Unified Dataset Schema v2.0 & 6-Tier Provenance Hierarchy
 * 
 * Provides strict validation and normalization for global and Algerian real estate records.
 * Enforces provenance separation to prevent AI-generated or synthetic labels from contaminating
 * golden evaluation benchmarks.
 */

// 6-Tier Provenance Hierarchy
export const PROVENANCE_TIERS = {
  TIER_1_REAL_VERIFIED: 'REAL_VERIFIED',             // Human-verified ground truth (eligible for golden benchmarks)
  TIER_2_SOURCE_ATTRIBUTED: 'SOURCE_ATTRIBUTED',     // Verbatim extraction from official source (KMZ, cadastral cadastre)
  TIER_3_AI_ASSISTED: 'AI_ASSISTED',                 // Machine-learning / weak-supervision generated (pending human review)
  TIER_4_SYNTHETIC_AUGMENTED: 'SYNTHETIC_AUGMENTED', // Controlled synthetic perturbations (training/stress tests only)
  TIER_5_UNVERIFIED: 'UNVERIFIED',                   // Raw uncurated scrape or external import
  TIER_6_CONFLICTING: 'CONFLICTING',                 // Multi-annotator disagreement or labeling function collision
};

// Canonical Property Types
export const CANONICAL_PROPERTY_TYPES = [
  'villa',
  'appartement',
  'terrain',
  'local_commercial',
  'hangar',
  'carcasse',
  'immeuble',
  'duplex',
  'studio',
  'ferme',
  'autre',
];

// Canonical Transaction Status
export const CANONICAL_TRANSACTION_STATUS = [
  'a_vendre',
  'a_louer',
  'vendu',
  'loue',
  'echange',
  'disponible',
];

// Canonical Deed Types (Algerian & International)
export const CANONICAL_DEED_TYPES = [
  'livret_foncier',         // دفتر عقاري
  'acte_notarie',           // عقد ملكية موثق
  'certificat_possession',  // شهادة حيازة
  'decision_attribution',   // قرار استفادة
  'papier_timbre',          // ورقة عرفية / تنازل
  'autre_titre',            // سند آخر
  'non_specifie',           // غير محدد
];

/**
 * Validates a listing record against the Unified Dataset Schema v2.0.
 *
 * @param {object} record - Listing object to validate
 * @returns {{ valid: boolean, errors: string[], warnings: string[], sanitized: object }}
 */
export function validateListingSchema(record) {
  const errors = [];
  const warnings = [];

  if (!record || typeof record !== 'object') {
    return {
      valid: false,
      errors: ['Record must be a non-null object'],
      warnings: [],
      sanitized: null,
    };
  }

  // 1. Mandatory Identity Fields
  const listing_id = String(record.listing_id || record.id || '').trim();
  if (!listing_id) {
    errors.push('Missing mandatory field: listing_id');
  }

  const source_system = String(record.source_system || 'terraflow_core').trim();

  // 2. Provenance Tier Validation
  let provenance_tier = record.provenance_tier;
  if (!provenance_tier) {
    provenance_tier = PROVENANCE_TIERS.TIER_5_UNVERIFIED;
    warnings.push(`Defaulted missing provenance_tier to ${PROVENANCE_TIERS.TIER_5_UNVERIFIED}`);
  } else if (!Object.values(PROVENANCE_TIERS).includes(provenance_tier)) {
    errors.push(`Invalid provenance_tier "${provenance_tier}". Must be one of: ${Object.values(PROVENANCE_TIERS).join(', ')}`);
  }

  // Provenance Guard: Cannot claim REAL_VERIFIED without verified_by metadata
  if (provenance_tier === PROVENANCE_TIERS.TIER_1_REAL_VERIFIED && !record.verified_by) {
    errors.push('Provenance violation: TIER_1_REAL_VERIFIED records require verified_by auditor ID and verification_date');
  }

  // 3. Location & Administrative Fields
  const country_iso = String(record.country_iso || 'DZ').toUpperCase().trim();
  let wilaya_code = record.wilaya_code ? String(record.wilaya_code).padStart(2, '0') : null;
  const wilaya_name_ar = record.wilaya_name_ar || null;
  const commune_name_ar = record.commune_name_ar || null;
  const neighborhood_canonical = record.neighborhood_canonical || null;

  let lat = null;
  let lon = null;
  if (record.lat != null && record.lat !== '') {
    lat = Number(record.lat);
    if (isNaN(lat) || lat < -90 || lat > 90) {
      errors.push(`Invalid latitude: ${record.lat}`);
      lat = null;
    }
  }
  if (record.lon != null && record.lon !== '') {
    lon = Number(record.lon);
    if (isNaN(lon) || lon < -180 || lon > 180) {
      errors.push(`Invalid longitude: ${record.lon}`);
      lon = null;
    }
  }

  // Geographic boundary check for Algeria
  if (country_iso === 'DZ' && lat != null && lon != null) {
    if (lat < 18.0 || lat > 38.0 || lon < -9.0 || lon > 12.5) {
      warnings.push(`Coordinates (${lat}, ${lon}) appear outside Algeria territorial bounds (18°N-38°N, 9°W-12.5°E)`);
    }
  }

  // 4. Property Attributes
  let property_type = record.property_type || 'autre';
  if (!CANONICAL_PROPERTY_TYPES.includes(property_type)) {
    warnings.push(`Non-standard property_type "${property_type}". Normalized to "autre"`);
    property_type = 'autre';
  }

  let transaction_status = record.transaction_status || 'disponible';
  if (!CANONICAL_TRANSACTION_STATUS.includes(transaction_status)) {
    warnings.push(`Non-standard transaction_status "${transaction_status}". Normalized to "disponible"`);
    transaction_status = 'disponible';
  }

  let area_m2 = null;
  if (record.area_m2 != null && record.area_m2 !== '') {
    area_m2 = Number(record.area_m2);
    if (isNaN(area_m2) || area_m2 <= 0) {
      warnings.push(`Invalid area_m2: ${record.area_m2}`);
      area_m2 = null;
    }
  }

  // 5. Financial Attributes
  let total_price = null;
  if (record.total_price != null && record.total_price !== '') {
    total_price = Number(record.total_price);
    if (isNaN(total_price) || total_price < 0) {
      warnings.push(`Invalid total_price: ${record.total_price}`);
      total_price = null;
    }
  }

  let price_per_m2 = null;
  if (record.price_per_m2 != null && record.price_per_m2 !== '') {
    price_per_m2 = Number(record.price_per_m2);
    if (isNaN(price_per_m2) || price_per_m2 < 0) {
      warnings.push(`Invalid price_per_m2: ${record.price_per_m2}`);
      price_per_m2 = null;
    }
  }

  const currency = String(record.currency || (country_iso === 'DZ' ? 'DZD' : 'USD')).toUpperCase();

  // 6. Legal & Cadastral Attributes
  let deed_type = record.deed_type || 'non_specifie';
  if (!CANONICAL_DEED_TYPES.includes(deed_type)) {
    warnings.push(`Non-standard deed_type "${deed_type}". Normalized to "non_specifie"`);
    deed_type = 'non_specifie';
  }

  // 7. Contact & Entity Attributes
  const parties = Array.isArray(record.parties) ? record.parties : [];
  const contacts = Array.isArray(record.contacts) ? record.contacts : [];
  const phone = record.phone ? String(record.phone).trim() : null;

  // 8. Text Fields
  const title = String(record.title || '').trim();
  const description_raw = String(record.description_raw || record.description || '').trim();
  const description_clean = String(record.description_clean || description_raw).trim();

  // Construct sanitized output
  const sanitized = {
    listing_id,
    source_system,
    source_record_id: record.source_record_id || null,
    provenance_tier,
    verified_by: record.verified_by || null,
    verification_date: record.verification_date || null,
    confidence_score: typeof record.confidence_score === 'number' ? record.confidence_score : 1.0,
    created_at: record.created_at || new Date().toISOString(),
    updated_at: new Date().toISOString(),
    location: {
      country_iso,
      wilaya_code,
      wilaya_name_ar,
      commune_name_ar,
      neighborhood_canonical,
      coordinates: (lat != null && lon != null) ? { lat, lon } : null,
      coordinate_precision_m: record.coordinate_precision_m || (lat != null ? 10 : null),
    },
    property: {
      property_type,
      property_subtype: record.property_subtype || null,
      area_m2,
      built_area_m2: record.built_area_m2 ? Number(record.built_area_m2) : null,
      facade_m: record.facade_m ? Number(record.facade_m) : null,
      floors: record.floors ? Number(record.floors) : null,
      rooms: record.rooms ? Number(record.rooms) : null,
      zoning_category: record.zoning_category || null,
    },
    legal: {
      deed_type,
      has_livret_foncier: Boolean(record.has_livret_foncier || deed_type === 'livret_foncier'),
      has_acte_notarie: Boolean(record.has_acte_notarie || deed_type === 'acte_notarie'),
      cadastral_section: record.cadastral_section || null,
      cadastral_lot: record.cadastral_lot || null,
    },
    financial: {
      transaction_status,
      currency,
      total_price,
      price_per_m2,
      price_note: record.price_note || null,
      negotiable: Boolean(record.negotiable),
    },
    parties,
    contacts,
    phone,
    text: {
      title,
      description_raw,
      description_clean,
      language: record.language || 'ar',
    },
    metadata: record.metadata || {},
  };

  return {
    valid: errors.length === 0,
    errors,
    warnings,
    sanitized: errors.length === 0 ? sanitized : null,
  };
}

/**
 * Creates a normalized listing conforming to Schema v2.0
 */
export function createStandardListing(data = {}) {
  const result = validateListingSchema({
    listing_id: data.listing_id || `LST-${Date.now()}-${Math.random().toString(36).substring(2, 7)}`,
    ...data,
  });

  if (!result.valid) {
    throw new Error(`Failed to create standard listing: ${result.errors.join('; ')}`);
  }

  return result.sanitized;
}
