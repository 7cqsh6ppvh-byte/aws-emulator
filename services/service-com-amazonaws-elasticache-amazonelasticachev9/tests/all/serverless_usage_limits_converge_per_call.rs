// SPDX-License-Identifier: CC0-1.0

//! What a client that CHAINS lifecycle waits pays for the WHOLE walk, over the one surface
//! that is pure control plane: a serverless cache created, waited for, reconfigured, waited
//! for again, deleted, waited out — and then the refusals the name it no longer holds is owed.
//!
//! RULE: a report of this service answers the state the clock owes its records at the instant
//! it answers — it waits for nothing and it schedules nothing — so ONE read taken once the
//! outstanding change has fallen due reports the settled state; an integer member a request set
//! is reported back exactly as it was sent, at every stage and by every answer that carries it;
//! a member the request leaves out keeps the value the resource was running; and once the
//! resource is gone, every operation addressing its name is refused with the modelled not-found
//! fault naming it.
//!
//! Why a suite of its own: a client written against AWS waits for a lifecycle status by polling
//! the matching report on an AWS-sized interval (tens of seconds), so a flow that chains three
//! such waits — create, modify, delete — is where a report that answered the transient status
//! for a change already carried through would cost that client a whole interval per stage. What
//! this suite counts is CALLS, not seconds: exactly one read per stage, taken after the span
//! the clock owes that stage is MADE due rather than waited out
//! ([`release_pending_changes`], the harness's own time compression), so what it asserts is a
//! property of the emulator and not of how fast the host runs. The integer round trip rides
//! along, because the stage a client cannot reach without converging first is the one where it
//! reads back the value it just set.
//!
//! What it adds to its siblings: [`crate::report_converges_without_a_poll_interval`] counts the
//! reads of a CREATE (and of the snapshot round trip) and
//! [`crate::serverless_usage_limit_range`] pins the bounds and the refusals of the envelope
//! while polling for the status; neither drives the whole create → modify → delete chain of ONE
//! serverless cache with the usage limits read back at every stage and the two post-delete
//! refusals at the end.
//!
//! The rows are inputs, not one recorded request: they differ along what the rule generalises
//! over — which member of the envelope the modify moves and which it leaves alone, how far
//! apart the two bounds are (a wide range, a single value where `Minimum` equals `Maximum`, and
//! the published edges), and the magnitude of the integers (small, and the largest values this
//! service accepts, where a value carried through a narrower type or a float would round).
//!
//! Nothing here sleeps or polls: every assertion is made on an answer this service gave over
//! its own wire, and the span the clock owes each transition is made DUE through this crate's
//! own harness ([`crate::harness::release_pending_changes`]) rather than waited out — so what
//! the suite counts stays the number of CALLS a client makes, and the read it counts is still
//! the one that materialises the change. Waiting the span out instead would make the outcome a
//! function of how fast the host runs. The rows are one table ([`FLOWS`]) driven by one walk
//! ([`drive`]), with a test per row so the four flows run beside one another rather than one
//! after the other.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::harness::{assert_refusal, params, release_pending_changes, Emulator, Reply};

/// The form pairs one request sends beside its action, as [`params`] builds them.
type Pairs = Vec<(String, String)>;

/// The one unit a named storage limit is measured in, the single value `DataStorage$Unit`
/// publishes (`DATA_STORAGE_UNIT_VALUES`).
const STORAGE_UNIT: &str = "GB";

/// The engine the rows run on: a usage-limit envelope belongs to a serverless cache of any
/// engine `Engine` admits ("must be set to valkey, memcached or redis").
const ENGINE: &str = "valkey";

/// The largest `ECPUPerSecond` bound this service accepts, which is where the rows that test
/// magnitude put their ceiling. The member carries no modelled `@range`
/// (`smithy_query(query="shape",shape="ECPUPerSecond")`), and this is the value the accepted
/// envelopes of [`crate::serverless_usage_limit_range`] are written from.
const ECPU_MAX: i32 = 15_000_000;

/// The smallest `ECPUPerSecond` bound a row names: a cache runs capacity, so the floor is the
/// smallest positive value those same accepted envelopes use.
const ECPU_MIN: i32 = 1_000;

/// One flow: the envelope the create sends, and the envelope the modify asks for — with a
/// member the modify leaves out spelled `None`, because the rule says such a member keeps the
/// value the cache is running.
#[derive(Debug)]
struct Flow {
    case: &'static str,
    name: &'static str,
    create_storage: (i32, i32),
    create_ecpu: (i32, i32),
    modify_storage: Option<(i32, i32)>,
    modify_ecpu: Option<(i32, i32)>,
}

impl Flow {
    /// The envelope the cache runs after the modify: each member the modify named, and the one
    /// the create set for a member it did not.
    fn applied(&self) -> ((i32, i32), (i32, i32)) {
        (
            self.modify_storage.unwrap_or(self.create_storage),
            self.modify_ecpu.unwrap_or(self.create_ecpu),
        )
    }
}

/// The `CacheUsageLimits` pairs one request sends for the members it names: both bounds of
/// each, and the unit beside a storage limit.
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

/// Assert that `reply` reports the envelope `storage` / `ecpu` — every bound exactly as the
/// request spelled it, and the unit beside the storage bounds.
///
/// `stage` names which answer is being read, so a row that carries the integers through the
/// create and loses them on a later read says which call lost them.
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

/// The sentence a name this account holds no serverless cache under is refused with: the fixed
/// text around the name the request asked for.
fn not_found(name: &str) -> String {
    format!("Serverless cache with name {name} not found.")
}

/// `DescribeServerlessCaches` for the one cache `name` resolves to — ONE call, never a poll:
/// what this suite asserts is that one read is enough.
async fn describe(emulator: &Emulator, name: &str) -> Reply {
    emulator
        .call(
            "DescribeServerlessCaches",
            &params(&[("ServerlessCacheName", name)]),
        )
        .await
}

/// The subnets the ACCOUNT has, as Amazon EC2 — the owner of subnets, and the one source an
/// ElastiCache placement is resolved against — reports them, as the `SubnetIds` pairs a request
/// names them in.
///
/// A serverless cache is placed in subnets rather than in a cache subnet group, so every row
/// places its cache the way a client does.
async fn account_subnet_pairs(emulator: &Emulator) -> Pairs {
    let subnets: Vec<String> = emulator
        .account_subnets()
        .await
        .into_iter()
        .filter(|subnet| subnet.default_for_az)
        .take(3)
        .map(|subnet| subnet.id)
        .collect();
    assert!(
        subnets.len() >= 2,
        "EC2 must report the account's default subnets for a placement, got {subnets:?}"
    );
    subnets
        .iter()
        .enumerate()
        .map(|(index, id)| (format!("SubnetIds.SubnetId.{}", index + 1), id.clone()))
        .collect()
}

/// The flows, differing along what the rule generalises over: which member the modify moves,
/// how far apart the bounds are, where they sit against the published edges, and how large the
/// integers are.
const FLOWS: [Flow; 4] = [
    Flow {
        case: "both members widened",
        name: "converge-both-members",
        create_storage: (1, 12),
        create_ecpu: (1_000, 13_000),
        modify_storage: Some((2, 37)),
        modify_ecpu: Some((2_000, 42_000)),
    },
    Flow {
        case: "the storage ceiling moved to the published maximum, the ECPU envelope left alone",
        name: "converge-storage-only",
        create_storage: (4, 9),
        create_ecpu: (3_000, 8_000),
        modify_storage: Some((4, state::DATA_STORAGE_MAX_GB)),
        modify_ecpu: None,
    },
    Flow {
        case: "both members narrowed to a single value, the storage floor at the published \
               minimum",
        name: "converge-single-value",
        create_storage: (6, 6),
        create_ecpu: (7_000, 7_000),
        modify_storage: Some((state::DATA_STORAGE_MIN_GB, state::DATA_STORAGE_MIN_GB)),
        modify_ecpu: Some((ECPU_MIN, ECPU_MIN)),
    },
    Flow {
        case: "the largest integers this service accepts, which a narrower type or a float \
               would round",
        name: "converge-largest-integers",
        create_storage: (state::DATA_STORAGE_MIN_GB, state::DATA_STORAGE_MAX_GB),
        create_ecpu: (ECPU_MIN, ECPU_MAX),
        modify_storage: Some((state::DATA_STORAGE_MAX_GB - 1, state::DATA_STORAGE_MAX_GB)),
        modify_ecpu: Some((ECPU_MAX - 1, ECPU_MAX)),
    },
];

/// Walk one flow: create, ONE read, modify, ONE read, delete, ONE read, and the two refusals
/// the gone name is owed. Every stage asserts the rule's two halves at once — the status the
/// answer carries, and the envelope it reports.
async fn drive(row: &Flow) {
    let emulator = Emulator::new();
    let placement = account_subnet_pairs(&emulator).await;

    // Stage one: the create, which answers with the cache on its way up and with the envelope
    // it was given.
    let mut request = params(&[("ServerlessCacheName", row.name), ("Engine", ENGINE)]);
    request.extend(limits(Some(row.create_storage), Some(row.create_ecpu)));
    request.extend(placement);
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
    assert_envelope(
        row.case,
        "the create's own answer",
        &created,
        row.create_storage,
        row.create_ecpu,
    );

    // Stage two: the ONE read a client takes next, which must report the cache ready. The
    // create scheduled that status for the end of the span the clock owes it, so the span is
    // made due here; materialising it is still the read's own work, which is what this suite
    // counts.
    release_pending_changes(&emulator);
    let ready = describe(&emulator, row.name).await;
    assert_eq!(
        (ready.status, ready.text("Status")),
        (200, Some(state::SERVERLESS_STATUS_AVAILABLE)),
        "case {:?}: the ONE read after the create must report {:?}, got {} {}",
        row.case,
        state::SERVERLESS_STATUS_AVAILABLE,
        ready.status,
        ready.body
    );
    assert_envelope(
        row.case,
        "the one read after the create",
        &ready,
        row.create_storage,
        row.create_ecpu,
    );

    // Stage three: the reconfiguration, which answers with the cache MODIFYING and with the
    // envelope it ends up running — each bound the request named, and the stored one for a
    // member it did not.
    let (storage, ecpu) = row.applied();
    let mut request = params(&[("ServerlessCacheName", row.name)]);
    request.extend(limits(row.modify_storage, row.modify_ecpu));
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
    assert_envelope(row.case, "the modify's own answer", &modified, storage, ecpu);

    // Stage four: the ONE read after it, which must report the change applied and the cache
    // ready again, with the span the modify scheduled made due as above.
    release_pending_changes(&emulator);
    let applied = describe(&emulator, row.name).await;
    assert_eq!(
        (applied.status, applied.text("Status")),
        (200, Some(state::SERVERLESS_STATUS_AVAILABLE)),
        "case {:?}: the ONE read after the modify must report {:?}, got {} {}",
        row.case,
        state::SERVERLESS_STATUS_AVAILABLE,
        applied.status,
        applied.body
    );
    assert_envelope(
        row.case,
        "the one read after the modify",
        &applied,
        storage,
        ecpu,
    );

    // Stage five: the delete, which answers with the cache on its way out.
    let deleted = emulator
        .call(
            "DeleteServerlessCache",
            &params(&[("ServerlessCacheName", row.name)]),
        )
        .await;
    assert_eq!(
        deleted.status, 200,
        "case {:?}: DeleteServerlessCache must answer 200, got {} {}",
        row.case, deleted.status, deleted.body
    );
    assert_eq!(
        deleted.text("ServerlessCache/Status"),
        Some(state::SERVERLESS_STATUS_DELETING),
        "case {:?}: the delete must answer with the transient status {:?}, got {:?} in {}",
        row.case,
        state::SERVERLESS_STATUS_DELETING,
        deleted.text("ServerlessCache/Status"),
        deleted.body
    );

    // Stage six: the ONE read after the delete, which must report the name gone — the modelled
    // fault rather than a page still carrying the cache, with the span the delete scheduled
    // made due as above.
    release_pending_changes(&emulator);
    let gone = describe(&emulator, row.name).await;
    assert_refusal(
        row.case,
        &gone,
        404,
        "ServerlessCacheNotFoundFault",
        &not_found(row.name),
    );

    // And the same name is refused the same way by the operation that would change it: a
    // deleted cache is gone for every caller, not only for the reader.
    let refused = emulator
        .call(
            "ModifyServerlessCache",
            &params(&[
                ("ServerlessCacheName", row.name),
                ("Description", "a cache that is no longer there"),
            ]),
        )
        .await;
    assert_refusal(
        row.case,
        &refused,
        404,
        "ServerlessCacheNotFoundFault",
        &not_found(row.name),
    );
}

#[tokio::test]
async fn one_read_per_stage_carries_both_members_through_the_flow() {
    drive(&FLOWS[0]).await;
}

#[tokio::test]
async fn a_member_the_modify_leaves_alone_keeps_the_value_the_cache_runs() {
    drive(&FLOWS[1]).await;
}

#[tokio::test]
async fn an_envelope_whose_bounds_are_equal_rides_the_flow_unchanged() {
    drive(&FLOWS[2]).await;
}

#[tokio::test]
async fn the_largest_integers_the_service_accepts_round_trip_exactly() {
    drive(&FLOWS[3]).await;
}
