// SPDX-License-Identifier: CC0-1.0

//! What the PAGE report of this service answers for the caches it carries, inside the span a
//! lifecycle change is owed over and once that change has fallen due.
//!
//! The rule under test: a report of this service answers every record its answer carries at
//! the state the clock owes that record at the instant it answers — it waits for nothing and
//! it advances nothing — so ONE read taken once an outstanding change has fallen due reports
//! the settled status for EVERY cache it carries, whichever reader took it, and a read taken
//! while the change is still outstanding reports the transient status and leaves it
//! outstanding however many times it is repeated. `ServerlessCache$Status` is "the current
//! status of the serverless cache", whose allowed values are `CREATING`, `AVAILABLE`,
//! `DELETING`, `CREATE-FAILED` and `MODIFYING`
//! (`smithy_query(query="shape",shape="ServerlessCache")`).
//!
//! What it adds to its siblings: [`crate::first_read_sees_the_settled_state`] and
//! [`crate::serverless_usage_limits_converge_per_call`] count the reads of a flow whose every
//! read addresses ONE cache by name (`DescribeServerlessCaches$ServerlessCacheName`), and
//! [`crate::report_converges_without_a_poll_interval`] polls the same per-name reader; none of
//! them reads the ACCOUNT's page — the answer a request that names no cache is owed, which is
//! "information on all the serverless caches belonging to this Amazon Web Services account"
//! — so none of them would notice a report that settled only the record a request named it
//! for. The page is also where one read has to settle SEVERAL records at once, which is the
//! part of the rule a per-name read cannot show.
//!
//! Nothing here sleeps and nothing polls: the span the clock owes a change is held out of
//! reach ([`crate::harness::hold_pending_changes`]) or made due
//! ([`crate::harness::release_pending_changes`]) through this crate's own harness, so what
//! these tests assert is a property of the emulator rather than of how fast the host runs.
//! Every assertion is made on an answer this service gave over its own wire.
//!
//! The rows are inputs, not one recorded request: they differ along the engine the cache runs
//! ([`Cache`], over the three engines `Engine` admits), how far apart the two bounds of its
//! usage-limit envelope sit (a wide range, the published edges, a single value where
//! `Minimum` equals `Maximum`) and the magnitude of the integers (small, and the largest this
//! service accepts).

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::harness::{
    hold_pending_changes, params, release_pending_changes, Emulator, Reply, ECPU_PER_SECOND_MAX,
    ECPU_PER_SECOND_MIN,
};

/// The form pairs one request sends beside its action, as [`params`] builds them.
type Pairs = Vec<(String, String)>;

/// The one unit a named storage limit is measured in, the single value `DataStorage$Unit`
/// publishes (`state::DATA_STORAGE_UNIT_VALUES`).
const STORAGE_UNIT: &str = "GB";

/// One cache a row creates: its name, the engine it runs, the envelope the create sends and
/// the storage envelope the modify later asks for.
///
/// The modify names the storage member only, so the ECPU bounds the create set are what the
/// cache keeps running — a member a request leaves out keeps its stored value.
#[derive(Debug)]
struct Cache {
    case: &'static str,
    name: &'static str,
    engine: &'static str,
    storage: (i32, i32),
    ecpu: (i32, i32),
    modified_storage: (i32, i32),
}

/// The caches the account holds in each test, differing along what the rule generalises over:
/// the engine, the spread of the envelope's bounds and the magnitude of its integers.
///
/// `Engine` "must be set to valkey, memcached or redis"
/// (`smithy_query(query="doc",shape="CreateServerlessCacheRequest",member="Engine")`), and all
/// three are here: the status a report answers is the cache's lifecycle and not its engine, so
/// the rule holds for an engine this emulator serves a wire for and for one it does not.
const CACHES: [Cache; 3] = [
    Cache {
        case: "valkey, a wide envelope at the published edges",
        name: "page-settles-valkey",
        engine: "valkey",
        storage: (state::DATA_STORAGE_MIN_GB, state::DATA_STORAGE_MAX_GB),
        ecpu: (ECPU_PER_SECOND_MIN, ECPU_PER_SECOND_MAX),
        modified_storage: (2, 12),
    },
    Cache {
        case: "redis, both members narrowed to a single value",
        name: "page-settles-redis",
        engine: "redis",
        storage: (6, 6),
        ecpu: (7_000, 7_000),
        modified_storage: (state::DATA_STORAGE_MIN_GB, state::DATA_STORAGE_MIN_GB),
    },
    Cache {
        case: "memcached, the largest integers this service accepts",
        name: "page-settles-memcached",
        engine: "memcached",
        storage: (state::DATA_STORAGE_MAX_GB - 1, state::DATA_STORAGE_MAX_GB),
        ecpu: (ECPU_PER_SECOND_MAX - 1, ECPU_PER_SECOND_MAX),
        modified_storage: (state::DATA_STORAGE_MAX_GB, state::DATA_STORAGE_MAX_GB),
    },
];

/// The `CacheUsageLimits` pairs a request sends for the members it names: both bounds of each,
/// and the unit beside a storage limit.
fn limits(storage: Option<(i32, i32)>, ecpu: Option<(i32, i32)>) -> Pairs {
    let mut pairs = Pairs::new();
    if let Some((minimum, maximum)) = storage {
        pairs.push((
            "CacheUsageLimits.DataStorage.Unit".to_string(),
            STORAGE_UNIT.to_string(),
        ));
        pairs.push((
            "CacheUsageLimits.DataStorage.Minimum".to_string(),
            minimum.to_string(),
        ));
        pairs.push((
            "CacheUsageLimits.DataStorage.Maximum".to_string(),
            maximum.to_string(),
        ));
    }
    if let Some((minimum, maximum)) = ecpu {
        pairs.push((
            "CacheUsageLimits.ECPUPerSecond.Minimum".to_string(),
            minimum.to_string(),
        ));
        pairs.push((
            "CacheUsageLimits.ECPUPerSecond.Maximum".to_string(),
            maximum.to_string(),
        ));
    }
    pairs
}

/// Create one row's cache, and assert the create answers with it on its way up.
async fn create(emulator: &Emulator, row: &Cache) {
    let mut request = params(&[("ServerlessCacheName", row.name), ("Engine", row.engine)]);
    request.extend(limits(Some(row.storage), Some(row.ecpu)));
    let created = emulator.call("CreateServerlessCache", &request).await;
    assert_eq!(
        created.status, 200,
        "case {:?}: CreateServerlessCache must answer 200, got {} {}",
        row.case, created.status, created.body
    );
    assert_eq!(
        created.text("ServerlessCache/Status"),
        Some(state::SERVERLESS_STATUS_CREATING),
        "case {:?}: the create must answer with the transient status {:?}, got {:?} in {}",
        row.case,
        state::SERVERLESS_STATUS_CREATING,
        created.text("ServerlessCache/Status"),
        created.body
    );
}

/// The ACCOUNT's page: `DescribeServerlessCaches` naming no cache, which is "information on
/// all the serverless caches belonging to this Amazon Web Services account". ONE call, never a
/// poll.
async fn page(emulator: &Emulator) -> Reply {
    emulator.call("DescribeServerlessCaches", &params(&[])).await
}

/// `DescribeServerlessCaches` for the one cache a name resolves to — ONE call, never a poll.
async fn by_name(emulator: &Emulator, name: &str) -> Reply {
    emulator
        .call(
            "DescribeServerlessCaches",
            &params(&[("ServerlessCacheName", name)]),
        )
        .await
}

/// The status the page reports for each cache it carries, keyed by the cache's own name.
///
/// Read off the element paths in document order: a page carries one `member` per cache, whose
/// `ServerlessCacheName` precedes its `Status` (the member order of `ServerlessCache`), so a
/// page that reported one cache's status for another's name would not line up here.
fn page_statuses(reply: &Reply) -> Vec<(String, String)> {
    let mut reported: Vec<(String, String)> = Vec::new();
    let mut named: Option<String> = None;
    for (path, text) in &reply.nodes {
        if path.ends_with("/ServerlessCacheName") {
            named = Some(text.clone());
        } else if path.ends_with("/Status") {
            if let Some(name) = named.take() {
                reported.push((name, text.clone()));
            }
        }
    }
    reported
}

/// Assert the page carries exactly the rows' caches, each reporting `status`.
fn assert_page_reports(stage: &str, reply: &Reply, status: &str) {
    assert_eq!(
        reply.status, 200,
        "{stage}: the page must answer 200, got {} {}",
        reply.status, reply.body
    );
    let reported = page_statuses(reply);
    for row in &CACHES {
        let found = reported
            .iter()
            .find(|(name, _)| name == row.name)
            .map(|(_, status)| status.as_str());
        assert_eq!(
            found,
            Some(status),
            "case {:?}: {stage} must report {:?} for {}, got {found:?} in {}",
            row.case,
            status,
            row.name,
            reply.body
        );
    }
    assert_eq!(
        reported.len(),
        CACHES.len(),
        "{stage}: the page must carry the account's {} caches and nothing else, got {reported:?}",
        CACHES.len()
    );
}

/// Assert `reply` reports the envelope `storage` / `ecpu` — every bound exactly as the request
/// spelled it, and the unit beside the storage bounds.
///
/// `stage` names which answer is being read, so a row that carries the integers through one
/// reader and loses them in another says which call lost them.
fn assert_envelope(case: &str, stage: &str, reply: &Reply, storage: (i32, i32), ecpu: (i32, i32)) {
    let expected = [
        ("DataStorage/Unit", STORAGE_UNIT.to_string()),
        ("DataStorage/Minimum", storage.0.to_string()),
        ("DataStorage/Maximum", storage.1.to_string()),
        ("ECPUPerSecond/Minimum", ecpu.0.to_string()),
        ("ECPUPerSecond/Maximum", ecpu.1.to_string()),
    ];
    for (suffix, value) in &expected {
        assert_eq!(
            reply.text(suffix),
            Some(value.as_str()),
            "case {case:?}: {stage} must report {suffix} {value:?}, got {:?} in {}",
            reply.text(suffix),
            reply.body
        );
    }
}

#[tokio::test]
async fn one_page_read_reports_every_cache_the_clock_has_settled() {
    let emulator = Emulator::new();
    for row in &CACHES {
        create(&emulator, row).await;
    }

    // The creates scheduled each cache's `available` for the end of the span the clock owes
    // it; the span is made due here and materialising it is still the read's own work, which
    // is what this test counts.
    release_pending_changes(&emulator);
    let settled = page(&emulator).await;
    assert_page_reports(
        "the ONE page read after the creates",
        &settled,
        state::SERVERLESS_STATUS_AVAILABLE,
    );

    // The read MATERIALISED the change rather than dressing it up for one answer: the reader
    // that addresses each cache by name reports the same settled status, with the envelope the
    // create was given.
    for row in &CACHES {
        let named = by_name(&emulator, row.name).await;
        assert_eq!(
            (named.status, named.text("Status")),
            (200, Some(state::SERVERLESS_STATUS_AVAILABLE)),
            "case {:?}: the per-name read after the page must report {:?}, got {} {}",
            row.case,
            state::SERVERLESS_STATUS_AVAILABLE,
            named.status,
            named.body
        );
        assert_envelope(
            row.case,
            "the per-name read after the page",
            &named,
            row.storage,
            row.ecpu,
        );
    }
}

#[tokio::test]
async fn a_page_read_inside_the_span_reports_the_phase_and_advances_nothing() {
    let emulator = Emulator::new();
    for row in &CACHES {
        create(&emulator, row).await;
    }

    // The change is held out of reach, so what the page answers is about the rule and not
    // about how fast the host runs: a report of records the clock still owes a change answers
    // the phase they are in.
    hold_pending_changes(&emulator);
    let inside = page(&emulator).await;
    assert_page_reports(
        "a page read inside the span",
        &inside,
        state::SERVERLESS_STATUS_CREATING,
    );

    // And reading again changes nothing: a report is an observation of the clock, so it
    // neither advances a change nor brings one forward.
    let again = page(&emulator).await;
    assert_page_reports(
        "a second page read inside the span",
        &again,
        state::SERVERLESS_STATUS_CREATING,
    );
    for row in &CACHES {
        let named = by_name(&emulator, row.name).await;
        assert_eq!(
            (named.status, named.text("Status")),
            (200, Some(state::SERVERLESS_STATUS_CREATING)),
            "case {:?}: the per-name read inside the span must report {:?}, got {} {}",
            row.case,
            state::SERVERLESS_STATUS_CREATING,
            named.status,
            named.body
        );
    }

    // Once the clock has made the change due, the first page read answers it — the two halves
    // of the rule over the same caches and the same reader.
    release_pending_changes(&emulator);
    let settled = page(&emulator).await;
    assert_page_reports(
        "the first page read past the span",
        &settled,
        state::SERVERLESS_STATUS_AVAILABLE,
    );
}

#[tokio::test]
async fn a_modify_settles_to_the_first_page_read_with_the_envelope_it_asked_for() {
    let emulator = Emulator::new();
    for row in &CACHES {
        create(&emulator, row).await;
    }
    release_pending_changes(&emulator);
    assert_page_reports(
        "the page read the modifies are issued from",
        &page(&emulator).await,
        state::SERVERLESS_STATUS_AVAILABLE,
    );

    // Each cache is reconfigured, and each modify answers with its cache MODIFYING: the
    // storage envelope the request names moves, the ECPU envelope it leaves out keeps the
    // value the cache is running.
    for row in &CACHES {
        let mut request = params(&[("ServerlessCacheName", row.name)]);
        request.extend(limits(Some(row.modified_storage), None));
        let modified = emulator.call("ModifyServerlessCache", &request).await;
        assert_eq!(
            modified.status, 200,
            "case {:?}: ModifyServerlessCache must answer 200, got {} {}",
            row.case, modified.status, modified.body
        );
        assert_eq!(
            modified.text("ServerlessCache/Status"),
            Some(state::SERVERLESS_STATUS_MODIFYING),
            "case {:?}: the modify must answer with the transient status {:?}, got {:?} in {}",
            row.case,
            state::SERVERLESS_STATUS_MODIFYING,
            modified.text("ServerlessCache/Status"),
            modified.body
        );
    }

    // ONE page read settles every one of them: the change each modify started is the clock's
    // to carry, and the first report past its due instant answers it.
    release_pending_changes(&emulator);
    assert_page_reports(
        "the ONE page read after the modifies",
        &page(&emulator).await,
        state::SERVERLESS_STATUS_AVAILABLE,
    );

    for row in &CACHES {
        let named = by_name(&emulator, row.name).await;
        assert_eq!(
            (named.status, named.text("Status")),
            (200, Some(state::SERVERLESS_STATUS_AVAILABLE)),
            "case {:?}: the per-name read after the modify must report {:?}, got {} {}",
            row.case,
            state::SERVERLESS_STATUS_AVAILABLE,
            named.status,
            named.body
        );
        assert_envelope(
            row.case,
            "the read after the modify",
            &named,
            row.modified_storage,
            row.ecpu,
        );
    }
}
