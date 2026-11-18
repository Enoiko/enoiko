# Sidebar accordion — one top-level section open at a time

## Shape

Five top-level sections, exactly one expanded at a time. Visiting any
route inside a section force-expands its section (so navigating to
`/trash` unfolds `Files` even if the stored state had `Music` open).

```
+ Files                   ← expanded by default
    (drives — future)
    Library
      Recent, Changes, Favorites
    Sharing
      My shares, Shared with me
    Trash
+ Media
+ Music
+ Calendars
+ Contacts
```

## Data model

One array drives the render. Moving an app between top-level and
nested-under-Files is a one-line edit to the array plus the
`PATH_TO_SECTION` map — nothing else changes.

```ts
// frontend/src/lib/config/sidebarSections.ts
export const MAIN_SECTIONS: MainSection[] = [
  { key: 'files', label: t('nav.files', 'Files'), icon: 'folder', children: filesTree },
  { key: 'photos',    label: t('nav.photos', 'Media'),       icon: 'images',   children: photosTree },
  { key: 'music',     label: t('nav.music', 'Music'),        icon: 'music',    children: musicTree },
  { key: 'calendars', label: t('nav.calendars', 'Calendars'),icon: 'calendar', children: calendarsTree },
  { key: 'contacts',  label: t('nav.contacts', 'Contacts'),  icon: 'id-card',  children: contactsTree },
];

// filesTree holds Library + Sharing + Trash (today's groups, keyed under /files)
```

```ts
// Single source of truth for "which section does this URL belong to"
export const PATH_TO_SECTION: Record<string, MainSectionKey> = {
  '/files': 'files',
  '/recent': 'files', '/changes': 'files', '/favorites': 'files',
  '/shared': 'files', '/shared-with-me': 'files',
  '/trash': 'files',
  '/photos': 'photos',
  '/music':  'music',
  '/calendars': 'calendars',
  '/contacts':  'contacts',
};
```

To move Media/Music under Files later: change `'/photos': 'photos'`
→ `'/photos': 'files'`, drop the `photos` entry from `MAIN_SECTIONS`,
add it under `filesTree.Library`. No other code changes.

## State

One store, `frontend/src/lib/stores/sidebarAccordion.svelte.ts`:

```ts
class SidebarAccordion {
  #expanded = $state<MainSectionKey>('files');
  // localStorage-backed, try/catch per the artifact rule
  // defaultExpanded = 'files' when storage is empty or throws.

  get expanded() { return this.#expanded; }
  toggle(key: MainSectionKey) {
    this.#expanded = this.#expanded === key ? null : key;
  }
  expand(key: MainSectionKey) { this.#expanded = key; }
}
```

Route sync happens in the sidebar component, not in the store:
`$effect` reads `$page.url.pathname`, resolves to a section via
`PATH_TO_SECTION`, and calls `expand(section)`. That keeps the store
free of SvelteKit coupling.

## Visuals

- **Chevron**: right-pointing when collapsed, down when expanded.
  CSS-only rotation per `feedback_ui_css_first` — no JS timing.
- **Transition**: `max-height` + `opacity` with a reduced-motion
  short-circuit. No height animation on first paint.
- **Single-open enforcement**: handled by the store (setting `#expanded`
  to a new key implicitly collapses the old one).
- **Calendar icon color**: adds `--nav-icon-color-calendars` to
  `base/variables.css` (light + dark values), wires it in
  `sidebar.css` next to the existing eight section tokens
  (`files`, `shared`, `shared-with-me`, `recent`, `changes`,
  `favorites`, `photos`, `music`, `contacts`, `trash`). Missing
  only `calendars` today — confirmed by grep.

## Files touched

- NEW `frontend/src/lib/config/sidebarSections.ts`
- NEW `frontend/src/lib/stores/sidebarAccordion.svelte.ts`
- NEW `frontend/src/lib/components/AppSidebarNav.svelte` — the nav block
  extracted from `AppShell.svelte:1176+` so the sidebar logic is testable
  in isolation.
- EDIT `frontend/src/lib/components/AppShell.svelte` — delete the inline
  `NAV_GROUPS` block, mount `<AppSidebarNav />`.
- EDIT `frontend/src/lib/styles/ported/sidebar.css` — section-header +
  chevron + collapse styles; add `calendars` to the icon-color roster.
- EDIT `frontend/src/lib/styles/base/variables.css` — add
  `--nav-icon-color-calendars` (light + dark).

## Tests

- **Vitest**: `sidebarAccordion.test.ts` — default is `'files'`,
  toggle collapses, expanding X collapses Y, localStorage persistence
  (and graceful fallback when storage throws).
- **Vitest**: `AppSidebarNav.test.ts` — renders every section, chevron
  state matches store, route-sync `$effect` auto-expands on `/trash`.
- **Vitest AppShell**: update the existing render assertion to
  `<AppSidebarNav />` is mounted.
- **Playwright**: the sidebar-walking specs in `tests/e2e/spa/*.spec.ts`
  need re-targeting — items now sit under a collapsible header. The
  theme spec (`spa/themes.spec.ts:124+`) uses `appshell-nav-${section}-link`
  test ids which stay stable; expansion state may need a toggle click
  before the link is clickable.

## Out of scope for this branch

- Sub-trees under Media/Music/Calendars/Contacts (playlists, albums,
  per-calendar lists). Deferred — Option D in the design discussion.
- The drive picker row at the top of Files (placeholder today). Owns
  its own follow-up when the chroot-per-login work lands.
- Keyboard navigation between sections — covered by default `<button>`
  focus semantics; dedicated arrow-key handling is a follow-up if the
  default isn't enough.

## Delivery order

1. Plan doc + commit, STOP for approval.
2. `sidebarSections.ts` + store + Vitest for the store.
3. `AppSidebarNav.svelte` + Vitest for render + route-sync.
4. CSS — chevron, collapse animation, calendars icon color.
5. Wire into `AppShell.svelte` (one-line mount).
6. Update `AppShell.test.ts` + re-target Playwright specs.
7. `just fe-check` + `just fe-test` green.
