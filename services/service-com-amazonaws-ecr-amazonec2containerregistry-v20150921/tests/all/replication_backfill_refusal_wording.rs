// SPDX-License-Identifier: CC0-1.0

//! How the replication-backfill surface WORDS a refusal.
//!
//! The rule under test: a refusal about one of this registry's backfills names the backfill
//! by the lowercase label of the member the request named it by and the registry it was
//! looked for in — the construction every other "does not exist in the registry with id"
//! refusal of this service follows — and states the condition that refused the call rather
//! than the stored status value behind it.
//!
//! So every operation that addresses ONE backfill by its id words a miss identically, with
//! the id taken from the REQUEST and the registry from the store; and a stop refused because
//! the backfill is in no status to be stopped says what about that backfill refuses the stop:
//! it has already ended, or it is already stopping (its replications in flight "continue to
//! completion", so it has not ended yet).
//!
//! The rows differ along what the rule generalises over: which operation was called, the form
//! of the id the request carried, and which status refuses the stop. Nothing here waits for a
//! span of wall clock: the terminal rows poll for the CONDITION, and the stopping row states
//! the instant the backfill's own record says its preparation was owed.

use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_ecr_amazonec2containerregistry_v20150921 as ecr;
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{at, emulator, emulator_with_engine, ok, ok_until, refused, REGION, REGISTRY_ID};

use ecr::ops::types::ReplicationDestination;
use ecr::state;
use ecr::state::replication_backfill as backfill;

/// The Region the backfills of these cases replicate to: not the Region the harness signs
/// for, because a registry cannot replicate to itself.
const DESTINATION_REGION: &str = "us-east-2";

/// Ids of the shape `ReplicationBackfillId` models
/// (`^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$`, from
/// `smithy_query(query="operation", operation="StopReplicationBackfill")`) that this registry
/// never minted: the hex of the pattern in both cases, an all-zero id and an all-`f` one, so
/// the refusal is shown to carry back whatever form the request named.
const UNMINTED_IDS: [&str; 4] = [
    "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0",
    "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE",
    "00000000-0000-0000-0000-000000000000",
    "ffffffff-ffff-ffff-ffff-ffffffffffff",
];

/// The operations that address ONE backfill of the registry by its id, which is the set the
/// not-found wording has to be the same across.
const ADDRESSED_BY_ID: [&str; 2] = [
    "DescribeReplicationBackfillResults",
    "StopReplicationBackfill",
];

/// One replication destination, as a request carries it.
fn destination(region: &str) -> Value {
    json!({"region": region, "registryId": REGISTRY_ID})
}

/// The same destination as a stored record names it.
fn destination_record(region: &str) -> ReplicationDestination {
    ReplicationDestination {
        region: region.to_string(),
        registry_id: REGISTRY_ID.to_string(),
    }
}

/// Configure replication to `region`, which is what makes a backfill into it startable.
async fn given_configuration(router: &MultiServiceRouter, case: &str, region: &str) {
    ok(
        router,
        case,
        "PutReplicationConfiguration",
        &json!({
            "replicationConfiguration": {
                "rules": [{"destinations": [destination(region)]}],
            },
        }),
    )
    .await;
}

/// Start a backfill into `region` and answer the id it was minted with.
async fn given_backfill(router: &MultiServiceRouter, case: &str, region: &str) -> String {
    let started = ok(
        router,
        case,
        "StartReplicationBackfill",
        &json!({"destination": destination(region)}),
    )
    .await;
    at(&started, "/replicationBackfillId")
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the start must mint an id, got {started:?}"))
        .to_string()
}

/// Read the backfill `id` again and again until it has ENDED — the condition, rather than a
/// span of wall clock — and answer that answer.
async fn described_once_ended(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    ok_until(
        router,
        case,
        "DescribeReplicationBackfillResults",
        &json!({"replicationBackfillId": id}),
        |answer| at(answer, "/endedAt") != Value::Null,
    )
    .await
}

/// The sentence a refusal about an id no backfill of this registry answers to carries.
fn not_found_message(id: &str) -> String {
    format!(
        "The replication backfill with id '{id}' does not exist in the registry with id \
         '{REGISTRY_ID}'"
    )
}

/// The sentence a refused stop carries: the backfill, the registry, and what about it refuses
/// the stop.
fn cannot_be_stopped_message(id: &str, refusal: &str) -> String {
    format!(
        "The replication backfill with id '{id}' in the registry with id '{REGISTRY_ID}' \
         {refusal} and cannot be stopped"
    )
}

/// Every operation that addresses a backfill by its id refuses an id no backfill of the
/// registry answers to the same way — the modelled `ReplicationBackfillNotFoundException`,
/// naming the id the REQUEST carried and the registry it was looked for in — whatever form
/// that id took, and whether or not the registry holds backfills of its own.
#[tokio::test]
async fn an_unminted_id_is_refused_the_same_way_by_every_operation_that_takes_one() {
    let router = emulator();
    let case = "an id no backfill of the registry answers to";
    given_configuration(&router, case, DESTINATION_REGION).await;
    // A backfill of its own, so a miss is a miss of THAT id rather than of an empty registry.
    let minted = given_backfill(&router, case, DESTINATION_REGION).await;

    for operation in ADDRESSED_BY_ID {
        for id in UNMINTED_IDS {
            let case = format!("{operation} asked about {id}");
            assert_ne!(
                id.to_ascii_lowercase(),
                minted.to_ascii_lowercase(),
                "case {case:?}: this case needs an id the registry did not mint, got {minted:?}"
            );
            let refusal = refused(
                &router,
                &case,
                operation,
                &json!({"replicationBackfillId": id}),
                "ReplicationBackfillNotFoundException",
            )
            .await;
            assert_eq!(
                at(&refusal, "/message"),
                json!(not_found_message(id)),
                "case {case:?}: expected {:?}, got {refusal:?}",
                not_found_message(id)
            );
        }
    }
}

/// A stop of a backfill that has already reached a terminal status is refused as one that has
/// already ended — whichever terminal status it reached, and whether it got there by
/// completing or by being stopped.
#[tokio::test]
async fn a_stop_of_a_backfill_that_has_already_ended_says_so() {
    for (case, stop_first, expected_status) in [
        (
            "a stop of a backfill that completed",
            false,
            backfill::BACKFILL_STATUS_COMPLETE,
        ),
        (
            "a stop of a backfill that was already stopped",
            true,
            backfill::BACKFILL_STATUS_STOPPED,
        ),
    ] {
        let router = emulator();
        given_configuration(&router, case, DESTINATION_REGION).await;
        let id = given_backfill(&router, case, DESTINATION_REGION).await;
        if stop_first {
            ok(
                &router,
                case,
                "StopReplicationBackfill",
                &json!({"replicationBackfillId": &id}),
            )
            .await;
        }

        let ended = described_once_ended(&router, case, &id).await;
        assert_eq!(
            at(&ended, "/status"),
            json!(expected_status),
            "case {case:?}: expected the backfill to end {expected_status}, got {ended:?}"
        );

        let refusal = refused(
            &router,
            case,
            "StopReplicationBackfill",
            &json!({"replicationBackfillId": &id}),
            "ReplicationBackfillInvalidStatusException",
        )
        .await;
        let expected = cannot_be_stopped_message(&id, "has already ended");
        assert_eq!(
            at(&refusal, "/message"),
            json!(expected),
            "case {case:?}: expected {expected:?}, got {refusal:?}"
        );
    }
}

/// A stop of a backfill that is already STOPPING is refused for THAT instead: its replications
/// in flight continue to completion, so it has not ended, and the refusal says what it is
/// doing rather than claiming an end it has not reached.
///
/// Driven through the store so the status is stated rather than waited for: the instant the
/// record itself says the preparation was owed is what carries the backfill into the status
/// whose replications are in flight, and one hold of the store keeps the clock out of the
/// sequence.
#[tokio::test]
async fn a_stop_of_a_backfill_already_stopping_says_so() {
    let (router, engine) = emulator_with_engine();
    let case = "a stop of a backfill already stopping";
    given_configuration(&router, case, DESTINATION_REGION).await;

    let store = state::service_state(&*engine).expect("the ecr store is reachable");
    let (id, stopping, fault) = {
        let mut store = store.lock();
        let started = store
            .start_replication_backfill(
                REGION,
                destination_record(DESTINATION_REGION),
                SystemTime::now(),
            )
            .unwrap_or_else(|fault| panic!("case {case:?}: the start was refused: {fault:?}"));
        // The instant this backfill's own record says its preparation fell due: past it the
        // backfill is replicating, which is the status a stop leaves STOPPING.
        let prepared_at = started.prepare_due_at;
        store.settle_replication_backfills(prepared_at);
        let stopping = store
            .stop_replication_backfill(&started.id, prepared_at)
            .unwrap_or_else(|fault| panic!("case {case:?}: the stop was refused: {fault:?}"));
        let fault = store
            .stop_replication_backfill(&started.id, prepared_at)
            .expect_err("a second stop of a stopping backfill is refused");
        (started.id, stopping.status, fault)
    };

    assert_eq!(
        stopping,
        backfill::BACKFILL_STATUS_STOPPING,
        "case {case:?}: a stop of a replicating backfill must leave it STOPPING, got {stopping}"
    );
    let expected = cannot_be_stopped_message(&id, "is already stopping");
    assert_eq!(
        fault.message(),
        expected,
        "case {case:?}: expected {expected:?}, got {:?}",
        fault.message()
    );
}
