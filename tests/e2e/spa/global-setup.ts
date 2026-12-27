import * as fs from 'fs';
import * as path from 'path';
import { E2E_BASE_PATH, seedAdmin } from './helpers';

/**
 * Global setup for the SPA coverage suite:
 *  1. Wipe `.nyc_output/` so each run starts from a clean coverage slate
 *     — SKIPPED for every pass that FOLLOWS another in the same CI job, so
 *     the sequential run accumulates coverage instead of the later pass
 *     clobbering the earlier one:
 *       * `OXICLOUD_SHARED_WORKER_MODE=1` — pass 2 (shared-worker backend)
 *       * `E2E_BASE_PATH` — the base-path pass (#189), which CI runs after
 *         `test:coverage`. Without this it would discard both earlier passes
 *         and the uploaded report would describe four specs instead of the
 *         whole suite — a silent loss, since the run itself stays green.
 *  2. Seed the admin account against the SPA server at :8088 — idempotent
 *     via 409 handling, so the second pass is a no-op on the shared DB.
 */
export default async function globalSetup() {
  const nycDir = path.join(__dirname, '..', '.nyc_output');
  const isFollowOnPass =
    process.env.OXICLOUD_SHARED_WORKER_MODE === '1' || !!process.env.E2E_BASE_PATH;
  if (!isFollowOnPass) {
    fs.rmSync(nycDir, { recursive: true, force: true });
    fs.mkdirSync(nycDir, { recursive: true });
  } else {
    fs.mkdirSync(nycDir, { recursive: true });
  }

  // `seedAdmin` appends `/api/setup` to whatever it is given, so the prefix
  // has to be part of the URL here — in base-path mode the server answers only
  // under it, and an unprefixed seed 404s before any spec runs.
  await seedAdmin(`http://127.0.0.1:8088${E2E_BASE_PATH}`);
}
