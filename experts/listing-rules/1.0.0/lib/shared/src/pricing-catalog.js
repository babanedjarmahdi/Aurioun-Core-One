/**
 * @terraflow/shared/pricing-catalog.js
 * Decoupled LLM pricing catalog for transparent cost attribution.
 * Distinguishes actual measured tokens from estimated monetary costs.
 */

export const DEFAULT_PRICING_CATALOG_VERSION = 'groq_pricing_2026_v1';

// Published on-demand rates per 1,000,000 tokens (USD)
export const MODEL_PRICING_RATES = Object.freeze({
  'llama-3.3-70b-versatile': { inputPerM: 0.59, outputPerM: 0.79, currency: 'USD' },
  'llama-3.1-8b-instant': { inputPerM: 0.05, outputPerM: 0.08, currency: 'USD' },
  'llama-3.2-3b-preview': { inputPerM: 0.04, outputPerM: 0.04, currency: 'USD' },
  'llama-3.2-1b-preview': { inputPerM: 0.04, outputPerM: 0.04, currency: 'USD' },
  'mixtral-8x7b-32768': { inputPerM: 0.24, outputPerM: 0.24, currency: 'USD' },
  'qwen/qwen2.5-coder-32b': { inputPerM: 0.15, outputPerM: 0.15, currency: 'USD' },
  'deepseek-v4-flash': { inputPerM: 0.14, outputPerM: 0.28, currency: 'USD' },
  'deepseek-v4-flash-free': { inputPerM: 0.00, outputPerM: 0.00, currency: 'USD' },
});

/**
 * Computes estimated cost from measured tokens using the active pricing catalog.
 * @param {object} params
 * @param {string} params.model
 * @param {number} params.inputTokens
 * @param {number} params.outputTokens
 * @param {string} [params.catalogVersion]
 * @returns {{ estimatedCostUsd: number|null, currency: string, pricingSource: string, costStatus: string }}
 */
export function computeEstimatedLlmCost({ model, inputTokens = 0, outputTokens = 0, catalogVersion = DEFAULT_PRICING_CATALOG_VERSION } = {}) {
  const rates = MODEL_PRICING_RATES[model];
  if (!rates) {
    return {
      estimatedCostUsd: null,
      currency: 'USD',
      pricingSource: catalogVersion,
      costStatus: 'unpriced_model',
    };
  }

  const inputCost = (Number(inputTokens) / 1_000_000) * rates.inputPerM;
  const outputCost = (Number(outputTokens) / 1_000_000) * rates.outputPerM;
  const total = Number((inputCost + outputCost).toFixed(7));

  return {
    estimatedCostUsd: total,
    currency: rates.currency,
    pricingSource: catalogVersion,
    costStatus: 'estimated_from_tokens',
  };
}
