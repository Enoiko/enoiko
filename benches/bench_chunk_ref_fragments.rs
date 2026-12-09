//! Chunk reference fragments — `= ANY` vs `@>`, for both the counting and
//! the existence form.
//!
//! `scalar = ANY(array)` cannot use a GIN index; `chunk_hashes @> ARRAY[x]`
//! can. `idx_chunk_manifests_chunk_hashes_gin`
//! (`20260628000000_delta_upload_gin_index`) exists for the containment form
//! and its own comment says so, but two fragments in
//! `blob_reference_sources.rs` were written with `= ANY` and so never
//! reached it. The counting one was rewritten first; this bench exists
//! because the EXISTENCE one is the hotter of the two and had no numbers at
//! all.
//!
//! **Why a bench and not a test.** Both forms return the same answer — the
//! integration test in `blob_reference_sources.rs` asserts exactly that — so
//! no assertion can tell them apart. The only difference is the plan, and
//! the only honest evidence is a measurement. A reverted fragment still
//! passes every test in the tree.
//!
//! **The four cases, and why the absent chunk is the interesting one.**
//!
//! | case | `= ANY` must | `@>` must |
//! |---|---|---|
//! | cited by many manifests | scan until the first hit | probe the index |
//! | cited by exactly one | scan until that one row | probe the index |
//! | absent entirely | scan EVERY row to answer "no" | probe the index |
//!
//! For `EXISTS`, the absent chunk is the worst case by construction: there
//! is no early exit, so the scan runs to completion before returning false.
//! That is also the common case on the path this fragment actually sits on
//! — `dedup_gc`'s phase-2 reap guard asks "is anything still citing this?"
//! about blobs it is *about to delete*, where the expected answer is no.
//!
//! Run (needs a Postgres with the migrations applied; reads DATABASE_URL):
//!   cargo bench --features=bench --bench bench_chunk_ref_fragments
//!
//! **Point it at a scratch database, not your dev instance.** It inserts
//! BENCH_MANIFESTS synthetic manifests and deletes them again, which is a
//! lot of churn on a database you care about:
//!   DATABASE_URL=postgres://…:5433/oxicloud_test cargo bench --features=bench \
//!       --bench bench_chunk_ref_fragments
//!
//! Tunables (env): BENCH_MANIFESTS (50_000 — kernitus measured the counting
//!   form at 337_928), BENCH_DEDUP_SHARE (10, i.e. a tenth of manifests cite
//!   the hot chunk), BENCH_REPS (7, median reported after a warm-up pass).
use std::env;
use std::time::{Duration, Instant};

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

/// Synthetic manifest/chunk keys. Exactly 64 chars, the `VARCHAR(64)` PK
/// width, and the non-hex letters guarantee they can never collide with a
/// real BLAKE3 hash — the same guard `bench_blob_manifest` uses, and the
/// reason cleanup can delete by prefix without touching real rows.
const PREFIX: &str = "zzbenchfrag";

fn key(tag: &str, i: usize) -> String {
    let body = format!("{PREFIX}-{tag}-{i}");
    format!("{body:z<64}")
}

/// The two forms, written out rather than imported.
///
/// The fragments live in a private module of the lib, and a bench linking
/// the whole lib to read two `format!` templates would be a slower build
/// for no extra truth. The cost is that these must stay in step with
/// `blob_reference_sources.rs`; the unit test there pins the live spelling,
/// so a drift shows up as this bench measuring something the server no
/// longer runs. Keep the pair in the same commit.
fn exists_sql(form: Form) -> String {
    match form {
        Form::Any => "EXISTS (SELECT 1 FROM storage.chunk_manifests cnt_m \
                      WHERE $1 = ANY(cnt_m.chunk_hashes))"
            .to_string(),
        Form::Containment => "EXISTS (SELECT 1 FROM storage.chunk_manifests cnt_m \
                              WHERE cnt_m.chunk_hashes @> ARRAY[($1)::text])"
            .to_string(),
    }
}

fn count_sql(form: Form) -> String {
    match form {
        Form::Any => "(SELECT COUNT(*) FROM storage.chunk_manifests cnt_m \
                      WHERE $1 = ANY(cnt_m.chunk_hashes))"
            .to_string(),
        Form::Containment => "(SELECT COUNT(*) FROM storage.chunk_manifests cnt_m \
                              WHERE cnt_m.chunk_hashes @> ARRAY[($1)::text])"
            .to_string(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    /// What the fragments used to say: never index-eligible.
    Any,
    /// What they say now: GIN-eligible.
    Containment,
}

impl Form {
    fn label(self) -> &'static str {
        match self {
            Form::Any => "= ANY  (no index possible)",
            Form::Containment => "@>     (GIN eligible)",
        }
    }
}

#[derive(Clone, Copy)]
enum Shape {
    /// Counting form — `blobs_consistency`'s page and repair statements.
    Count,
    /// Existence form — `dedup_gc`'s phase-2 reap guard.
    Exists,
}

impl Shape {
    fn label(self) -> &'static str {
        match self {
            Shape::Count => "COUNT",
            Shape::Exists => "EXISTS",
        }
    }
}

async fn seed(pool: &PgPool, manifests: usize, dedup_share: usize) {
    cleanup(pool).await;

    let hot = key("hot", 0);
    let mut tx = pool.begin().await.expect("begin seed");
    for i in 0..manifests {
        // Every dedup_share-th manifest cites the hot chunk, so it is
        // genuinely heavily-deduplicated rather than merely present. The
        // rest cite only their own chunk, which gives the "cited once"
        // case a realistic neighbourhood to be found in.
        let own = key("own", i);
        let chunks: Vec<String> = if i % dedup_share == 0 {
            vec![hot.clone(), own.clone()]
        } else {
            vec![own.clone()]
        };
        let sizes: Vec<i64> = chunks.iter().map(|_| 1i64).collect();
        sqlx::query(
            "INSERT INTO storage.chunk_manifests
                 (file_hash, chunk_hashes, chunk_sizes, total_size,
                  chunk_count, content_type, ref_count, referenced_at)
             VALUES ($1, $2, $3, $4, $5, 'application/octet-stream', 0, now())
             ON CONFLICT (file_hash) DO NOTHING",
        )
        .bind(key("file", i))
        .bind(&chunks)
        .bind(&sizes)
        .bind(chunks.len() as i64)
        .bind(chunks.len() as i32)
        .execute(&mut *tx)
        .await
        .expect("seed manifest");
    }
    tx.commit().await.expect("commit seed");

    // ANALYZE, or the planner works from stale statistics and may decline
    // the index for reasons that have nothing to do with the two forms.
    sqlx::query("ANALYZE storage.chunk_manifests")
        .execute(pool)
        .await
        .expect("analyze");
}

async fn cleanup(pool: &PgPool) {
    sqlx::query("DELETE FROM storage.chunk_manifests WHERE file_hash LIKE $1")
        .bind(format!("{PREFIX}%"))
        .execute(pool)
        .await
        .expect("cleanup synthetic manifests");
}

async fn time_one(pool: &PgPool, shape: Shape, form: Form, chunk: &str) -> Duration {
    let frag = match shape {
        Shape::Count => count_sql(form),
        Shape::Exists => exists_sql(form),
    };
    let sql = format!("SELECT {frag}");
    let started = Instant::now();
    match shape {
        Shape::Count => {
            let _: i64 = sqlx::query_scalar(&sql)
                .bind(chunk)
                .fetch_one(pool)
                .await
                .expect("count fragment");
        }
        Shape::Exists => {
            let _: bool = sqlx::query_scalar(&sql)
                .bind(chunk)
                .fetch_one(pool)
                .await
                .expect("exists fragment");
        }
    }
    started.elapsed()
}

async fn median_of(pool: &PgPool, shape: Shape, form: Form, chunk: &str, reps: usize) -> Duration {
    // One warm-up, discarded: the first touch pays for cache misses that
    // every later run of either form avoids, so including it flatters
    // whichever form happens to go second.
    let _ = time_one(pool, shape, form, chunk).await;

    let mut runs = Vec::with_capacity(reps);
    for _ in 0..reps {
        runs.push(time_one(pool, shape, form, chunk).await);
    }
    runs.sort_unstable();
    runs[runs.len() / 2]
}

/// The plan is the actual claim, so print it rather than inferring it from
/// a timing. A seq scan at this scale and an index probe differ by orders
/// of magnitude, but only the plan says WHY — and only the plan stays
/// meaningful if someone drops the index.
async fn plan_line(pool: &PgPool, shape: Shape, form: Form, chunk: &str) -> String {
    let frag = match shape {
        Shape::Count => count_sql(form),
        Shape::Exists => exists_sql(form),
    };
    let rows: Vec<String> = sqlx::query_scalar(&format!("EXPLAIN SELECT {frag}"))
        .bind(chunk)
        .fetch_all(pool)
        .await
        .expect("explain");
    rows.iter()
        .find(|l| l.contains("Scan"))
        .map(|l| l.trim().to_string())
        .unwrap_or_else(|| "<no scan node>".to_string())
}

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    let url = env::var("DATABASE_URL").expect("DATABASE_URL must be set");
    let manifests: usize = env::var("BENCH_MANIFESTS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(50_000);
    let dedup_share: usize = env::var("BENCH_DEDUP_SHARE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10)
        .max(1);
    let reps: usize = env::var("BENCH_REPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(7)
        .max(1);

    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .expect("connect");

    println!("\n###########################################################");
    println!("# chunk reference fragments: `= ANY` vs `@>`");
    println!("# manifests={manifests}  hot chunk cited by 1/{dedup_share}  reps={reps}");
    println!("# median per query, after a discarded warm-up");
    println!("###########################################################\n");

    println!("seeding {manifests} synthetic manifests…");
    seed(&pool, manifests, dedup_share).await;

    let hot = key("hot", 0);
    let lonely = key("own", manifests.saturating_sub(1));
    let absent = key("absent", 0);

    for shape in [Shape::Exists, Shape::Count] {
        println!("── {} ─────────────────────────────────", shape.label());
        for (case, chunk) in [
            ("absent      ", &absent),
            ("cited once  ", &lonely),
            ("cited by 1/N", &hot),
        ] {
            let mut best: Option<Duration> = None;
            for form in [Form::Any, Form::Containment] {
                let med = median_of(&pool, shape, form, chunk, reps).await;
                let plan = plan_line(&pool, shape, form, chunk).await;
                let speedup = match best {
                    Some(b) if med.as_secs_f64() > 0.0 => {
                        format!("  {:.1}× faster", b.as_secs_f64() / med.as_secs_f64())
                    }
                    _ => String::new(),
                };
                println!(
                    "  {case}  {}  {:>9.3} ms{speedup}",
                    form.label(),
                    med.as_secs_f64() * 1000.0
                );
                println!("                 plan: {plan}");
                if form == Form::Any {
                    best = Some(med);
                }
            }
        }
        println!();
    }

    println!("cleaning up…");
    cleanup(&pool).await;
    println!(
        "\n(`= ANY` can never use idx_chunk_manifests_chunk_hashes_gin, so its\n\
         plan line should say Seq Scan at any scale. The absent case is the\n\
         worst for EXISTS: no early exit, so the scan runs to completion —\n\
         and it is the case dedup_gc's reap guard asks about most.)"
    );
}
