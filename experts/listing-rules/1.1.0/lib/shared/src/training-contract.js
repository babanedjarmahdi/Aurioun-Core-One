/**
 * @terraflow/shared/training-contract.js
 * Canonical contracts, schemas, enums and validators for the
 * TerraFlow Intelligence Infrastructure & Training Engine.
 */

export const TRAINING_SCHEMA_VERSION = '1.0.0';
export const TRAINING_POLICY_VERSION = '2026.1';

export const LABEL_SOURCES = Object.freeze([
  'llm_generated',
  'rules_generated',
  'user_corrected',
  'human_verified',
  'independently_validated',
  'rejected',
]);

export const QUALITY_STATUSES = Object.freeze([
  'pending_review',
  'approved',
  'rejected',
  'quarantine',
]);

export const JOB_STATUSES = Object.freeze([
  'queued',
  'claimed',
  'preparing',
  'training',
  'evaluating',
  'completed',
  'failed',
  'cancelled',
  'interrupted',
]);

export const DATASET_SPLITS = Object.freeze(['train', 'validation', 'test']);

export const OUTBOX_STATUSES = Object.freeze(['pending', 'dispatched', 'failed']);

export const MODEL_STATUSES = Object.freeze([
  'candidate',
  'approved',
  'production',
  'rejected',
  'deprecated',
]);

export const TASK_TYPES = Object.freeze([
  'property_entity_extraction',
  'named_entity_recognition',
  'contextual_classification',
  'entity_resolution',
]);

// Valid state machine transitions for Cloud-Managed Training Jobs
export const VALID_JOB_TRANSITIONS = Object.freeze({
  queued: ['claimed', 'cancelled'],
  claimed: ['preparing', 'interrupted', 'cancelled', 'failed'],
  preparing: ['training', 'interrupted', 'cancelled', 'failed'],
  training: ['evaluating', 'interrupted', 'cancelled', 'failed'],
  evaluating: ['completed', 'failed', 'cancelled'],
  interrupted: ['queued', 'failed', 'cancelled'],
  completed: [],
  failed: [],
  cancelled: [],
});

/**
 * Validates a training example payload against the v1.0.0 schema.
 * @param {object} example
 * @returns {{ valid: boolean, errors: string[] }}
 */
export function validateTrainingExample(example) {
  const errors = [];
  if (!example || typeof example !== 'object') {
    return { valid: false, errors: ['Example must be an object'] };
  }

  if (example.schema_version && example.schema_version !== TRAINING_SCHEMA_VERSION) {
    errors.push(`Unsupported schema_version: "${example.schema_version}". Expected "${TRAINING_SCHEMA_VERSION}"`);
  }

  // Source application & workspace
  if (!example.source || typeof example.source !== 'object') {
    errors.push('source metadata object is required');
  } else {
    if (!example.source.application || typeof example.source.application !== 'string') {
      errors.push('source.application string is required');
    }
    if (!example.source.workspace_id || typeof example.source.workspace_id !== 'string') {
      errors.push('source.workspace_id string is required');
    }
  }

  // Consent
  if (!example.consent || typeof example.consent !== 'object') {
    errors.push('consent object is required');
  } else {
    if (typeof example.consent.opt_in !== 'boolean') {
      errors.push('consent.opt_in must be a boolean');
    }
    if (example.consent.opt_in && !example.consent.policy_version) {
      errors.push('consent.policy_version is required when opt_in is true');
    }
  }

  // Task
  if (!example.task || typeof example.task !== 'object') {
    errors.push('task object is required');
  } else {
    if (!TASK_TYPES.includes(example.task.task_type)) {
      errors.push(`Invalid task.task_type: "${example.task.task_type}". Supported: ${TASK_TYPES.join(', ')}`);
    }
  }

  // Input
  if (!example.input || typeof example.input !== 'object') {
    errors.push('input object is required');
  } else {
    if (example.input.raw_description === undefined && example.input.raw_name === undefined) {
      errors.push('input must contain at least raw_name or raw_description');
    }
  }

  // Provenance & Quality
  if (example.provenance && typeof example.provenance === 'object') {
    if (example.provenance.label_source && !LABEL_SOURCES.includes(example.provenance.label_source)) {
      errors.push(`Invalid provenance.label_source: "${example.provenance.label_source}"`);
    }
  }

  if (example.quality && typeof example.quality === 'object') {
    if (example.quality.status && !QUALITY_STATUSES.includes(example.quality.status)) {
      errors.push(`Invalid quality.status: "${example.quality.status}"`);
    }
  }

  return { valid: errors.length === 0, errors };
}

/**
 * Validates a job status transition.
 * @param {string} currentStatus
 * @param {string} nextStatus
 * @returns {boolean}
 */
export function isValidJobTransition(currentStatus, nextStatus) {
  const allowed = VALID_JOB_TRANSITIONS[currentStatus];
  return Array.isArray(allowed) && allowed.includes(nextStatus);
}

/**
 * Validates a worker registration payload.
 * @param {object} reg
 * @returns {{ valid: boolean, errors: string[] }}
 */
export function validateWorkerRegistration(reg) {
  const errors = [];
  if (!reg || typeof reg !== 'object') {
    return { valid: false, errors: ['Registration must be an object'] };
  }
  if (!reg.workerId || typeof reg.workerId !== 'string' || !reg.workerId.trim()) {
    errors.push('workerId is required');
  }
  if (!reg.hardware || typeof reg.hardware !== 'object') {
    errors.push('hardware specification object is required');
  }
  return { valid: errors.length === 0, errors };
}
