# Plan — Storage consistency: keeping the registry and the backend in agreement

**Status:** design captured 2026-09-27 from a sandbox investigation. Not
implemented. Triggered by 29 `orphan_blob` findings and two
`manifest_refcount_mismatch` findings on a live S3 + encryption + cache
deployment, plus a deliberate network-outage test.

Named for the guarantee rather than one of its mechanisms. It began as
"blob reclamation" — fixing deletion — but the same window exists on
creation, and the fix for both is one set of machinery: idempotent
operations, a durable outbox, and a reconciling sweep. Reclamation is what
the machinery *does*; consistency between the two stores is what it is
*for*.

Sibling of `derived-blobs.md` (which owns the *tiers* and what a blob IS)
and `storage-multi-entry.md` (which owns *which* backend a blob lives on).
This plan owns one question those two leave open: **what happens when
bytes should stop existing.**

## The defect, in one paragraph

`DedupService::garbage_collect_with_grace` deletes the registry rows for
reclaimable blobs in a single statement, and *then* unlinks the backing
objects with a best-effort loop whose failure path is `tracing::warn!`
(`dedup_service.rs:3601-3613`). The intent to delete is therefore recorded
nowhere durable. When the unlink fails — routine on a remote backend — the
row is already gone, so `dedup_gc` can never see those bytes again: it
reclaims *from the database*. They become permanently orphaned, discoverable
only by `backend_consistency` walking the bucket, and reclaimable by nothing.

Observed directly: a `dedup_gc` run, forced and unforced, left all 29
orphans untouched. `force` only sets `grace_secs = 0`, and grace was never
the obstacle.

## Why it shows up under collaborative editing first

Not a collab bug. Collab is the workload that mints the most short-lived
blobs: every debounced flush writes the document's *current* text as a new
content hash, so typing `aaaaaa` → `# test` → `it works` produces a chain of
versions, each superseded and dereferenced within seconds. Any delete path
hits the same window; collab just arrives there a hundred times faster.

Confirmed by reading the orphaned content out of `.blob-cache` — it was
hand-typed markdown test content, not fixtures.

## What we are actually building, and the invariant it buys

This is a transactional filesystem across two systems that cannot enlist in
one transaction: PostgreSQL and an object store. Neither can join the other's
commit, S3 offers no ordering and no rollback, and the only primitives on
offer are idempotent `PUT`/`DELETE` plus read-after-write. There are exactly
three tools for that situation, and the plan converges on all three — which
is a sign the design is conventional rather than clever:

1. **Idempotent operations** — content addressing already gives this. A
   repeated `PUT` of the same hash is a no-op; a `DELETE` of an absent key is
   success.
2. **Durable intent** — `storage.pending_actions` is a transactional outbox.
   Worth calling it that: the pattern's known pitfalls are at-least-once
   delivery, an idempotent drain, and poison handling, all of which this plan
   already carries.
3. **Reconciliation** — `backend_consistency` is the fsck.

**Exactly-once across that boundary is not available.** Every operation
therefore picks which side to err on, and both existing choices are the right
way round:

| operation | order | errs toward | rather than |
|---|---|---|---|
| creation | bytes, then row | orphaned bytes (`inconsistent`) | a row without bytes (`data_loss`) |
| deletion | row, then unlink | bytes outliving their row (`inconsistent`) | deleting live bytes (`data_loss`) |

The system is deliberately biased to **leak space rather than lose data**.
That is correct, and it has a consequence worth stating plainly: given that
bias, reconciliation is not optional maintenance bolted on the side — it is
the other half of the guarantee. A design that errs toward leaking and then
never sweeps has simply chosen to leak.

So the invariant to hold, and to test against, is not "no orphans" — which
is unachievable while a process can be killed between two systems. It is:

> At any instant the registry and the backend may disagree. Every
> disagreement is either (a) recorded in `storage.pending_actions`, or
> (b) discoverable by `backend_consistency`. Both are bounded and
> observable.

Where filesystems get to be genuinely transactional, it is because they own
the device and can order writes with barriers. We own neither, so the bar is
not "never inconsistent" but "converges, and the gap is visible while it
lasts". Every item below serves that sentence.

## Settled decisions

- **Durable intent, in a side table.** `storage.pending_actions`,
  written in the *same statement* as the row delete. Not a state column on
  `storage.blobs`.

  The filesystem precedent is the argument: ext3/4's orphan inode list is a
  separate on-disk structure, not a bit on the inode, because the intent is a
  work item rather than a property of the object.

  It does **not** avoid the resurrection race — an earlier draft of this plan
  claimed it did, and that was wrong. Both designs need the same
  serialisation; see §2f, which owns the race and its resolution. The side
  table wins on a narrower point: a marked row is still a row, so a state
  column would force every existing `NOT EXISTS` guard and consistency
  predicate to distinguish "live" from "marked", while the side table leaves
  all existing paths behaving exactly as today and confines the new logic to
  the drain and chunk settle.

- **Deletion becomes a drainable backlog, not a step inside a sweep.**
  Filesystems tried inline discard and moved to periodic batched `fstrim`
  for the same reason: issuing unlinks on the critical path couples
  foreground latency to backend behaviour. The network-outage test showed
  exactly that — one sweep became a long retry storm.

- **`backend_consistency` stays the fsck, and feeds the journal.** Its
  repair arm ENQUEUES what it finds rather than deleting directly. One
  deletion path, one set of retry and poison semantics, and the pre-existing
  orphans become reclaimable by the same machinery. Today the bucket walk is
  the *only* way to discover stranded bytes, which on S3 means paying for a
  full LIST to answer a question the system should already know.

- **Poisoning is mandatory, and this is where the filesystem analogy
  breaks.** Freeing a block locally cannot really fail. An S3 delete can
  fail *permanently* — credentials rotated, bucket gone, object under a
  retention lock. Without parking after N attempts, one unlovable object
  makes the drain retry forever and the backlog never converges.

- **Bug fixes do not wait for the CDC unification.** Unifying on
  manifests+chunks (§1 below) is the largest item and makes everything after
  it simpler, but §2 and §3 are stopping active bleeding. Sequencing them
  behind a migration would leave a known data-retention defect open for the
  duration.

## Work items

### 1. Finish the CDC migration — one content model, not two

`remove_reference` still branches: CDC manifest path, then "legacy
whole-file blob path" (`dedup_service.rs:2499-2514`). Every deletion,
refcount and consistency concern is therefore written twice, and the two
refcount surfaces (`storage.blobs.ref_count` and
`storage.chunk_manifests.ref_count`) can disagree — a divergence already
tracked separately.

Collapsing to manifests-with-chunks everywhere removes a class of dual-path
bugs rather than fixing instances of it.

**The migration already exists.** `DedupService::spawn_legacy_rechunk()`,
launched from `di.rs:494` behind `OXICLOUD_LEGACY_RECHUNK` (default `true`),
idempotent and incremental, a no-op via one `COUNT` once converged. So this
item is not "write a migration" — it is **confirm convergence, then delete
the legacy path.**

Note it re-reads and re-chunks rather than wrapping. A metadata-only wrap is
possible and tempting — `file_hash` is `blake3(content)` (`file_hasher`
accumulates the raw data, `dedup_service.rs:2085`), so a legacy blob `H`
could become `chunk_manifests(file_hash = H, chunk_hashes = [H])` with no
file row rewritten and no bytes moved. It would unify the code model for
free. It is still the wrong choice: a single-chunk manifest leaves Range
reads and partial decrypts paying for the whole blob, which is the reason the
existing task does the expensive thing. Recorded so nobody "optimises" the
migration into uselessness later.

**1a — Convert the background task into a job: `backend_rechunk`.** A spawned
task has no admin trigger, no run history, no findings, and no cursor anyone
can see — so "has this converged on my instance?" is answerable only by
reading boot logs. As a `RecoverableJobHandler` in the `thumb_*_import` mould
it gains all of those, plus crash recovery and pause/resume from the
recoverable-runs engine.

Naming: `backend_rechunk`, matching `backend_rotate`'s verb form. Not
`backend_chunk_migration` — `backend_migration` already means "move to
another storage entry", so that reads as migrating chunks to another backend.
The `backend_*` prefix is right because the job genuinely reads and rewrites
backend objects.

**1b — `OXICLOUD_LEGACY_RECHUNK` goes away.** Not because its stated reason
was wrong — "disable on metered remote backends where the one-time re-read of
every legacy blob should be scheduled deliberately" is a real operational
need, and on S3 with encryption it is the common case. It goes away because
converting to a job makes it **redundant**: an admin-triggerable job is
schedulable by definition, and `OXICLOUD_STARTUP_JOBS` already expresses
"run this at boot or not". Two knobs for one decision is the defect; the work
itself becomes mandatory because deleting the legacy path depends on it.

Follow the house deprecation path rather than removing it outright — warn at
boot when the variable is still set, pointing at `OXICLOUD_STARTUP_JOBS`, and
drop it next major. Silently ignoring a set variable that used to prevent a
full re-read of every blob on a metered backend would be an unpleasant
surprise.

**1c — Make convergence visible, then delete.** A consistency finding while
any legacy whole-file blob remains, so "is it safe to remove the legacy
path?" is answerable from the admin panel instead of by grepping. The legacy
code is only removable once that finding is empty across the installs that
matter, which is a release-timing decision, not a code one.

Mark the sites now with a greppable tag so removal is mechanical rather than
archaeological:

```rust
// LEGACY-WHOLE-FILE-BLOB: removable once `backend_rechunk` has converged
// everywhere; see docs/plan/storage-consistency.md §1.
```

Known sites from a first pass: the `remove_reference` legacy branch
(`dedup_service.rs:2499-2514`), `blob_reference_sources.rs:40`,
`files_consistency_service.rs:111`, and three in `encrypted_blob_backend.rs`
where the unbounded-read case exists *only* for legacy blobs — that last
group is the one that actually costs something, since it is why the decrypt
path carries an unbounded buffer at all.

**1d — Consider one walk for two jobs.** `backend_rotate` cannot do this work
— it is object-*preserving* by design, rewriting the same key via
`put_blob_from_bytes_replace` so that the hash and key never change, whereas
re-chunking is object-*multiplying* (one object becomes N chunk objects plus
a manifest row). But both pay the same dominant cost: **a full read of every
blob**, which on a remote backend is the egress bill and the wall-clock, not
the CPU. They differ only in what they do with the already-decrypted bytes.

So on a metered backend, running both in one pass roughly halves the
dominant cost. Either share the per-blob walk (cursor, resume, findings —
machinery `backend_rotate` already has) behind a pluggable per-blob decision,
or at minimum document that the two should be scheduled together. Relevant to
any S3 + encryption deployment, which pays twice today.

**Prerequisite for nothing here, simplifier for everything.** Do it first if
capacity allows; do not block §2/§3 on it.

### 2. Durable deletion intent + a drain job

**2a — Schema and atomic enqueue (one commit).** A migration that adds an
unused table is a half-step; the enqueue lands with it, and at that point
nothing is ever stranded again even before a drain exists.

```sql
CREATE TABLE storage.pending_actions (
    hash            TEXT PRIMARY KEY,
    action          TEXT NOT NULL DEFAULT 'deletion'
                         CHECK (action IN ('deletion')),
    object          TEXT NOT NULL
                         CHECK (object IN ('blob', 'derived', 'attached')),
    entry_name      TEXT,
    size_bytes      BIGINT NOT NULL DEFAULT 0,
    requested_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    attempts        INTEGER NOT NULL DEFAULT 0,
    last_attempt_at TIMESTAMPTZ,
    last_error      TEXT,
    parked_at       TIMESTAMPTZ
);
```

No FK to `storage.blobs` — the row being gone is the entire point.

**Generalised name and the two discriminators — decided, with the reasoning
recorded so it is not revisited blindly.** `action` carries one value today,
and deletion is structurally the only per-blob operation that *needs* a
queue: rotation (`storage-key-rotation.md:260`) and `backend_migration`
retry by re-walking `storage.blobs`, which works because the row survives
the operation and idempotency makes a second pass free. Deletion is the case
whose completion destroys the record of the work, so the work list has to
live outside the table it empties.

The column is kept anyway because renaming a table later costs a migration
with data while naming it right now costs nothing, and because being wrong
about a name is cheaper than being wrong about the columns. The `CHECK`
constraint keeps it honest: a second action has to be added deliberately, and
whoever adds it is forced to look at whether the drain's semantics actually
transfer — deleting live bytes and losing the only copy mid-rewrite are not
the same hazard, and a shared drain loop is where that distinction would get
lost.

`object` is the axis that will actually vary. Every plausible addition is
still a *deletion*, of something other than a base blob: the derived tier
(`purge_derived_blobs`, which strands bytes the same way), the attached tier,
and the objects left on a decommissioned entry after a cutover.

**Why the PK is `hash` alone, not `(hash, object)`.** The tiers dedup to
shared blobs — the same bytes referenced as a base blob and as a derived
artifact are ONE object in the backend with one hash. So the queue is keyed
by *the object to unlink*, not by the row that released it, and one unlink
settles it however many tiers asked. A second tier enqueueing the same hash
upserts harmlessly. `object` therefore records the ORIGIN of the request —
useful for findings and for draining one tier at a time — and is not part of
identity.

Column rationale, since a migration is the hardest thing to revise:

| column | why it earns its place |
|---|---|
| `entry_name` | **The one that is easy to miss.** GC unlinks via the *active* backend. If a storage cutover happens between enqueue and drain, a queued hash names an object on the OLD entry; draining against the active one either fails or deletes from the wrong bucket. **Nullable**, and deliberately so — see below: NULL means "drain via the active backend", because nothing can report the entry's name at enqueue time. `NOT NULL` is reachable only after that prerequisite. |
| `attempts`, `last_attempt_at` | per-item backoff, and the input to parking |
| `last_error` | without it a parked entry is a mystery at 3am |
| `parked_at` | the permanent-failure case above |
| `size_bytes` | lets the backlog report *reclaimable bytes*; the sweep already holds it |
| `requested_at` | drain ordering, and oldest-age is the health signal |

The enqueue folds into the existing delete, so atomicity costs nothing:

```sql
WITH reaped AS (
  DELETE FROM storage.blobs WHERE ctid = ANY(…) RETURNING hash, size
)
INSERT INTO storage.pending_actions (hash, object, size_bytes, entry_name)
SELECT hash, 'blob', size, $3 FROM reaped
ON CONFLICT (hash) DO UPDATE
   SET requested_at = now(), attempts = 0, last_error = NULL, parked_at = NULL;
```

The upsert resets the attempt bookkeeping deliberately: a fresh deletion
request is not a continuation of a previously failed one, and a hash that was
parked, re-uploaded and dereferenced again deserves a clean slate.

**`entry_name` is nullable — decided.** The plan originally specified
`NOT NULL`, which cannot be implemented as written: `DedupService` holds a
hot-swappable backend stack (`AppState.blob_backend_hot_swap`) that a cutover
replaces at runtime, and neither the stack nor its wrapper reports the entry
it was built for, so there is no honest value to write at enqueue time.
Making it `NOT NULL` would mean writing a guess.

NULL therefore means **"drain through whatever backend is active"**, which is
precisely today's behaviour and so introduces no regression. The column
exists now because adding it later is cheap while backfilling it is not — an
existing row's entry would be unknowable.

**What makes NULL safe, and when to revisit.** The ambiguity only bites if a
cutover lands *while the queue is non-empty*: a hash enqueued against entry A
would then be drained against entry B, either failing or — worse — deleting
from the wrong bucket. That is avoidable operationally rather than
structurally: **drain the queue to empty as part of the cutover procedure**,
which fits where `backend_migration` already freezes writes (see
`storage-multi-entry.md` on readonly/engage semantics). A drained queue has
no ambiguous rows, so NULL stays correct indefinitely.

So the trigger to revisit is specific: either cutovers start happening
without a drain step, or the backlog is routinely deep enough that draining
it first is impractical. Until one of those is true, populating the column
would require a prerequisite (teach the backend stack to report its current
entry) whose only payoff is removing a step from a procedure that should have
it anyway.

The existing best-effort unlink then stays exactly as written — it simply
deletes the queue row on success instead of shrugging on failure.

**2b — The drain job.** Scheduled, budget-bounded per tick, per-item
exponential backoff keyed on `attempts`, parking past a limit. Idempotent
and incremental, which is what makes it *safe to schedule* — unlike a full
sweep. Deleting an object that is already absent is success, not an error.

**Run shape — snapshot at launch, new arrivals wait for the next run.** Select
the candidate batch when the run starts (oldest `requested_at` first,
`parked_at IS NULL`, bounded by the tick budget) and process exactly that set.
Anything enqueued mid-run is picked up next time.

That is the right default for two reasons. The work per run is bounded and
predictable, which is what a budgeted job needs; and the drain never chases a
moving target, so a busy instance cannot starve the run into never finishing.

It does make the **schedule mandatory** rather than nice-to-have: with
new arrivals deferred to the next run, an on-demand-only job leaves fresh
entries waiting indefinitely, which is precisely today's `dedup_gc` failure.

**Locking is per item, NOT per run.** The snapshot is for scheduling; the lock
is for correctness, and they belong at different granularities:

* A run-wide lock — taking all the selected rows `FOR UPDATE` for the duration
  — would block chunk settle's cancel (§2f) for the whole run. With a slow
  backend and a deep backlog that means uploads stalling behind the drain,
  reintroducing exactly the foreground-latency coupling that moving unlinks
  off the critical path was meant to remove.
* So: snapshot without locking, then **one short transaction per item** —
  `SELECT … FOR UPDATE` that single row, re-verify, unlink, delete the row,
  commit. An uploader then contends only on the specific hash it needs, and
  only for one unlink's duration.

**The re-verify inside the per-item lock is not optional.** A snapshot taken
at launch is a stale read by the time item N is processed: an uploader may
have resurrected that hash in between. Re-checking `storage.blobs` (and
manifest references) after taking the row lock is what makes the snapshot
safe, and it is the same check §2f requires. Without it the snapshot model is
precisely the stale-read hazard.

**"Only one job runs at a time, so no lock is needed" — does not hold, and is
the most natural wrong turn here.** Single-job serialisation removes
drain-vs-drain contention, which was never the problem. The counterparty in
§2f is a **user upload**: an ordinary `POST /api/files/upload` served while
the job runs. Nothing freezes the request path during a GC or drain —
`backend_migration` has a readonly mode precisely because it needs one, and
the drain deliberately does not. So job-level mutual exclusion says nothing
about the race that matters.

The unlink is a network call and cannot be inside a transaction with the
uploader's insert, so there are only three options: hold a lock across it,
make the losing race recoverable, or keep the window small enough not to
matter. The third is what today relies on (`GC_ORPHAN_GRACE_SECS` covering a
sub-second gap) and is exactly the property a deferred queue destroys. The
second is unavailable, because the uploader keeps no copy of bytes it did not
write (idempotent-skip PUT). Hence a lock.

The cost is small enough not to argue about: one row, held for the duration of
one backend DELETE, contended only by an upload that needs that exact hash. If
transactions spanning network I/O ever become a problem, the replacement is a
**lease** — claim the row with an expiry, release it after the unlink, and have
chunk settle treat backend bytes as untrustworthy while a live claim exists
(rewriting with the replace variant). Same guarantee, no transaction held
across I/O, more moving parts. Start with `FOR UPDATE`.

**On squashing:** with `hash` as the primary key there is at most one row per
object, so duplicates cannot accumulate and squashing is already implicit in
the upsert. Keep the idea in mind only if the key ever widens (say to
`(hash, action)`), where two pending actions on one object would need
collapsing — and where the collapse rule stops being obvious, since "delete"
and some future "rewrite" do not commute.

This also closes a gap found on the way: `dedup_gc` is registered
`None, // on-demand` and nothing schedules it, so on any deployment where
nobody clicks it, reclaimable bytes accumulate forever. On S3 that is
unbounded billable storage.

**2c — Make the backlog visible.** Depth, oldest `requested_at`, parked
count and total `size_bytes` in the job's `extra_stats`; a growing or ageing
backlog becomes a finding in its own right. Without this we would have
swapped invisible orphaned bytes for an invisible backlog — recoverable,
but no more observable than before.

**2d — `backend_consistency` repair arm** that enqueues discovered orphans
(see Settled decisions). This is the only route by which the 29 existing
ones become reclaimable — and, per 2e, the permanent recovery path for the
creation side too, not a one-off cleanup.

**2e — The creation side has the same window, and it cannot be closed.**

The live write path is bytes-then-row: `store_from_stream` writes to the
backend, then inserts the `storage.blobs` row. `backend_consistency` names
this in its grace-window comment — "the write path is
durability-before-visibility, so bytes exist briefly before their row does.
Without this every in-flight upload reads as an orphan."

That is the deletion bug mirrored, and the difference is only frequency.
Deletion's second step is a network call that fails routinely, which is how
29 accumulated. Creation's second step is a local DB insert that usually
succeeds, and when it merely *errors* the caller can compensate by releasing
what it just stored. The irreducible case is a **crash or kill between the
two**, where no compensation code runs at all.

It cannot be fixed by reordering: row-first is precisely what the dead
`register_file_deferred` write-behind path does, and it trades stranded bytes
for a row pointing at bytes that never arrived — `inconsistent` traded for
`data_loss`. Bytes-first is the right call and the residue is its price.

Two consequences:

* The fsck is **permanent infrastructure**, not a migration aid. Creation-side
  crash residue will keep appearing at some low rate forever, so on a remote
  backend the bucket walk wants a periodic schedule, not only an admin button.
* **Verified: the upload path does compensate.** `save_file_with_blob_impl`
  calls `self.dedup.remove_reference(blob_hash)` on three distinct error
  paths (`file_blob_write_repository.rs:298`, `:366`, `:376`), releasing the
  just-stored blob when the row cannot be written. So the error case is NOT
  stranding bytes, and creation-side residue really is crash-only — an
  accepted window rather than a bug. This is what keeps §2e a design note
  instead of a fifth work item.

  One residual: the compensation can itself fail, and the code logs
  `rollback_err` and moves on. That leaves a stranded blob, but it needs both
  the insert and the release to fail in the same request, so it belongs with
  the crash case — rare, and recoverable only by the sweep. Which is the
  argument for the sweep again.

Worth noting the dead write-behind path is itself a hazard: it is implemented
in the repository, the port, the stubs and a test, with no production caller
and nothing in `di.rs`. Anyone wiring it up later would silently adopt the
`data_loss` ordering. Either delete it or document why it is parked.

**2f — The resurrection race, and why a lock is required.**

This is the correctness heart of the design, and the queue makes it **more**
dangerous than the status quo rather than less. It must be settled before any
code lands.

The scenario: chunk `H` is reaped — `storage.blobs` row deleted, bytes still
on the backend, `pending_actions` row created. Before the drain runs, a user
uploads a file (new or identical) that chunks to include `H`.

What the uploader does today (`dedup_service.rs:289-307`): durability first,
then `INSERT … ON CONFLICT (hash) DO NOTHING` at `ref_count = 0`. The comment
there already names our failure mode — "a backend file with no PG row would
be invisible to it". So the uploader creates a fresh row for `H`, the manifest
pins it, and the file is live.

**And `pending_actions` still holds a row for `H`.** The drain then deletes
the bytes out from under a live file: row present, bytes absent —
`blob_missing_from_backend`, severity `data_loss`. Exactly the outcome this
plan exists to avoid, arrived at from the opposite direction.

Two details make it sharper than it first looks:

* **The window widens enormously.** Today the unlink follows the row delete
  within the same sweep, seconds later, and `GC_ORPHAN_GRACE_SECS` covers it
  — its comment says so: it keeps "a concurrent uploader that is about to pin
  a just-orphaned chunk from racing the row-delete → file-unlink gap". A queue
  deliberately defers the unlink, possibly for hours. Grace stops being a
  sufficient mitigation the moment the unlink is asynchronous.
* **The uploader cannot repair it.** `put_blob_from_bytes` is
  idempotent-skip (`O_CREAT|O_EXCL` on Local — see the warning in
  `backend_rotate_service.rs:410`), so an uploader that finds the bytes
  already present writes nothing. It is *relying* on bytes the drain is about
  to remove, and holds no copy afterwards.

**Correction to an earlier claim in this plan.** I argued the side table
"avoids the resurrection race entirely" because `storage.blobs` is untouched.
That is wrong: it *relocates* the race rather than removing it. With a state
column the uploader would at least SEE the marked row and could clear the mark
and take a reference in one atomic `UPDATE`; with a side table it must
remember to look in a second place. Both designs need the same serialisation.

The side table is still preferred, but for a narrower reason than stated: a
marked row is still a row, so every existing `NOT EXISTS` guard and
consistency predicate would have to learn to distinguish "live" from "marked",
whereas the side table leaves all existing paths behaving exactly as today and
confines the new logic to two places — the drain and chunk settle.

**Resolution: serialise on the `pending_actions` row itself.** It is the
natural mutex, being the one key both parties care about.

* **Chunk settle**, in the same transaction as the row insert:
  `SELECT … FOR UPDATE` the queue row, then `DELETE FROM pending_actions
  WHERE hash = $1` — cancelling the deletion.
* **Drain**, per item: `SELECT … FOR UPDATE` the queue row, re-verify no
  `storage.blobs` row and no manifest reference exists, unlink, then delete
  the queue row — all inside that transaction.

That gives a clean outcome either way. Uploader first: the queue row is gone
before the drain can claim it, so the bytes survive. Drain first: it holds the
row lock, the uploader blocks until the unlink has completed and the queue row
is gone.

**The remaining edge, which the implementation must handle.** The uploader's
PUT happens *before* its transaction (durability first). If the drain unlinks
between that PUT and the uploader taking the lock, the uploader's row would
point at bytes that no longer exist. So: when chunk settle finds a
`pending_actions` row for a hash, it must treat the backend copy as
untrustworthy and re-write it with the **replace** variant rather than the
idempotent-skip one. The cost is paid only on this rare path.

Holding a transaction across a backend call is not pretty, and the alternative
is a lease (claim with expiry) so the lock is not held during network I/O. The
set is tiny and the drain is not latency-critical, so `FOR UPDATE` is the
simpler correct starting point; a lease is the optimisation if drain
transactions ever show up as a problem.

This is the `reupload-during-unlink` case in Verification, and it is the one
test that must exist before the migration ships.

### 3. Backoff that actually backs off

`RetryBlobBackend` is correct within its own scope: `max_retries: 3`,
100 → 200 → 400 ms. The problem is that this budget is **per call**, and
nothing above it decays. When the three are exhausted the collab debouncer
logs `will retry on next tick` and the next tick starts a fresh budget from
100 ms — so a sustained outage has a dirty document retrying forever at tick
cadence, three DNS lookups a time, which reads as *accelerating* rather than
backing off.

It self-heals and loses nothing, so severity is low; the fix belongs on the
collab flush tick (per-document backoff after consecutive transient
failures), not in the decorator.

### 4. The same-content refcount leak (`manifest_refcount_mismatch`)

Root cause is a single line — `file_blob_write_repository.rs:253`:

```rust
// Decrement old blob ref (only if hash changed, best-effort)
if old_hash != new_hash
```

The caller has **already taken a reference**: `write_content` calls
`store_from_stream` (+1) and then swaps (`di.rs:4040`). When the content is
unchanged, `old_hash == new_hash`, the release is skipped, and that +1
stands. **Every same-content rewrite leaks exactly one reference** — which
is precisely the observed `stored: 2, actual: 1, delta: -1`, on two files of
66 and 133 bytes.

The guard reads as deliberate ("nothing changed, nothing to release"), and it
would be right in isolation. It is wrong *given* the caller's increment: the
+1 has to be undone whether or not the hash moved.

Collab reaches it whenever a session re-flushes unchanged text. The
`flush_to_blob` short-circuit key `last_flushed_content_hash` is in-memory
and per-session, so any teardown — restart, idle-GC reap, eviction,
reconnect — loses it, and the next flush rewrites identical bytes through
the leaking path. Any re-upload or WebDAV PUT of unchanged content does the
same; collab just gets there far more often.

Belongs in this plan because it is the *same subsystem pointed the other
way*: a leaked reference means a blob never reaches zero, so it is never
queued for deletion at all. Fixing reclamation while references leak upward
only moves where the space is wasted.

**Guard this one carefully.** It is refcount code, and an over-correction
reaps live content: the failure mode of getting it wrong is `data_loss`,
against `inconsistent` for the bug itself. The fix wants the release to
happen unconditionally with the increment it pairs with — ideally by making
the pairing explicit at the call site rather than leaving two functions to
agree about it — plus a test that a same-content rewrite leaves `ref_count`
unchanged across N repeats.

Note this is the *third* place in this investigation where an increment and
its release disagree about the same-hash case; the attached-blob path has the
same shape in a different table. Worth checking whether one fix covers all
of them before writing three.

### 5. Boot: distinguish "unreachable" from "misconfigured"

A transient backend error at startup panics after a **700 ms** total budget
(3 retries × 100/200/400 ms), via `main.rs:687`. The error kind is
`TransientBackend` — the code knows it is transient — and the panic text
advises checking that "the storage volume is writable by the oxicloud user
(UID 1001)", which for a DNS failure sends the operator to entirely the
wrong place.

Fail-fast on unreachable storage is defensible and matches the house
preference for a loud boot failure over a silent degraded start. The
objection is narrower: 700 ms cannot distinguish a misconfigured bucket from
a network that is not up yet, and the latter is the case that actually
happens (service ordering at boot). A bounded boot retry — 30–60 s, logging
each attempt — keeps fail-fast for genuine misconfiguration, which surfaces
as a non-transient error and should still panic at once.

### 6. Cache retains plaintext of deleted content

`CachedBlobBackend::delete_blob` invalidates the index and removes the
cached file — but *after* `self.inner.delete_blob(&hash).await?`. The `?`
means a failed backend delete propagates before the cache cleanup runs, so
the cached copy survives.

This is how the orphaned content in this investigation was read at all: the
plaintext was still sitting in `.blob-cache` days after its row was deleted.

Two consequences. Space, bounded by the LRU budget — minor. And **deleted
content remaining readable in plaintext on local disk**, which for a product
whose stated direction is end-to-end encryption is the more interesting one:
the cache sits *outside* the encryption wrapper
(`di.rs:416` wraps with encryption, `di.rs:437` wraps that with the cache),
so S3 holds ciphertext while the cache holds cleartext.

Cleanup should not be conditional on the remote delete succeeding.

## Verification

1. **Concurrency first, before any GC change.** Reap-then-reupload;
   reupload-during-unlink; unlink-fails-then-retries; park-after-N. These
   decide whether the design is safe, and they are cheap against the
   side-table variant precisely because `storage.blobs` is untouched.
2. **The failure that started this**: enqueue, make the backend fail the
   unlink, assert the queue row survives with `attempts` incremented, then
   let the backend succeed and assert both object and queue row are gone.
   This is the case the current code cannot pass.
3. **No new orphans on upload failure.** Already true today — the outage
   test produced zero new orphans, because durability-before-visibility
   means a failed upload writes no row. Pin it so it stays true.
4. `backend_consistency` before/after a drain: the count must fall to zero
   for enqueued hashes, and the repair arm must enqueue rather than delete.
5. Refcount: a same-content rewrite must leave `ref_count` unchanged, and
   `manifests_consistency` must report no mismatch after N repeats.
6. `just check`, `just test`, `just test-integration`, `just api-test`.

## Not in scope

- **Soft-undelete of blob content.** A queue with a delay window could
  double as one, and it is tempting. It is a product decision with its own
  UX, and trash already covers user-level undelete; conflating them would
  make the retention window a side effect of a reclamation knob.
- **Reworking the grace window.** Once intent is durable the grace window's
  original job — making the reupload race "vanishingly narrow" — is mostly
  done by construction, so it could probably shrink. Left alone until the
  queue is proven; changing two race-mitigations at once is how a race gets
  reintroduced.
