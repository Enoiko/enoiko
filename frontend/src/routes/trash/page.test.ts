import { it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/svelte';

const { confirmDialog, errorToast } = vi.hoisted(() => ({
	confirmDialog: vi.fn(),
	errorToast: vi.fn()
}));
vi.mock('$lib/api/endpoints/trash', async (original) => ({
	...(await original<typeof import('$lib/api/endpoints/trash')>()),
	fetchTrashPage: vi.fn(),
	restoreTrashItem: vi.fn()
}));
vi.mock('$lib/stores/dialogs.svelte', () => ({ confirmDialog }));
vi.mock('$lib/utils/errors', async (original) => ({
	...(await original<typeof import('$lib/utils/errors')>()),
	errorToast
}));
vi.mock('$lib/stores/drives.svelte', () => ({ drives: { load: vi.fn(), findById: () => null } }));

import { ApiError } from '$lib/api/client';
import { fetchTrashPage, restoreTrashItem } from '$lib/api/endpoints/trash';
import TrashPage from './+page.svelte';

const m = (fn: unknown) => fn as ReturnType<typeof vi.fn>;
const taken = new ApiError(409, 'Conflict', '/api/trash/f1/restore', 'AlreadyExists');

beforeEach(() => {
	vi.resetAllMocks();
	m(fetchTrashPage).mockResolvedValue({
		items: [
			{
				resource_type: 'file',
				trashed_at: 0,
				expires_at: null,
				drive_id: 'd1',
				resource: {
					category: 'Document',
					created_at: 0,
					id: 'f1',
					mime_type: 'text/plain',
					modified_at: 0,
					name: 'notes.txt',
					created_by: 'me',
					updated_by: 'me',
					folder_id: 'root',
					path: '/notes.txt',
					size: 10,
					sort_date: 0,
					etag: 'e',
					content_hash: 'h'
				}
			}
		],
		next_cursor: undefined
	});
});

async function clickRestore() {
	render(TrashPage);
	await fireEvent.click(await screen.findByTestId('trash-restore-btn-f1'));
}

// #94: a restore onto a taken name only showed an error, with no way out short
// of renaming the live item first.
it('offers to keep both when the name is taken', async () => {
	m(restoreTrashItem).mockRejectedValueOnce(taken).mockResolvedValue(undefined);
	confirmDialog.mockResolvedValue(true);
	await clickRestore();
	await waitFor(() => expect(restoreTrashItem).toHaveBeenLastCalledWith('f1', 'rename'));
	expect(confirmDialog.mock.calls[0][0].message).toContain('notes.txt');
	expect(errorToast).not.toHaveBeenCalled();
});

it('leaves the item in the trash when the user declines', async () => {
	m(restoreTrashItem).mockRejectedValue(taken);
	confirmDialog.mockResolvedValue(false);
	await clickRestore();
	await waitFor(() => expect(confirmDialog).toHaveBeenCalled());
	expect(restoreTrashItem).toHaveBeenCalledTimes(1);
	expect(errorToast).not.toHaveBeenCalled();
});

it('reports any other failure without asking', async () => {
	const full = new ApiError(507, 'Insufficient Storage', '/api/trash/f1/restore', 'QuotaExceeded');
	m(restoreTrashItem).mockRejectedValue(full);
	await clickRestore();
	await waitFor(() => expect(errorToast).toHaveBeenCalledWith(full));
	expect(confirmDialog).not.toHaveBeenCalled();
});
