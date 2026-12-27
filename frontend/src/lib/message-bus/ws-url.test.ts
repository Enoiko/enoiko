/**
 * The realtime WebSocket URL under a deployment base path (#189).
 *
 * The SharedWorker built this inline from `self.location.host` with a
 * hardcoded `/api/rt/ws`, so on a prefixed deployment it connected to a path
 * the server does not serve. Nothing surfaced: a dead socket degrades to the
 * `X-Server-Status` header-diff path, so live updates just stopped.
 *
 * Pinned here rather than in Playwright because the derivation is pure, and
 * because the e2e that would catch it needs the SharedWorker backend AND a
 * prefixed server — a combination that is easy to leave out of a run. This
 * test costs nothing and fails the moment either caller loses the prefix.
 */
import { describe, expect, it } from 'vitest';

import { basePathFromScriptUrl, rtWsUrl } from './ws-bus-transport';

describe('basePathFromScriptUrl', () => {
	it('recovers the prefix from a worker served under a base path', () => {
		expect(basePathFromScriptUrl('/cloud/_app/immutable/workers/worker-CbOf41-x.js')).toBe(
			'/cloud'
		);
	});

	it('is empty at the root, where the marker leads the path', () => {
		// `indexOf('/_app/') === 0` — there is no prefix to take, and slicing
		// to 0 would be correct only by accident. This is why the guard reads
		// `> 0` rather than `!== -1`.
		expect(basePathFromScriptUrl('/_app/immutable/workers/worker-CbOf41-x.js')).toBe('');
	});

	it('is empty for a worker served from outside the app bundle', () => {
		// Degrades to the pre-fix behaviour rather than inventing a prefix:
		// the `static/workers/*` workers pass `${base}` explicitly instead.
		expect(basePathFromScriptUrl('/workers/deltaWorker.js')).toBe('');
	});

	it('handles a multi-segment prefix', () => {
		expect(basePathFromScriptUrl('/apps/enoiko/_app/immutable/workers/w.js')).toBe('/apps/enoiko');
	});
});

describe('rtWsUrl', () => {
	it('carries the base path', () => {
		expect(rtWsUrl({ protocol: 'http:', host: 'host:8088' }, '/cloud')).toBe(
			'ws://host:8088/cloud/api/rt/ws'
		);
	});

	it('is unchanged with no base path', () => {
		expect(rtWsUrl({ protocol: 'http:', host: 'host:8088' }, '')).toBe('ws://host:8088/api/rt/ws');
	});

	it('upgrades to wss on https', () => {
		expect(rtWsUrl({ protocol: 'https:', host: 'enoiko.example' }, '/cloud')).toBe(
			'wss://enoiko.example/cloud/api/rt/ws'
		);
	});

	it('agrees with what the worker derives from its own script URL', () => {
		// The end-to-end shape of the bug: script URL in, socket URL out.
		const scriptPath = '/cloud/_app/immutable/workers/worker-CbOf41-x.js';
		expect(
			rtWsUrl({ protocol: 'http:', host: '127.0.0.1:8088' }, basePathFromScriptUrl(scriptPath))
		).toBe('ws://127.0.0.1:8088/cloud/api/rt/ws');
	});
});
