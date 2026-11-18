/**
 * Global Toponyms, Country Codes, and Multilingual Name Recognizer
 * Conforming to GeoNames ISO standards and Wikidata entity patterns.
 */

export const GLOBAL_COUNTRIES = [
  { iso: 'DZ', name_en: 'Algeria', name_ar: 'الجزائر', name_fr: 'Algérie', currency: 'DZD', aliases: ['دولة الجزائر', 'الجمهورية الجزائرية'] },
  { iso: 'FR', name_en: 'France', name_ar: 'فرنسا', name_fr: 'France', currency: 'EUR', aliases: ['الجمهورية الفرنسية'] },
  { iso: 'AE', name_en: 'United Arab Emirates', name_ar: 'الإمارات العربية المتحدة', name_fr: 'Émirats arabes unis', currency: 'AED', aliases: ['الإمارات', 'دولة الإمارات', 'دبي وأبوظبي', 'UAE'] },
  { iso: 'SA', name_en: 'Saudi Arabia', name_ar: 'المملكة العربية السعودية', name_fr: 'Arabie saoudite', currency: 'SAR', aliases: ['السعودية', 'بلاد الحرمين', 'KSA'] },
  { iso: 'QA', name_en: 'Qatar', name_ar: 'قطر', name_fr: 'Qatar', currency: 'QAR', aliases: ['دولة قطر'] },
  { iso: 'EG', name_en: 'Egypt', name_ar: 'مصر', name_fr: 'Égypte', currency: 'EGP', aliases: ['جمهورية مصر', 'أم الدنيا'] },
  { iso: 'TN', name_en: 'Tunisia', name_ar: 'تونس', name_fr: 'Tunisie', currency: 'TND', aliases: ['الجمهورية التونسية'] },
  { iso: 'MA', name_en: 'Morocco', name_ar: 'المغرب', name_fr: 'Maroc', currency: 'MAD', aliases: ['المملكة المغربية', 'مراكش'] },
  { iso: 'GB', name_en: 'United Kingdom', name_ar: 'المملكة المتحدة', name_fr: 'Royaume-Uni', currency: 'GBP', aliases: ['بريطانيا', 'إنجلترا', 'UK'] },
  { iso: 'US', name_en: 'United States', name_ar: 'الولايات المتحدة الأمريكية', name_fr: 'États-Unis', currency: 'USD', aliases: ['أمريكا', 'أميركا', 'USA', 'US'] },
  { iso: 'CA', name_en: 'Canada', name_ar: 'كندا', name_fr: 'Canada', currency: 'CAD', aliases: [] },
  { iso: 'TR', name_en: 'Turkey', name_ar: 'تركيا', name_fr: 'Turquie', currency: 'TRY', aliases: ['الجمهورية التركية'] },
  { iso: 'ES', name_en: 'Spain', name_ar: 'إسبانيا', name_fr: 'Espagne', currency: 'EUR', aliases: ['اسبانيا'] },
  { iso: 'IT', name_en: 'Italy', name_ar: 'إيطاليا', name_fr: 'Italie', currency: 'EUR', aliases: ['ايطاليا'] },
  { iso: 'DE', name_en: 'Germany', name_ar: 'ألمانيا', name_fr: 'Allemagne', currency: 'EUR', aliases: ['المانيا'] },
];

export const GLOBAL_MAJOR_CITIES = [
  // Europe
  { name_en: 'Paris', name_ar: 'باريس', country_iso: 'FR', lat: 48.8566, lon: 2.3522 },
  { name_en: 'Marseille', name_ar: 'مارسيليا', country_iso: 'FR', lat: 43.2965, lon: 5.3698 },
  { name_en: 'Lyon', name_ar: 'ليون', country_iso: 'FR', lat: 45.7640, lon: 4.8357 },
  { name_en: 'London', name_ar: 'لندن', country_iso: 'GB', lat: 51.5074, lon: -0.1278 },
  { name_en: 'Madrid', name_ar: 'مدريد', country_iso: 'ES', lat: 40.4168, lon: -3.7038 },
  { name_en: 'Barcelona', name_ar: 'برشلونة', country_iso: 'ES', lat: 41.3851, lon: 2.1734 },
  { name_en: 'Rome', name_ar: 'روما', country_iso: 'IT', lat: 41.9028, lon: 12.4964 },
  { name_en: 'Berlin', name_ar: 'برلين', country_iso: 'DE', lat: 52.5200, lon: 13.4050 },

  // Middle East & North Africa
  { name_en: 'Dubai', name_ar: 'دبي', country_iso: 'AE', lat: 25.2048, lon: 55.2708 },
  { name_en: 'Abu Dhabi', name_ar: 'أبو ظبي', country_iso: 'AE', lat: 24.4539, lon: 54.3773 },
  { name_en: 'Riyadh', name_ar: 'الرياض', country_iso: 'SA', lat: 24.7136, lon: 46.6753 },
  { name_en: 'Jeddah', name_ar: 'جدة', country_iso: 'SA', lat: 21.4858, lon: 39.1925 },
  { name_en: 'Doha', name_ar: 'الدوحة', country_iso: 'QA', lat: 25.2854, lon: 51.5310 },
  { name_en: 'Cairo', name_ar: 'القاهرة', country_iso: 'EG', lat: 30.0444, lon: 31.2357 },
  { name_en: 'Tunis', name_ar: 'تونس', country_iso: 'TN', lat: 36.8065, lon: 10.1815 },
  { name_en: 'Casablanca', name_ar: 'الدار البيضاء', country_iso: 'MA', lat: 33.5731, lon: -7.5898 },
  { name_en: 'Istanbul', name_ar: 'إسطنبول', country_iso: 'TR', lat: 41.0082, lon: 28.9784 },

  // North America
  { name_en: 'New York', name_ar: 'نيويورك', country_iso: 'US', lat: 40.7128, lon: -74.0060 },
  { name_en: 'Montreal', name_ar: 'مونتريال', country_iso: 'CA', lat: 45.5017, lon: -73.5673 },
];

// Precompiled pattern cache for global countries and cities
const PRECOMPILED_COUNTRIES = GLOBAL_COUNTRIES.map((c) => ({
  ...c,
  name_en_lower: c.name_en.toLowerCase(),
  name_fr_lower: c.name_fr.toLowerCase(),
}));

const PRECOMPILED_CITIES = GLOBAL_MAJOR_CITIES.map((city) => ({
  ...city,
  name_en_lower: city.name_en.toLowerCase(),
}));

// Lyon ('ليون') collision guard:
// In Algerian and Arabic real estate listings, 'مليون' (million), 'بليون' (billion), and 'ملايين'
// are ubiquitous currency terms that contain 'ليون' as a contiguous substring.
// We enforce strict Unicode word boundary: preceding and succeeding characters must NOT be letters or numbers.
// This strictly rejects 'مليون' (preceding letter 'م') while correctly matching standalone 'ليون' (e.g. 'في ليون', 'مدينة ليون').
const LYON_REGEX = /(?:^|[^\p{L}\p{N}])ليون(?:[^\p{L}\p{N}]|$)/u;

/**
 * Honorific prefixes and patronymics in Arabic and French
 */
const PERSON_PREFIXES_AR = [
  'الحاج', 'حاج', 'الحاجة', 'الشيخ', 'شيخ', 'السيد', 'سيد', 'الأستاذ', 'أستاذ',
  'الدكتور', 'دكتور', 'المهندس', 'مهندس', 'سي', 'عمي', 'خالي', 'الموثق', 'موثق',
  'الوكيل', 'وكيل', 'السمسار', 'سمسار', 'صاحب الارض', 'صاحب الأرض', 'مع', 'المالك',
];

const PERSON_PATRONYMICS_AR = [
  'بن', 'ابن', 'بو', 'ابو', 'أبو', 'ولد', 'آت', 'أيت', 'ايت',
];

const PERSON_PREFIX_PATTERN = `(?:^|[\\s/،,])(?:الاتصال بـ|للاتصال بـ|باسم|بإسم|لصالح)?\\s*(${PERSON_PREFIXES_AR.join('|')})\\s+([\\u0621-\\u064A]{2,15}(?:\\s+(?:${PERSON_PATRONYMICS_AR.join('|')})?\\s*[\\u0621-\\u064A]{2,15}){1,3})`;
const CONTACT_LINE_PATTERN = /(?:^|[\n\r])([^\d\n\r]{3,35})\s*(?:[:/|\-]\s*|\n|\r)\s*(?:(?:0|\+213|00213)[.\s-]*(?:5|6|7|9)(?:[.\s-]*\d){8})/g;
const CONTACT_LINE_AFTER_PATTERN = /(?:(?:0|\+213|00213)[.\s-]*(?:5|6|7|9)(?:[.\s-]*\d){8})\s*(?:[:/|\-]\s*|\s+)([^\d\n\r]{3,35})/g;

/**
 * Extracts person names from unstructured real estate text using rule-based patronymics
 * and gazetteer patterns.
 *
 * @param {string} text
 * @returns {Array<{ name: string, role: string, confidence: number }>}
 */
export function extractPersonNames(text) {
  if (!text || typeof text !== 'string') return [];

  const found = [];
  const normalized = text.replace(/[\r\n]+/g, ' ');

  // 1. Match Person with Honorific Prefix (e.g. "الحاج سعيد صلاح الدين", "مع رضوان شقبقب")
  const prefixRegex = new RegExp(PERSON_PREFIX_PATTERN, 'g');

  let match;
  while ((match = prefixRegex.exec(normalized)) !== null) {
    const honorific = match[1].trim();
    const fullName = match[2].trim();
    if (fullName.length > 3 && !/للبيع|للكراء|عقد|دفتر|متر|مليون|مليار|شارع|فصاد|واجهة/.test(fullName)) {
      found.push({
        name: `${honorific} ${fullName}`,
        clean_name: fullName,
        role: /موثق/.test(honorific) ? 'NOTARY' : (/وكيل|سمسار/.test(honorific) ? 'BROKER' : 'OWNER_OR_CONTACT'),
        confidence: 0.92,
      });
    }
  }

  // 2. Match Explicit Broker / Contact Tag lines (e.g. "بافولولو بشير", "برنوص عمر", "زكرياء مراد")
  // Common pattern in listings: 2-3 Arabic words preceding or following a phone number
  const checkAndAddName = (raw) => {
    const rawName = raw.trim().replace(/^[-*•/:\s]+|[-*•/:\s]+$/g, '');
    if (
      rawName.length >= 4 &&
      rawName.length <= 30 &&
      !/أرض|ارض|منزل|فيلا|شقة|محل|كراج|غراج|كركاس|للبيع|للكراء|السعر|عقد|متر|كادستر|كدستر|طالب|المساحة|فصاد|واجهة|مريقل|مسجل|عرفي|بوتكي|هاتف|وتساب|واتساب|المالك/i.test(rawName)
    ) {
      if (!found.some(f => f.clean_name === rawName)) {
        found.push({
          name: rawName,
          clean_name: rawName,
          role: 'CONTACT_PERSON',
          confidence: 0.88,
        });
      }
    }
  };

  const contactLineRegex = new RegExp(CONTACT_LINE_PATTERN.source, 'g');
  while ((match = contactLineRegex.exec(text)) !== null) {
    checkAndAddName(match[1]);
  }

  const contactAfterRegex = new RegExp(CONTACT_LINE_AFTER_PATTERN.source, 'g');
  while ((match = contactAfterRegex.exec(text)) !== null) {
    checkAndAddName(match[1]);
  }

  return found;
}

/**
 * Identifies international place names and countries mentioned in text.
 *
 * @param {string} text
 * @returns {Array<{ name: string, type: 'COUNTRY' | 'CITY', country_iso: string, confidence: number }>}
 */
export function extractGlobalPlaces(text) {
  if (!text || typeof text !== 'string') return [];

  const places = [];
  const lowerText = text.toLowerCase();

  // Check countries
  for (const c of PRECOMPILED_COUNTRIES) {
    const matchesName =
      text.includes(c.name_ar) ||
      lowerText.includes(c.name_en_lower) ||
      lowerText.includes(c.name_fr_lower) ||
      (c.aliases && c.aliases.some(a => text.includes(a)));

    if (matchesName) {
      places.push({
        name: c.name_ar,
        type: 'COUNTRY',
        country_iso: c.iso,
        currency: c.currency,
        confidence: 0.95,
      });
    }
  }

  // Check major global cities
  for (const city of PRECOMPILED_CITIES) {
    let matched = false;

    if (city.name_en === 'Lyon') {
      // Lyon ('ليون') collision guard:
      // Fast pre-filter with includes('ليون'), followed by strict Unicode boundary validation
      if (text.includes('ليون') && LYON_REGEX.test(text)) {
        matched = true;
      }
    } else if (text.includes(city.name_ar)) {
      matched = true;
    }

    if (!matched && city.name_en.length > 3 && lowerText.includes(city.name_en_lower)) {
      matched = true;
    }

    if (matched) {
      places.push({
        name: city.name_ar,
        type: 'CITY',
        country_iso: city.country_iso,
        lat: city.lat,
        lon: city.lon,
        confidence: 0.92,
      });
    }
  }

  return places;
}
