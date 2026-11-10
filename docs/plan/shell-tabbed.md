# Plan — Welded-tabs app shell (proposal H)

**Status:** design captured 2026-11-11, not implemented. Ships the
"folder tabs welded to sidebar" shell from the shell-pattern review
(see artifact `oxicloud-nav.html`). Replaces today's flat A-pattern
sidebar with a four-tab topbar whose active tab visually welds to its
sidebar below. Branch: `feat/shell-tabbed`.

## Why

The sidebar already hosts Files + Photos + Music + Contacts + Shares
+ Trash as peers (A-pattern). Mail and Calendars are listed in
`AppShell.svelte` line 184 as commented-out nav entries — the author
punted on fitting them in. The flat sidebar collapses the hierarchy:
"my mail inbox" reads as a sibling of "my photos", and once per-app
trees arrive (calendars list, mailbox folders, address books) the
170 px sidebar can't hold them all.

H keeps the per-app sidebar at full width by moving the app axis to
the topbar as welded folder tabs: active tab has the sidebar's bg
color and no bottom border, so it reads as physically connected to
the sidebar it controls. Classic browser-tab metaphor; unambiguous
"where am I".

## Tab model — three states

```
          enabled    ready    tab appearance
          ───────    ─────    ──────────────
          true       true     clickable, active style when selected
          true       false    grayed, cursor not-allowed, tooltip
                              "Coming soon"
          false      *        hidden entirely
```

- **`enabled`** = `serverConfig.features.<app>`. Operator-controlled.
- **`ready`** = the FE/BE implementation is actually there.
  Hardcoded per-tab in the tabs config. Flipped to `true` when the
  feature ships.

Ships:

| Tab      | `enabled` default   | `ready` today | State today |
|----------|---------------------|---------------|-------------|
| Files    | — (always)          | true          | live        |
| Mail     | `features.mail = false` (new)       | false         | hidden by default; operator can flip to show placeholder |
| Calendars | `features.calendars = true` (today) | false        | grayed placeholder (visible, not clickable) |
| Contacts | `features.contacts = true` (today)  | true          | live        |

The `ready` bit is the escape hatch: when Calendars' FE page + CalDAV
listing API land (PR #853 track), flip Calendars' `ready` to true in
one tab-config line, nothing else.

## Component split

### New

```
frontend/src/lib/
  components/
    AppTabs.svelte            — welded-tab row with `enabled`/`ready` gate
    AppSidebar.svelte         — per-app sidebar dispatcher
    nav/
      FilesNav.svelte         — extract today's Library/Sharing/Trash groups + Music
      ContactsNav.svelte      — address books list + Groups link
      MailNav.svelte          — placeholder (grayed items, "Coming soon" copy)
      CalendarsNav.svelte     — placeholder (grayed items, "Coming soon" copy)
  utils/
    currentApp.ts             — pure fn: pathname → 'files' | 'mail' | 'calendars' | 'contacts'
```

### Modified

- **`AppShell.svelte`** — ~400 lines removed (today's nav-group map
  moves into `FilesNav.svelte`), topbar gains `<AppTabs />` between
  logo and search. Sidebar wrapper becomes `<AppSidebar />`.
  Collapsible sidebar behavior preserved; the collapse toggle stays
  where it is.
- **`routes/+layout.ts`** or similar — no change expected; the
  current app is derived from `$page.url.pathname` via
  `currentApp.ts`.

### Routes

- `/files/*` → Files app (existing)
- `/photos`, `/favorites`, `/trash`, `/shared`, `/shared-with-me`,
  `/recent`, `/music`, `/search` → all stay under the Files app
  (sidebar nav entries inside `FilesNav`). Routes unchanged.
- `/contacts/*` → Contacts app (existing)
- `/groups` → stays reachable, surfaced as a nav entry inside
  `ContactsNav.svelte`. No URL change.
- `/mail` → **new placeholder route** with a "Coming soon" page.
  Component ships; the tab points at it but is grayed when
  `ready = false`, so clicking does nothing.
- `/calendars` → **new placeholder route**, same shape as `/mail`.
  Plural to match `/contacts`, `/files`, `/photos`.

The placeholder routes exist so a direct URL hit (e.g. someone
pastes `/calendars` into the address bar) renders a clean "Coming
soon" page rather than the SvelteKit 404.

### Canonical-URL redirects

Guesswork on singular-vs-plural is a predictable UX bug. The server
returns a 301 to the canonical form for every common misspelling,
including the ones a reasonable person would type:

| Typed | Redirected to |
|---|---|
| `/mails`      | `/mail`      |
| `/mailbox`    | `/mail`      |
| `/calendar`   | `/calendars` |
| `/contact`    | `/contacts`  |
| `/file`       | `/files`     |
| `/photo`      | `/photos`    |
| `/group`      | `/groups`    |

Lives in the Rust router before the SPA-shell fallback — see
`interfaces/web/`. One `canonical_redirects` middleware maps the
alias to its canonical path with a 301 (permanent) so browsers
cache the redirect and the second visit skips the server entirely.
Query string and fragment are preserved verbatim.

Non-goals: no fuzzy matching, no case-insensitive match (URL paths
are case-sensitive by RFC), no language-specific plural rules. Only
the explicit table above; everything else 404s as today.

## Feature-flag changes

### Backend

`src/common/config.rs::FeaturesConfig`:

```rust
pub struct FeaturesConfig {
    // …existing fields…

    /// Server-side gate for the Mail app. Default `false` — the
    /// feature is a placeholder in the FE and the backend doesn't
    /// serve mailboxes yet. Flip to `true` only on deployments that
    /// have wired a mail backend.
    pub mail: bool,
}
```

- Default `false`.
- Env: `OXICLOUD_ENABLE_MAIL` (matches the existing `OXICLOUD_ENABLE_*`
  pattern per memory `feedback_no_abbreviated_env_vars`).
- Exposed on `/api/config` in `ServerFeatures`.

### Frontend

`frontend/src/lib/stores/serverConfig.svelte.ts`:

```typescript
const DEFAULT_FEATURES: ServerFeatures = {
    // …existing…
    mail: false,
    // calendars: true    ← already present, no change
    // contacts: true     ← already present, no change
};
```

`ServerFeatures` type in `$lib/api/types` grows a `mail: boolean`
field; regenerate the OpenAPI type via the usual pipeline.

## AppTabs — the welded visual

From the artifact's HTML prototype — the CSS boils down to:

```css
.folder-tab.on {
    background: var(--sidebar-bg);        /* same as sidebar */
    border: 1px solid var(--border);
    border-bottom-color: var(--sidebar-bg); /* erase the seam */
    margin-bottom: -1px;                  /* overlap the topbar's border */
    border-radius: 6px 6px 0 0;
}
.folder-tab[aria-disabled="true"] {
    opacity: 0.45;
    cursor: not-allowed;
}
```

At narrow widths the `.tab-label` collapses to zero width (icons
remain). Trigger: a media query at ~820 px, or a `ResizeObserver`
on the topbar.

## Delivery order

1. **Backend**: add `mail` flag to `FeaturesConfig`, env var, admin
   dialogue line, `/api/config` output. One commit. Ship with a
   test in `tests/api/server_config.hurl` that pins `features.mail`
   is present and defaults `false`.
2. **FE types + store**: regen OpenAPI, add `mail` to
   `DEFAULT_FEATURES`. One commit.
3. **Shell scaffolding**: `currentApp.ts`, `AppTabs.svelte`,
   `AppSidebar.svelte` with per-app empty stubs. AppShell wires them
   in but every tab routes to the current nav behavior as a
   fallback. Ships `AppTabs.test.ts` pinning the three-state model.
4. **FilesNav extraction**: move today's nav-group map out of
   AppShell into `FilesNav.svelte`. AppShell keeps the collapse
   logic and the drag-auto-scroll binding. One commit.
5. **ContactsNav**: address books + Groups entry.
6. **Mail + Calendars placeholder routes** + their nav stubs (grayed
   items, "Coming soon" page).
7. **Playwright pin**: one spec that asserts tab-disabled clicks are
   no-ops; one that asserts `features.mail=false` hides the tab.

Each step compiles and runs standalone — the shell behavior is
preserved at every intermediate commit, so the branch can be bisected.

## What this doesn't do

- **Not** a visual redesign of Files / Contacts internals. The nav
  lists inside each app are moved verbatim from today's AppShell.
  Any cleanup of those lists belongs in a separate PR.
- **Not** a mobile overhaul. The welded tabs are desktop-first; on
  phone width the topbar collapses to a hamburger drawer (today's
  pattern). A bottom-tabs mobile shell is a follow-up — the artifact
  review marked this as a separate scope.
- **Not** promoting Music to a topbar chip. Music stays as a sidebar
  entry inside Files for this PR. Chip-promotion is a cosmetic
  follow-up.
- **Not** moving admin / profile / settings / log-out. These stay in
  the avatar dropdown (where they live today).

## Open questions

- **Tooltip copy on grayed tabs**: "Coming soon" vs. "Not available
  yet"? Current lean: `t('nav.app_unavailable', 'Not available
  yet')` — stays generic, works for any non-ready app.
- **Keyboard navigation across tabs**: `ArrowLeft`/`ArrowRight` to
  cycle? Skip grayed tabs or stop on them? Current lean: skip
  (grayed = non-interactable).
