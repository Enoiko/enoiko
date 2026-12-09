-- Chunk reference fragments — `= ANY` vs `@>`, measured in the medium the
-- fragments are written in.
--
-- WHY SQL AND NOT A RUST BENCH. There is one, `benches/bench_chunk_ref_fragments.rs`,
-- and it reports the same thing. But `cargo bench` builds with `--features bench`
-- in the release-like bench profile, which is a different fingerprint from the
-- `--features dev` every other local command uses: a cold rebuild of the lib and
-- ~700 dependencies, then another one on the way back. That is minutes of
-- compilation to time two SQL strings that contain no Rust at all. This file is
-- seconds, and the numbers are the same.
--
-- WHAT IS BEING MEASURED. `scalar = ANY(array)` cannot use a GIN index;
-- `chunk_hashes @> ARRAY[x]` can. `idx_chunk_manifests_chunk_hashes_gin`
-- (`20260628000000_delta_upload_gin_index`) was created for the containment form
-- and its own comment says so, but both fragments in
-- `infrastructure/repositories/pg/blob_reference_sources.rs` were written with
-- `= ANY` and so never reached it. The counting one was rewritten in 6f6c14c1;
-- the existence one — `dedup_gc`'s phase-2 reap guard, evaluated per candidate
-- blob row — in the commit that added this file.
--
-- THE ABSENT CHUNK IS THE WORST CASE, not the popular one. For `EXISTS` there is
-- no early exit when nothing matches, so the scan runs to completion before
-- answering "no" — and that is the question the reap guard asks most, because it
-- asks about blobs it is about to delete.
--
-- READ THE PLAN, NOT ONLY THE TIME. `= ANY` should say `Seq Scan` at every scale,
-- because it has no other option. A timing says which is faster; only the plan
-- says why, and only the plan still means something if someone drops the index.
--
-- These queries are COPIES of the fragments, which is the same drift risk the
-- Rust bench carries: the unit test in `blob_reference_sources.rs` pins the live
-- spelling, so a drift shows up here as measuring something the server no longer
-- runs. Change the pair together.
--
-- RUN IT against a scratch database — it inserts ~338k rows and deletes them
-- again. The test container is the right target, never the dev sandbox on 5432:
--
--   ./tests/common/spawn-db.sh
--   PGHOST=localhost PGPORT=5433 PGUSER=oxicloud_test PGPASSWORD=oxicloud_test \
--       PGDATABASE=oxicloud_test bash tests/common/init-test-schema.sh
--   psql postgres://oxicloud_test:oxicloud_test@localhost:5433/oxicloud_test \
--       -f scripts/helpers/bench-chunk-ref-fragments.sql
--
-- Do not run it while `just api-test`, `just test-integration` or `just benchmark`
-- is in flight: they share this database and `spawn-db.sh` does `down -v`.

\timing on
\set scale 337928
\set dedup_share 10

-- ── seed ────────────────────────────────────────────────────────────────────
-- Set-based, so ~338k manifests land in one statement rather than one
-- round-trip each. `rpad(…, 64, 'z')` matches the VARCHAR(64) key width, and
-- the non-hex letters guarantee these can never collide with a real BLAKE3
-- hash — which is what makes the prefix delete at the bottom safe.
--
-- Every dedup_share-th manifest cites the hot chunk, so it is genuinely
-- heavily-deduplicated rather than merely present; the rest cite only their
-- own, giving the cited-once case a realistic neighbourhood to be found in.
DELETE FROM storage.chunk_manifests WHERE file_hash LIKE 'sqlbench-%';

INSERT INTO storage.chunk_manifests
      (file_hash, chunk_hashes, chunk_sizes, total_size, chunk_count,
       content_type, ref_count, referenced_at)
SELECT rpad('sqlbench-file-' || i, 64, 'z'),
       h,
       array_fill(1::bigint, ARRAY[cardinality(h)]),
       cardinality(h)::bigint,
       cardinality(h),
       'application/octet-stream',
       0,
       now()
  FROM generate_series(1, :scale) AS i,
       LATERAL (
         SELECT CASE WHEN i % :dedup_share = 0
                     THEN ARRAY[rpad('sqlbench-hot', 64, 'z'),
                                rpad('sqlbench-own-' || i, 64, 'z')]
                     ELSE ARRAY[rpad('sqlbench-own-' || i, 64, 'z')]
                END AS h
       ) AS a;

-- Without this the planner works from empty statistics and may decline the
-- index for reasons that have nothing to do with the two forms.
ANALYZE storage.chunk_manifests;

SELECT count(*) AS seeded_manifests
  FROM storage.chunk_manifests
 WHERE file_hash LIKE 'sqlbench-%';

-- ── EXISTS: the reap-guard shape ────────────────────────────────────────────

\echo '=== EXISTS / absent chunk — `= ANY` (no early exit, scans to the end) ==='
EXPLAIN (ANALYZE, BUFFERS)
SELECT EXISTS (SELECT 1 FROM storage.chunk_manifests cnt_m
                WHERE rpad('sqlbench-absent', 64, 'z') = ANY(cnt_m.chunk_hashes));

\echo '=== EXISTS / absent chunk — `@>` (GIN) ==='
EXPLAIN (ANALYZE, BUFFERS)
SELECT EXISTS (SELECT 1 FROM storage.chunk_manifests cnt_m
                WHERE cnt_m.chunk_hashes @> ARRAY[rpad('sqlbench-absent', 64, 'z')::text]);

\echo '=== EXISTS / hot chunk (cited by 1 in 10) — `= ANY` ==='
EXPLAIN (ANALYZE, BUFFERS)
SELECT EXISTS (SELECT 1 FROM storage.chunk_manifests cnt_m
                WHERE rpad('sqlbench-hot', 64, 'z') = ANY(cnt_m.chunk_hashes));

\echo '=== EXISTS / hot chunk — `@>` (GIN) ==='
EXPLAIN (ANALYZE, BUFFERS)
SELECT EXISTS (SELECT 1 FROM storage.chunk_manifests cnt_m
                WHERE cnt_m.chunk_hashes @> ARRAY[rpad('sqlbench-hot', 64, 'z')::text]);

-- ── COUNT: the consistency-sweep shape ──────────────────────────────────────
-- This is the form 6f6c14c1 already fixed; it is here so both forms of both
-- shapes come from one run, and as a check on the equivalence the integration
-- test asserts: a chunk cited twice by ONE manifest must count 1, not 2.

\echo '=== COUNT / hot chunk — `= ANY` ==='
EXPLAIN (ANALYZE, BUFFERS)
SELECT (SELECT COUNT(*) FROM storage.chunk_manifests cnt_m
          WHERE rpad('sqlbench-hot', 64, 'z') = ANY(cnt_m.chunk_hashes));

\echo '=== COUNT / hot chunk — `@>` (GIN) ==='
EXPLAIN (ANALYZE, BUFFERS)
SELECT (SELECT COUNT(*) FROM storage.chunk_manifests cnt_m
          WHERE cnt_m.chunk_hashes @> ARRAY[rpad('sqlbench-hot', 64, 'z')::text]);

\echo '=== both forms must agree, on all three cases ==='
SELECT label,
       (SELECT COUNT(*) FROM storage.chunk_manifests cnt_m
         WHERE probe = ANY(cnt_m.chunk_hashes))                        AS count_any,
       (SELECT COUNT(*) FROM storage.chunk_manifests cnt_m
         WHERE cnt_m.chunk_hashes @> ARRAY[probe::text])               AS count_containment,
       EXISTS (SELECT 1 FROM storage.chunk_manifests cnt_m
                WHERE probe = ANY(cnt_m.chunk_hashes))                 AS exists_any,
       EXISTS (SELECT 1 FROM storage.chunk_manifests cnt_m
                WHERE cnt_m.chunk_hashes @> ARRAY[probe::text])        AS exists_containment
  FROM (VALUES ('absent      ', rpad('sqlbench-absent', 64, 'z')),
               ('cited once  ', rpad('sqlbench-own-1', 64, 'z')),
               ('cited by 1/N', rpad('sqlbench-hot', 64, 'z')))
         AS cases(label, probe);

-- ── teardown ────────────────────────────────────────────────────────────────
-- Safe as a prefix delete only because of the synthetic key shape above.
DELETE FROM storage.chunk_manifests WHERE file_hash LIKE 'sqlbench-%';
ANALYZE storage.chunk_manifests;
