// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the source servers a DRS Recovery Plan `SERVER` step
//! recovers: which servers such a step may be composed out of, how a step naming
//! servers the account does not hold is refused, and that the refusal writes nothing.
//!
//! Every test drives the service the way the router does — one buffered
//! `http::Request` per call through `MultiServiceRouter::dispatch` — so what is asserted
//! is the wire behaviour (status, error code, JSON body), not a handler's Rust return
//! value. The harness (the router, `call_in`, `Answer`) is the one
//! `replication_configuration_template_lifecycle` builds; the engine it hands back is
//! written directly in the one place no implemented operation reaches, registering a
//! source server (the replication agent does that, and this emulator does not model it).
//!
//! The rule under test, asserted over a TABLE of inputs rather than one recorded
//! request:
//!
//! * a request that names source servers by ARN is served only when every named server
//!   resolves to a source server this account holds; one naming any that do not resolve
//!   is refused IN WHOLE with HTTP 400 `ValidationException`, whose message is the
//!   service's fixed text for that refusal followed by the `sourceServerID` of each ARN
//!   it could not resolve, and nothing is written — not the step, and not the
//!   `clientToken` the refused request carried.
//!
//! A `SERVER` step names servers by `RecoveryPlanServer$serverArn`; a `WAIT` step names
//! none, so there is nothing for it to resolve and it is never refused on this.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::ComAmazonawsDrsElasticdisasterrecoveryserviceState as DrsState;
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::SourceServerRecord;
use smithy_server_runtime::MultiServiceRouter;

use crate::recovery_plan_lifecycle::{arn_of, text};
use crate::replication_configuration_template_lifecycle::{call_in, drs_with_engine, Answer};

/// The Region every request in this suite signs for, except the rows that pin an ARN's
/// Region segment.
const REGION: &str = "eu-west-1";

/// The account id every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`),
/// which every ARN it reports carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The fixed text AWS refuses a request naming source servers it cannot resolve with,
/// followed by the ids it could not resolve.
const SERVERS_NOT_FOUND_PREFIX: &str = "Source servers not found or not accessible: ";

/// The `reason` this service reports for a request it refuses on one of its fields.
const FIELD_VALIDATION_FAILED: &str = "FIELD_VALIDATION_FAILED";

/// How many source servers the account of this suite holds: enough that a row can name
/// the greatest number of servers `ServerStepConfiguration$servers` allows
/// (`@length(min: 1, max: 100)`) and have all but one of them resolve.
const SERVERS_HELD: usize = 100;

/// A `sourceServerID` of this account: the model's `SourceServerID` is
/// `^s-[0-9a-zA-Z]{17}$` (length 19..19).
fn source_server_id(index: usize) -> String {
    format!("s-{index:0>17}")
}

/// The ARN of a source server of this account, under [`REGION`]: the model's
/// `SourceServerARN` pattern is
/// `^arn:(?:[0-9a-zA-Z_-]+:){3}([0-9]{12,}):source-server/(s-[0-9a-zA-Z]{17})$`.
fn source_server_arn(index: usize) -> String {
    format!(
        "arn:aws:drs:{REGION}:{ACCOUNT}:source-server/{}",
        source_server_id(index)
    )
}

/// The router of this suite, over a store holding [`SERVERS_HELD`] source servers.
///
/// A source server is registered by the replication agent, which this emulator does not
/// model, so the one way to hold one is to write the store directly.
fn drs_holding_source_servers() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = drs_with_engine();
    {
        let state = engine.state::<DrsState>();
        let mut store = state.lock();
        for index in 0..SERVERS_HELD {
            let id = source_server_id(index);
            store.source_servers.insert(
                id.clone(),
                SourceServerRecord {
                    source_server_id: id,
                    arn: source_server_arn(index),
                    ..SourceServerRecord::default()
                },
            );
        }
    }
    (router, engine)
}

/// A `SERVER` type `configuration` recovering the servers `arns` names.
fn server_config(arns: &[String]) -> Value {
    let servers: Vec<Value> = arns
        .iter()
        .map(|arn| json!({"serverArn": arn}))
        .collect();
    json!({"serverStepConfiguration": {"servers": servers}})
}

/// Create a plan and answer the ARN it minted.
async fn create_plan(router: &MultiServiceRouter, name: &str) -> String {
    let answer = call_in(router, REGION, "CreateRecoveryPlan", &json!({"name": name})).await;
    assert_eq!(
        answer.status, 201,
        "create plan {name:?}: expected 201, got {answer:?}"
    );
    arn_of(&answer)
}

/// `CreateRecoveryPlanStep` with `body`.
async fn create_step(router: &MultiServiceRouter, body: &Value) -> Answer {
    call_in(router, REGION, "CreateRecoveryPlanStep", body).await
}

/// The steps one plan holds, through `ListRecoveryPlanSteps`.
async fn steps_of(router: &MultiServiceRouter, case: &str, plan_arn: &str) -> Vec<Value> {
    let answer = call_in(
        router,
        REGION,
        "ListRecoveryPlanSteps",
        &json!({"recoveryPlanArn": plan_arn}),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected the steps to list, got {answer:?}"
    );
    answer
        .member("recoveryPlanSteps")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected recoveryPlanSteps, got {answer:?}"))
        .clone()
}

/// Add a `SERVER` step recovering one server the account holds, so each row's refusal is
/// judged against a plan that already holds a step.
async fn anchor_step(router: &MultiServiceRouter, plan_arn: &str) {
    let answer = create_step(
        router,
        &json!({
            "recoveryPlanArn": plan_arn,
            "stepName": "Recover the first tier",
            "configuration": server_config(&[source_server_arn(0)]),
        }),
    )
    .await;
    assert_eq!(
        answer.status, 201,
        "the anchor step must be served, got {answer:?}"
    );
}

/// The whole message the service refuses `ids` with.
fn not_found_message(ids: &[String]) -> String {
    format!("{SERVERS_NOT_FOUND_PREFIX}{}", ids.join(", "))
}

/// A step naming any source server this account does not hold is refused in whole with
/// HTTP 400 `ValidationException`, reporting every id it could not resolve, and stores
/// nothing: the plan holds exactly the step it held.
///
/// The rows differ along what makes a named server unresolvable and along how many of the
/// named servers are: an id nothing registered, several of them, one among servers the
/// account does hold, the same unresolvable ARN named twice, a HELD server's id under
/// another Region, another account and another partition, an unresolvable server carrying
/// an explicit `impactLevel`, and the greatest number of servers the model allows with
/// only its last one unresolvable.
#[tokio::test]
async fn a_step_naming_source_servers_the_account_does_not_hold_is_refused() {
    let held = source_server_arn(1);
    let absent_ids = [
        source_server_id(SERVERS_HELD + 1),
        source_server_id(SERVERS_HELD + 2),
        source_server_id(SERVERS_HELD + 3),
    ];
    let absent: Vec<String> = absent_ids
        .iter()
        .map(|id| format!("arn:aws:drs:{REGION}:{ACCOUNT}:source-server/{id}"))
        .collect();
    // A held server's id, addressed where this account cannot reach it.
    let elsewhere_region = format!(
        "arn:aws:drs:eu-central-1:{ACCOUNT}:source-server/{}",
        source_server_id(2)
    );
    let elsewhere_account = format!(
        "arn:aws:drs:{REGION}:123456789012:source-server/{}",
        source_server_id(3)
    );
    let elsewhere_partition = format!(
        "arn:aws-us-gov:drs:{REGION}:{ACCOUNT}:source-server/{}",
        source_server_id(4)
    );

    // The greatest number of servers `ServerStepConfiguration$servers` allows, all held
    // but the last.
    let mut longest: Vec<String> = (0..SERVERS_HELD - 1).map(source_server_arn).collect();
    longest.push(absent[0].clone());

    // (case, the configuration the creation carries, the ids the refusal must report)
    let rows: Vec<(&str, Value, Vec<String>)> = vec![
        (
            "one server nothing registered",
            server_config(&[absent[0].clone()]),
            vec![absent_ids[0].clone()],
        ),
        (
            "three servers nothing registered",
            server_config(&absent),
            absent_ids.to_vec(),
        ),
        (
            "one unresolvable server among servers the account holds",
            server_config(&[held.clone(), absent[1].clone(), source_server_arn(5)]),
            vec![absent_ids[1].clone()],
        ),
        (
            "the same unresolvable server named twice",
            server_config(&[absent[2].clone(), held.clone(), absent[2].clone()]),
            vec![absent_ids[2].clone()],
        ),
        (
            "a held server's id under another Region",
            server_config(std::slice::from_ref(&elsewhere_region)),
            vec![source_server_id(2)],
        ),
        (
            "a held server's id under another account",
            server_config(std::slice::from_ref(&elsewhere_account)),
            vec![source_server_id(3)],
        ),
        (
            "a held server's id under another partition",
            server_config(std::slice::from_ref(&elsewhere_partition)),
            vec![source_server_id(4)],
        ),
        (
            "an unresolvable server carrying an impactLevel",
            json!({"serverStepConfiguration": {"servers": [
                {"serverArn": held.clone(), "impactLevel": "CRITICAL"},
                {"serverArn": absent[0].clone(), "impactLevel": "OPTIONAL"},
            ]}}),
            vec![absent_ids[0].clone()],
        ),
        (
            "the greatest number of servers the model allows, the last unresolvable",
            server_config(&longest),
            vec![absent_ids[0].clone()],
        ),
    ];

    let (router, _engine) = drs_holding_source_servers();
    for (index, (case, configuration, reported)) in rows.iter().enumerate() {
        // A plan's name is a key within its Region, so each row composes a plan of its
        // own; what the rows vary is the SERVERS the step names.
        let plan_arn = create_plan(&router, &format!("Resolved {index}")).await;
        anchor_step(&router, &plan_arn).await;
        let before = steps_of(&router, case, &plan_arn).await;

        let body = json!({
            "recoveryPlanArn": plan_arn,
            "stepName": "Recover the unknown tier",
            "configuration": configuration,
        });
        let answer = create_step(&router, &body).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected 400, got {answer:?}"
        );
        assert_eq!(
            answer.error_code.as_deref(),
            Some("ValidationException"),
            "case {case:?}: expected ValidationException, got {answer:?}"
        );
        assert_eq!(
            text(&answer, "message"),
            not_found_message(reported),
            "case {case:?}: wrong message in {answer:?}"
        );
        assert_eq!(
            text(&answer, "reason"),
            FIELD_VALIDATION_FAILED,
            "case {case:?}: wrong reason in {answer:?}"
        );

        let after = steps_of(&router, case, &plan_arn).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused creation must store nothing, got {after:?}"
        );
        assert_eq!(
            after.len(),
            1,
            "case {case:?}: the plan must still hold exactly its anchor step, got {after:?}"
        );
    }
}

/// A step every one of whose named servers resolves is served, and so is a step that
/// names none at all: the rule refuses a server the account does not hold, not a
/// configuration. The rows differ along how many held servers the step names, the impact
/// levels it states, and the step type.
#[tokio::test]
async fn a_step_naming_only_source_servers_the_account_holds_is_served() {
    let all_held: Vec<String> = (0..SERVERS_HELD).map(source_server_arn).collect();

    // (case, the configuration the creation carries)
    let rows: Vec<(&str, Value)> = vec![
        ("one held server", server_config(&[source_server_arn(7)])),
        (
            "three held servers",
            server_config(&[
                source_server_arn(8),
                source_server_arn(9),
                source_server_arn(10),
            ]),
        ),
        (
            "held servers at both impact levels",
            json!({"serverStepConfiguration": {"servers": [
                {"serverArn": source_server_arn(11), "impactLevel": "CRITICAL"},
                {"serverArn": source_server_arn(12), "impactLevel": "OPTIONAL"},
                {"serverArn": source_server_arn(13)},
            ]}}),
        ),
        (
            "the greatest number of servers the model allows, every one held",
            server_config(&all_held),
        ),
        (
            "the same held server named twice",
            server_config(&[source_server_arn(14), source_server_arn(14)]),
        ),
        (
            // `WaitStepConfiguration$waitDurationMinutes` is `@range(min: 1, max: 120)`.
            "a WAIT step, which names no server",
            json!({"waitStepConfiguration": {"waitDurationMinutes": 5}}),
        ),
    ];

    let (router, _engine) = drs_holding_source_servers();
    for (index, (case, configuration)) in rows.iter().enumerate() {
        let plan_arn = create_plan(&router, &format!("Composed {index}")).await;
        // A WAIT step cannot be a plan's first step, so every row is created on a plan
        // that already holds a SERVER step.
        anchor_step(&router, &plan_arn).await;

        let body = json!({
            "recoveryPlanArn": plan_arn,
            "stepName": "Recover the known tier",
            "configuration": configuration,
        });
        let answer = create_step(&router, &body).await;
        assert_eq!(
            answer.status, 201,
            "case {case:?}: expected 201 for a step the account can compose, got {answer:?}"
        );
        let step = answer
            .member("recoveryPlanStep")
            .unwrap_or_else(|| panic!("case {case:?}: expected a recoveryPlanStep, got {answer:?}"))
            .clone();
        assert_eq!(
            step.get("configuration"),
            body.get("configuration"),
            "case {case:?}: the configuration must be the one created, got {step}"
        );

        // The step is the step the plan now holds: a served creation persists it.
        let listed = steps_of(&router, case, &plan_arn).await;
        assert_eq!(
            listed.len(),
            2,
            "case {case:?}: the plan must hold the anchor and this step, got {listed:?}"
        );
        assert_eq!(
            listed[1], step,
            "case {case:?}: the listing must report the created step, got {listed:?}"
        );
    }
}

/// A creation refused on the servers it names writes nothing at all, so the
/// `clientToken` it carried is NOT spent: the same token then names the creation that
/// does resolve, which is served and reports its own step. The rows differ along the
/// token forms the model allows (`ClientIdempotencyToken`, length 0..64).
#[tokio::test]
async fn a_refused_creation_spends_no_client_token() {
    let longest_token = "t".repeat(64);
    let tokens: Vec<(&str, &str)> = vec![
        ("a plain token", "step-token-1"),
        ("a token of the greatest modelled length", &longest_token),
    ];

    let (router, _engine) = drs_holding_source_servers();
    for (index, (case, token)) in tokens.iter().enumerate() {
        let plan_arn = create_plan(&router, &format!("Retried {index}")).await;
        let absent = format!(
            "arn:aws:drs:{REGION}:{ACCOUNT}:source-server/{}",
            source_server_id(SERVERS_HELD + index)
        );

        let refused = create_step(
            &router,
            &json!({
                "recoveryPlanArn": plan_arn,
                "stepName": "Recover the first tier",
                "configuration": server_config(&[absent]),
                "clientToken": token,
            }),
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected 400, got {refused:?}"
        );
        assert!(
            steps_of(&router, case, &plan_arn).await.is_empty(),
            "case {case:?}: the refused creation must leave the plan holding no step"
        );

        // The same token, now naming servers the account holds: a creation, not a repeat
        // of one, and not a conflict either.
        let served = create_step(
            &router,
            &json!({
                "recoveryPlanArn": plan_arn,
                "stepName": "Recover the first tier",
                "configuration": server_config(&[source_server_arn(index)]),
                "clientToken": token,
            }),
        )
        .await;
        assert_eq!(
            served.status, 201,
            "case {case:?}: expected the resolving creation to be served, got {served:?}"
        );
        let listed = steps_of(&router, case, &plan_arn).await;
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: the plan must hold exactly the step that was served, got {listed:?}"
        );
    }
}
