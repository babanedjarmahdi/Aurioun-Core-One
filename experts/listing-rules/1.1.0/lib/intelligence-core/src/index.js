/**
 * Slim build of @terraflow/intelligence-core for the standalone MLM repo.
 * Only the confidence scorer is needed by the MLM runtime; the router, plugin registry,
 * model manager and MoE layers stay in the TerraFlow monorepo.
 */
export {
  calculateCalibratedConfidence,
  calculateNumericConfidence,
  calculateExpectedCalibrationError,
} from './confidence.js';
