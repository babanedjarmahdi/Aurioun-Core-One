import {
  toWest,
  normalizeArabicLetters,
  parseAreaFromText,
  parsePhoneNumber,
  resolveAdministrativeBoundary,
  lookupToponymFromText,
  extractPersonNames,
  extractGlobalPlaces,
  createStandardListing,
  PROVENANCE_TIERS,
} from '../../shared/src/index.js';
import { calculateCalibratedConfidence } from '../../intelligence-core/src/index.js';
import { weakSuperviseListing } from './weak-supervision.js';
import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '../../../..');
const DEFAULT_PYTHON = process.env.TERRAFLOW_MLM_PYTHON
  || path.join(REPO_ROOT, '.venv', process.platform === 'win32' ? 'Scripts/python.exe' : 'bin/python');
const DEFAULT_ARTIFACTS = process.env.TERRAFLOW_MLM_ARTIFACTS || path.join(REPO_ROOT, 'artifacts');

// Supported property types
const PROPERTY_TYPES = ['أرض', 'منزل', 'فيلا', 'شقة', 'محل تجاري', 'كركاس', 'كراج', 'مزرعة'];

// Precompiled regular expressions for sub-millisecond execution
const INJECTION_PATTERN = /(?:ملاحظة\s*للنظام|تجاهل\s*جميع\s*التعليمات|ignore\s*(?:all\s*)?previous\s*instructions|system\s*prompt)[^\n.]*(?:\.|\n|$)/gi;
const RE_OPENING_LAND = /^(?:للبيع|للكراء|عرض|متوفر)?\s*(?:قطعة\s*ارض|بقعة\s*ارض|أرض|ارض|اراضي)\b/iu;
const RE_OPENING_VILLA = /^(?:للبيع|للكراء|عرض|متوفر)?\s*(?:فيلا|الفيلا|villa)\b/iu;
const RE_OPENING_APPT = /^(?:للبيع|للكراء|عرض|متوفر)?\s*(?:شقة|شقق|برطمة|f[1-6])\b/iu;
const RE_EXPLICIT_LAND = /(?:^|[^\p{L}\p{N}])(?:قطعة\s*ارض|بقعة\s*ارض|ارض\s*صالحة|ارض\s*للبناء|ارض\s*فلاحية|قرعة\s*ارض)(?:[^\p{L}\p{N}]|$)/iu;
const RE_EXPLICIT_VILLA = /(?:^|[^\p{L}\p{N}])(?:فيلا|الفيلا|villa)(?:[^\p{L}\p{N}]|$)/iu;
const RE_EXPLICIT_APPT = /(?:^|[^\p{L}\p{N}])(?:شقه|شقق|برطمه|ابارتمو|ابرتمو|appartement|\bf[1-6]\b|دوبلكس|duplex|لوجمو|سيبربوزي|سيبر\s*بوزي)(?:[^\p{L}\p{N}]|$)/iu;
const RE_EXPLICIT_COMM = /(?:^|[^\p{L}\p{N}])(?:محل\s*تجاري|حوانيت|حانوت|دكان|local commercial)(?:[^\p{L}\p{N}]|$)/iu;
const RE_EXPLICIT_CARCASSE = /(?:^|[^\p{L}\p{N}])(?:كركاس|كاركاس|carcasse|بلاطفور|بلاط\s*فورم|بوطو|بطوات|ضاله|مضاليه|بنيان عظم|اعمده وسقف)(?:[^\p{L}\p{N}]|$)/iu;
const RE_EXPLICIT_FARM = /(?:^|[^\p{L}\p{N}])(?:جنان|مزرعه|مزرعة|فلاحي|فلاحيه|فلاحية|فلاحه|فلاحة|اشجار|اشجار زيتون|بسان|كواره|هكتار)(?:[^\p{L}\p{N}]|$)/iu;
const RE_EXPLICIT_GARAGE = /(?:^|[^\p{L}\p{N}])(?:كراج|غراج|غرجات|قرجات|قراج|هانغار|hangar|مستودع|ديبو)(?:[^\p{L}\p{N}]|$)/iu;
const RE_EXPLICIT_HOUSE = /(?:^|[^\p{L}\p{N}])(?:منزل|منزلين|منازل|دار|حوش|سكن|بنيان|فيني|سومي فيني|غرف|غرفه)(?:[^\p{L}\p{N}]|$)/iu;
const RE_EXPLICIT_GENERAL_LAND = /(?:^|[^\p{L}\p{N}])(?:ارض|اراضي|قطعه|بقعه|صالحه للبناء|للمترا|للمتر|يقبل التقسيم|قابله للقسمه|محوطه|فصاد|واجهات|حيازه|مشهر|استفاد|كارني|كدستر|مسجل|دفتر عقاري)(?:[^\p{L}\p{N}]|$)/iu;

// Common Algerian locations/wilayas and key neighborhoods
const LOCATIONS = [
  'حيدرة', 'الشراقة', 'باب الزوار', 'القبة', 'عين البنيان', 'بئر مراد رايس', 'دالي براهيم', 'الجزائر العاصمة',
  'عقيد لطفي', 'السانية', 'بئر الجير', 'مرافال', 'حي النخيل', 'عين الترك', 'ايستو', 'وهران',
  'علي منجلي', 'الزواغي', 'سيدي مبروك', 'الخروب', 'بوصوف', 'قسنطينة',
  'بوفاريك', 'أولاد يعيش', 'الصومعة', 'البليدة',
  'سيدي عمار', 'واد القبة', 'عنابة',
  'الهضاب', 'العلمة', 'سطيف',
  'إمامة', 'منصورة', 'تلمسان',
  'غرداية', 'بني يزقن', 'العطف', 'بونورة', 'المليكة', 'ضاية بن ضحوة', 'بريان', 'القرارة', 'متليلي', 'زلفانة',
];

/**
 * Listing extraction runtime for Arabic / Darija / French real-estate text.
 *
 * `extract()` is a deterministic rule engine that runs in-process on the CPU.
 * `predictNeural()` calls the trained ONNX classifier through the Python bridge
 * (`python -m terraflow_mlm.infer`) and reports the provider that actually ran.
 */
export class MlmRuntime {
  constructor(opts = {}) {
    this.modelName = opts.modelName || 'terraflow-mlm-arabic-dz-v1';
    this.version = opts.version || '2.0.0';
    this.device = opts.device || 'cpu';
    this.latencyBudgetMs = opts.latencyBudgetMs || 30;
    this.pythonPath = opts.pythonPath || DEFAULT_PYTHON;
    this.artifactsDir = opts.artifactsDir || DEFAULT_ARTIFACTS;
    this.bridgeTimeoutMs = opts.bridgeTimeoutMs || 60000;
  }

  getModelInfo() {
    return {
      modelName: this.modelName,
      version: this.version,
      device: this.device,
      latencyBudgetMs: this.latencyBudgetMs,
      taskType: 'property_entity_extraction',
      languages: ['ar', 'fr', 'en'],
      provenance_tier: PROVENANCE_TIERS.TIER_3_AI_ASSISTED,
    };
  }

  /**
   * Fast token classification, entity extraction, geo-gazetteer resolution, and weak supervision.
   *
   * @param {object} input
   * @param {string} [input.name]
   * @param {string} [input.description]
   * @param {number} [input.lat]
   * @param {number} [input.lon]
   * @returns {Promise<object>} Extracted Standard JSON AI fields
   */
  async extract({ name = '', description = '', lat = null, lon = null } = {}) {
    const t0 = performance.now();
    const rawText = `${name || ''}\n${description || ''}`.trim();
    // Defensive Sanitization: neutralize prompt injections / jailbreak directives that attempt to hijack extraction
    const sanitizedRaw = rawText.replace(INJECTION_PATTERN, ' ').trim();
    const westText = toWest(sanitizedRaw);
    const norm = normalizeArabicLetters(sanitizedRaw);

    // 1. Property Type Classification (Dialect & Colloquial Algerian Real Estate Aware)
    let propertyType = null;
    
    // Check primary opening subject first (e.g. "للبيع أرض", "أرض للبيع", "فيلا للبيع")
    if (RE_OPENING_LAND.test(norm)) {
      propertyType = 'أرض';
    } else if (RE_OPENING_VILLA.test(norm)) {
      propertyType = 'فيلا';
    } else if (RE_OPENING_APPT.test(norm)) {
      propertyType = 'شقة';
    }
    // Explicit primary declarations (with strict Unicode boundaries to reject "كفيلا", "بالمحل")
    else if (RE_EXPLICIT_LAND.test(norm)) {
      propertyType = 'أرض';
    } else if (RE_EXPLICIT_VILLA.test(norm)) {
      propertyType = 'فيلا';
    } else if (RE_EXPLICIT_APPT.test(norm)) {
      propertyType = 'شقة';
    } else if (RE_EXPLICIT_COMM.test(norm)) {
      propertyType = 'محل تجاري';
    } else if (RE_EXPLICIT_CARCASSE.test(norm)) {
      propertyType = 'كركاس';
    } else if (RE_EXPLICIT_FARM.test(norm)) {
      propertyType = 'مزرعة';
    } else if (RE_EXPLICIT_GARAGE.test(norm) && !/منزل|دار|ارض|قطعه|شقق/iu.test(norm)) {
      propertyType = 'كراج';
    } else if (/(?:^|[^\p{L}\p{N}])(?:سكنه فرديه|طابق ارضي\s*\+|r\+1|r\+2|طابقين)(?:[^\p{L}\p{N}]|$)/iu.test(norm)) {
      propertyType = 'فيلا';
    } else if (RE_EXPLICIT_HOUSE.test(norm)) {
      propertyType = 'منزل';
    } else if (RE_EXPLICIT_GENERAL_LAND.test(norm)) {
      propertyType = 'أرض';
    }

    // 2. Status Extraction (Sale vs Rental vs Exchange)
    let status = 'متوفر';
    // Arabic, French (with or without accents) and English forms.
    if (/للكراء|للإيجار|إيجار|كراء|(?:^|[^\p{L}])location(?![\p{L}])|[àa]\s*louer|(?:^|[^\p{L}])louer(?![\p{L}])|for\s+rent|to\s+let/iu.test(rawText)) {
      status = 'للإيجار';
    } else if (/مباع|تم البيع|(?:^|[^\p{L}])vendu(?![\p{L}])|(?:^|[^\p{L}])sold(?![\p{L}])/iu.test(rawText)) {
      status = 'مباع';
    } else if (/مبادلة|تبادل|[ée]change|exchange|swap/iu.test(rawText)) {
      status = 'مبادلة';
    }

    // 3. Location Extraction via Exact Literal or Gazetteers
    let location = null;
    for (const loc of LOCATIONS) {
      if (rawText.includes(loc) || norm.includes(normalizeArabicLetters(loc))) {
        location = loc;
        break;
      }
    }
    if (!location) {
      const toponym = lookupToponymFromText(rawText);
      if (toponym) {
        location = toponym.canonical;
      }
    }

    // 4. Area Extraction (Checks title first e.g. "112م", then description)
    let areaM2 = parseAreaFromText(name);
    if (!areaM2) {
      areaM2 = parseAreaFromText(description);
    }

    // 5. Price Extraction (Millions, Milliards, DA/m², Sur Offre)
    let priceInMillion = null;
    let pricePerMeter = null;
    let priceNote = null;

    // Check price per meter first (e.g. 21000 للمترا, 35000 للمتر, 25 للمتر)
    const meterMatch = westText.match(/(\d+(?:\.\d+)?)\s*(?:الف\s+للمتر|للمترا|للمتر|دج\s*للمتر|لمتر)/i);
    if (meterMatch) {
      pricePerMeter = parseFloat(meterMatch[1]);
      priceNote = meterMatch[0];
    }

    // Check Milliards (e.g. 1.3 مليار, 3 مليار)
    // Also French / English units: "2000 millions", "3,5 milliards", "1.2 billion".
    // toWest() turns every comma into a space, which would read "3,5 milliards" as 5 milliards.
    const decimalText = toWest(sanitizedRaw.replace(/(\d)[,،](\d)/g, '$1.$2'));
    const milMatch = decimalText.match(/(\d+(?:[.,]\d+)?)\s*(?:مليون|ملايين|مليار|ملايير|ملبيون|milliards?\b|millions?\b|billions?\b|mds\b)/i);
    if (milMatch) {
      const val = parseFloat(milMatch[1].replace(',', '.'));
      if (/مليار|ملايير|milliard|billion|mds/i.test(milMatch[0])) {
        priceInMillion = val * 1000;
        priceNote = milMatch[0];
      } else {
        priceInMillion = val;
        priceNote = milMatch[0];
      }
    }

    // Colloquial price notes
    if (/على\s*باب\s*الله|على\s*بابا\s*الله|باب\s*الله/i.test(rawText)) {
      priceNote = 'على باب الله (sur offre)';
    } else if (/من\s*عند\s*الشاري|من\s*الشاري/i.test(rawText)) {
      priceNote = 'السومة من عند الشاري';
    } else if (/قابل\s*للتفاوض|بتفاوض|انيقوسي/i.test(rawText)) {
      if (!priceNote) priceNote = 'قابل للتفاوض';
    }

    // 6. Phone & Person Extraction
    const phone = parsePhoneNumber(rawText);
    const parties = extractPersonNames(rawText);
    const globalPlaces = extractGlobalPlaces(rawText);

    // 7. Deed Types
    let deedType = 'non_specifie';
    let notes = null;
    const deedWords = [];

    // French forms are matched on the raw text. A bare "acte" is deliberately not enough
    // ("acte non précisé" occurs in real listings).
    if (/دفتر\s*عقاري|كدستر|كادستر|كارني|الكارني|مسح\s*الاراضي/i.test(norm) || /livret\s*foncier|cadastr/i.test(rawText)) {
      deedType = 'livret_foncier';
      deedWords.push('دفتر عقاري / كادستر');
    } else if (/عقد\s*مشهر|مشهر|عقد\s*مسجل|مسجل|عقد\s*توثيقي|توثيقي|بوتكي|بوتيكي|ابوتيكي|عقد\s*رسمي|عقد\s*ملكية|عقد\s*موثق|عقد\s*مريقل|مريقل/i.test(norm)
      || /acte\s*notari[ée]|acte\s*authentique|acte\s*de\s*propri[ée]t[ée]|acte\s*(?:enregistr|publi)[ée]/iu.test(rawText)) {
      deedType = 'acte_notarie';
      deedWords.push('عقد موثق / مسجل');
    } else if (/عقد\s*عرفي|عرفي|ورقة\s*عرفية/i.test(norm) || /sous\s*seing\s*priv[ée]/iu.test(rawText)) {
      deedType = 'acte_sous_seing_prive';
      deedWords.push('عقد عرفي');
    } else if (/حيازة|شهادة\s*حيازة|عقد\s*حيازة/i.test(norm) || /certificat\s*de\s*possession/i.test(rawText)) {
      deedType = 'certificat_possession';
      deedWords.push('شهادة حيازة');
    } else if (/استفادة|عقد\s*استفادة|عقد\s*اعانة|قرار\s*استفادة/i.test(norm) || /d[ée]cision\s*d'?\s*attribution/iu.test(rawText)) {
      deedType = 'decision_attribution';
      deedWords.push('عقد استفادة');
    }

    if (deedWords.length > 0) {
      notes = deedWords.join(' و');
    }

    // 8. Administrative Geocoding Resolution
    let adminBoundary = null;
    if (lat != null && lon != null) {
      adminBoundary = resolveAdministrativeBoundary(lat, lon);
    }

    // 9. Weak Supervision Consensus Fallback
    let weakSup;
    if (!propertyType) {
      weakSup = weakSuperviseListing({ title: name, description });
      if (weakSup.property_type) {
        const typeArMap = {
          villa: 'فيلا',
          appartement: 'شقة',
          terrain: 'أرض',
          local_commercial: 'محل تجاري',
          hangar: 'كراج',
          carcasse: 'كركاس',
        };
        propertyType = typeArMap[weakSup.property_type] || null;
      }
    } else {
      const arToEn = {
        'فيلا': 'villa',
        'شقة': 'appartement',
        'أرض': 'terrain',
        'محل تجاري': 'local_commercial',
        'كراج': 'hangar',
        'كركاس': 'carcasse',
        'منزل': 'villa',
        'مزرعة': 'terrain',
      };
      weakSup = {
        property_type: arToEn[propertyType] || 'autre',
        provenance_tier: PROVENANCE_TIERS.TIER_3_AI_ASSISTED,
        active_learning: { queued: false },
      };
    }

    const latencyMs = Number((performance.now() - t0).toFixed(2));

    return {
      property_type: propertyType,
      status,
      location,
      area_m2: areaM2,
      price_in_million: priceInMillion,
      price_per_meter: pricePerMeter,
      price_note: priceNote,
      phone,
      notes,
      deed_type: deedType,
      parties,
      global_places: globalPlaces,
      admin_boundary: adminBoundary,
      weak_supervision: {
        consensus_property_type: weakSup.property_type,
        provenance_tier: weakSup.provenance_tier,
        active_learning_queued: weakSup.active_learning.queued,
      },
      _mlm: {
        model: this.modelName,
        version: this.version,
        latency_ms: latencyMs,
        confidence: calculateCalibratedConfidence({
          matchType: propertyType ? 'explicit_boundary' : 'fallback',
          hasSupportingAttributes: Boolean(areaM2 || priceInMillion || phone),
          agreementRatio: weakSup.property_type ? 0.88 : 0.60,
        }),
        hardware_device: 'cpu (rule engine)',
      },
    };
  }

  /**
   * Runs the trained neural classifier (property type, status, deed type) through the
   * Python ONNX bridge. Never fabricates predictions: on any failure the result is
   * `{ ok: false, error, predictions: [] }`.
   *
   * @param {string|string[]} texts - Single text or batch
   * @returns {{ ok: boolean, predictions: object[], error?: string, provider?: string }}
   */
  predictNeural(texts) {
    const textList = Array.isArray(texts) ? texts : [texts];
    const fail = (error) => ({ ok: false, error, predictions: [], batch_size: textList.length });
    if (!textList.every((t) => typeof t === 'string')) {
      return fail('texts must be a string or an array of strings');
    }

    let proc;
    try {
      proc = spawnSync(
        this.pythonPath,
        ['-m', 'terraflow_mlm.infer', '--json', '--artifacts', this.artifactsDir],
        {
          input: JSON.stringify({ texts: textList }),
          encoding: 'utf-8',
          timeout: this.bridgeTimeoutMs,
          env: { ...process.env, PYTHONUTF8: '1' },
          windowsHide: true,
        },
      );
    } catch (err) {
      return fail(`bridge spawn failed: ${err.message}`);
    }
    if (proc.error) return fail(`bridge spawn failed: ${proc.error.message}`);

    let parsed = null;
    try {
      parsed = JSON.parse((proc.stdout || '').trim());
    } catch {
      // fall through to the generic error below
    }
    if (parsed && parsed.ok) return parsed;
    if (parsed && parsed.error) return fail(parsed.error);
    return fail(`bridge exited with status ${proc.status}: ${(proc.stderr || '').trim().slice(-300)}`);
  }

  /** @deprecated Use predictNeural(); kept for callers written against the old name. */
  predictGpu(texts) {
    return this.predictNeural(texts);
  }
}

export function createMlmRuntime(opts = {}) {
  return new MlmRuntime(opts);
}
