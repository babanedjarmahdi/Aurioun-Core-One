/**
 * Weak Supervision & Programmatic Labeling Engine (Snorkel Paradigm)
 * 
 * Generates high-accuracy probabilistic training labels from noisy multi-heuristic Labeling Functions (LFs).
 * Automatically isolates ambiguous or conflicting records and routes them to the Active Learning Queue.
 */

import { PROVENANCE_TIERS } from '../../shared/src/index.js';

export const ABSTAIN = -1;

// --- Property Type Labeling Functions ---
export const PROPERTY_TYPE_MAP = {
  villa: 0,
  appartement: 1,
  terrain: 2,
  local_commercial: 3,
  hangar: 4,
  carcasse: 5,
  autre: 6,
};

export const REVERSE_PROPERTY_TYPE_MAP = Object.entries(PROPERTY_TYPE_MAP).reduce((acc, [k, v]) => {
  acc[v] = k;
  return acc;
}, {});

export const PROPERTY_TYPE_LFS = [
  {
    name: 'lf_villa_keywords',
    weight: 0.92,
    fn: (text) => (/(?:^|[^\p{L}\p{N}])(?:فيلا|villa|طابقين|r\+1|r\+2|طابق أرضي \+|منزل|منزلين|منازل|حوش|سكنة فردية|سكن)(?:[^\p{L}\p{N}]|$)/iu.test(text) ? PROPERTY_TYPE_MAP.villa : ABSTAIN),
  },
  {
    name: 'lf_appartement_keywords',
    weight: 0.94,
    fn: (text) => (/(?:^|[^\p{L}\p{N}])(?:شقة|شقق|appartement|\bf[1-6]\b|لوجمو|برطمة|ابارتمو|ابرتمو|f[1-6]|دوپلكس|دوبلكس|duplex|سيبربوزي|سيبر بوزي)(?:[^\p{L}\p{N}]|$)/iu.test(text) ? PROPERTY_TYPE_MAP.appartement : ABSTAIN),
  },
  {
    name: 'lf_terrain_keywords',
    weight: 0.95,
    fn: (text) => (/(?:^|[^\p{L}\p{N}])(?:قطعة أرض|قطعة ارض|بقعة أرض|بقعة ارض|أرض صالحة|ارض صالحة|أرض فلاحية|ارض فلاحية|terrain|lot de terrain|أرض|ارض|اراضي|أراضي|قرعة أرض|قرعة ارض|أرض للبناء|ارض للبناء|صاحب الارض|للمترا|للمتر|قابلة للقسمة|يقبل التقسيم)(?:[^\p{L}\p{N}]|$)/iu.test(text) ? PROPERTY_TYPE_MAP.terrain : ABSTAIN),
  },
  {
    name: 'lf_commercial_keywords',
    weight: 0.90,
    fn: (text) => (/(?:^|[^\p{L}\p{N}])(?:محل تجاري|حوانيت|local commercial|دكان|محل للبيع|حانوت|لوكال)(?:[^\p{L}\p{N}]|$)/iu.test(text) ? PROPERTY_TYPE_MAP.local_commercial : ABSTAIN),
  },
  {
    name: 'lf_hangar_keywords',
    weight: 0.93,
    fn: (text) => (/(?:^|[^\p{L}\p{N}])(?:هانغار|مستودع|hangar|dépôt|depot|ديبو|مخزن كبير|كراج|غراج|غرجات|قرجات)(?:[^\p{L}\p{N}]|$)/iu.test(text) ? PROPERTY_TYPE_MAP.hangar : ABSTAIN),
  },
  {
    name: 'lf_carcasse_keywords',
    weight: 0.88,
    fn: (text) => (/(?:^|[^\p{L}\p{N}])(?:كركاس|كاركاس|carcasse|نصف جاهز|أعمدة وسقف|بناية عظم|بلاطفورم|بلاط فورم|بوطوات|لي بوطو|ضالة|مضالية)(?:[^\p{L}\p{N}]|$)/iu.test(text) ? PROPERTY_TYPE_MAP.carcasse : ABSTAIN),
  },
];

// --- Transaction Status Labeling Functions ---
export const STATUS_MAP = {
  a_vendre: 0,
  a_louer: 1,
  vendu: 2,
  echange: 3,
};

export const REVERSE_STATUS_MAP = Object.entries(STATUS_MAP).reduce((acc, [k, v]) => {
  acc[v] = k;
  return acc;
}, {});

export const STATUS_LFS = [
  {
    name: 'lf_status_vente',
    weight: 0.95,
    fn: (text) => (/للبيع|vente|a vendre|تنازل/i.test(text) ? STATUS_MAP.a_vendre : ABSTAIN),
  },
  {
    name: 'lf_status_location',
    weight: 0.96,
    fn: (text) => (/للكراء|للإيجار|location|a louer|إيجار|كراء/i.test(text) ? STATUS_MAP.a_louer : ABSTAIN),
  },
  {
    name: 'lf_status_vendu',
    weight: 0.98,
    fn: (text) => (/مباع|تم البيع|vendu/i.test(text) ? STATUS_MAP.vendu : ABSTAIN),
  },
  {
    name: 'lf_status_echange',
    weight: 0.91,
    fn: (text) => (/تبادل|للمبادلة|échange|echange/i.test(text) ? STATUS_MAP.echange : ABSTAIN),
  },
];

// --- Deed Type Labeling Functions ---
export const DEED_MAP = {
  livret_foncier: 0,
  acte_notarie: 1,
  certificat_possession: 2,
  acte_sous_seing_prive: 3,
  decision_attribution: 4,
};

export const REVERSE_DEED_MAP = Object.entries(DEED_MAP).reduce((acc, [k, v]) => {
  acc[v] = k;
  return acc;
}, {});

export const DEED_LFS = [
  {
    name: 'lf_deed_livret',
    weight: 0.98,
    fn: (text) => (/دفتر عقاري|livret foncier|كدستر|كادستر|كارني|الكارني|مسح الاراضي/i.test(text) ? DEED_MAP.livret_foncier : ABSTAIN),
  },
  {
    name: 'lf_deed_acte',
    weight: 0.94,
    fn: (text) => (/عقد ملكية|عقد موثق|عقد مشهر|مشهر|عقد مسجل|مسجل|عقد توثيقي|توثيقي|بوتكي|بوتيكي|ابوتيكي|عقد رسمي|عقد مريقل|مريقل|acte notarié|acte notarie/i.test(text) ? DEED_MAP.acte_notarie : ABSTAIN),
  },
  {
    name: 'lf_deed_certificat',
    weight: 0.91,
    fn: (text) => (/شهادة حيازة|عقد حيازة|حيازة|certificat de possession/i.test(text) ? DEED_MAP.certificat_possession : ABSTAIN),
  },
  {
    name: 'lf_deed_sous_seing_prive',
    weight: 0.92,
    fn: (text) => (/عقد عرفي|عرفي|ورقة عرفية|ورقه عرفيه/i.test(text) ? DEED_MAP.acte_sous_seing_prive : ABSTAIN),
  },
  {
    name: 'lf_deed_attribution',
    weight: 0.90,
    fn: (text) => (/عقد استفادة|استفادة|عقد اعانة|قرار استفادة/i.test(text) ? DEED_MAP.decision_attribution : ABSTAIN),
  },
];

/**
 * Snorkel-style Weighted Majority Voting Aggregator
 * 
 * @param {Array<{ name: string, weight: number, fn: Function }>} labelingFunctions
 * @param {object} labelMap
 * @param {object} reverseMap
 * @param {string} text
 * @returns {{ consensus_label: string|null, confidence: number, votes: object, has_conflict: boolean, distribution: object }}
 */
export function aggregateVotes(labelingFunctions, labelMap, reverseMap, text) {
  const votes = {};
  const voteWeights = {};
  for (const labelKey of Object.keys(labelMap)) {
    voteWeights[labelMap[labelKey]] = 0;
  }

  let totalWeight = 0;
  const distinctVotedLabels = new Set();

  for (const lf of labelingFunctions) {
    const vote = lf.fn(text);
    votes[lf.name] = vote;
    if (vote !== ABSTAIN) {
      voteWeights[vote] = (voteWeights[vote] || 0) + lf.weight;
      totalWeight += lf.weight;
      distinctVotedLabels.add(vote);
    }
  }

  // Check if all LFs abstained
  if (totalWeight === 0 || distinctVotedLabels.size === 0) {
    return {
      consensus_label: null,
      confidence: 0.0,
      votes,
      has_conflict: false,
      distribution: {},
    };
  }

  // Calculate posterior probability distribution
  const distribution = {};
  let bestLabelIdx = null;
  let maxWeight = -1;

  for (const [idxStr, weight] of Object.entries(voteWeights)) {
    const idx = Number(idxStr);
    const labelName = reverseMap[idx];
    const prob = Number((weight / totalWeight).toFixed(4));
    distribution[labelName] = prob;
    if (weight > maxWeight) {
      maxWeight = weight;
      bestLabelIdx = idx;
    }
  }

  const confidence = Number((maxWeight / totalWeight).toFixed(4));
  // A conflict exists if more than one distinct class received votes and best class has < 0.70 confidence
  const has_conflict = distinctVotedLabels.size > 1 && confidence < 0.70;

  return {
    consensus_label: reverseMap[bestLabelIdx] || null,
    confidence,
    votes,
    has_conflict,
    distribution,
  };
}

/**
 * Programmatically labels an unannotated listing using Weak Supervision.
 * Computes consensus for property type, status, and deed type.
 * Automatically tags records with conflicts or low confidence for the Active Learning Queue.
 *
 * @param {object} record - Listing record with title/description
 * @param {number} [confidenceThreshold=0.65] - Threshold below which sample enters Active Learning
 * @returns {object} Weakly supervised enrichment result
 */
export function weakSuperviseListing(record, confidenceThreshold = 0.65) {
  const text = `${record.title || ''} ${record.description_raw || record.description || ''}`.trim();

  const propRes = aggregateVotes(PROPERTY_TYPE_LFS, PROPERTY_TYPE_MAP, REVERSE_PROPERTY_TYPE_MAP, text);
  const statusRes = aggregateVotes(STATUS_LFS, STATUS_MAP, REVERSE_STATUS_MAP, text);
  const deedRes = aggregateVotes(DEED_LFS, DEED_MAP, REVERSE_DEED_MAP, text);

  const overallConflict = propRes.has_conflict || statusRes.has_conflict;
  const minConfidence = Math.min(
    propRes.confidence || 1.0,
    statusRes.confidence || 1.0
  );

  const needsReview = overallConflict || minConfidence < confidenceThreshold || !propRes.consensus_label;

  const provenance_tier = overallConflict
    ? PROVENANCE_TIERS.TIER_6_CONFLICTING
    : (needsReview ? PROVENANCE_TIERS.TIER_5_UNVERIFIED : PROVENANCE_TIERS.TIER_3_AI_ASSISTED);

  return {
    property_type: propRes.consensus_label,
    transaction_status: statusRes.consensus_label || 'disponible',
    deed_type: deedRes.consensus_label || 'non_specifie',
    provenance_tier,
    active_learning: {
      queued: needsReview,
      reason: overallConflict ? 'LF_CONFLICT' : (minConfidence < confidenceThreshold ? 'LOW_CONFIDENCE' : null),
      min_confidence: minConfidence,
    },
    supervision_details: {
      property_type: propRes,
      status: statusRes,
      deed: deedRes,
    },
  };
}
