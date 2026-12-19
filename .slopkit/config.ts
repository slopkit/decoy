/**
 * SlopKit Agency config for this project.
 *
 * Resolution for `model`: hardcoded default → FLUE_MODEL → this file → per-agent override.
 * Do not add flue.config.ts here — agency wraps Flue.
 */
export default {
  agents: {
    scaffolder: true,
    planner: true,
    developer: true,
    reviewer: true,
    tester: true,
  },
  previewEnvironments: false,
  sync: {
    onPush: true,
    onWebhook: true,
  },
};
