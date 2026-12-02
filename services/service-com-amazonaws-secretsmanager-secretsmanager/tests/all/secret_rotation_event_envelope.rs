// SPDX-License-Identifier: CC0-1.0

//! The ENVELOPE of the event Secrets Manager hands a rotation function, read by the function
//! itself — Secrets Manager and Lambda on ONE engine, the shape `core/router/src/lib.rs`
//! mounts them in.
//!
//! THE RULE: every invocation Secrets Manager makes of a rotation function carries, besides
//! the secret, the step and the `ClientRequestToken` naming the version the rotation creates,
//! a `RotationToken` — "a unique identifier that indicates the source of the request"
//! (`smithy_query(query="doc",shape="PutSecretValueRequest",member="RotationToken")`), the
//! identifier of ONE rotation, which the function presents back on the writes it makes for
//! that rotation. It is the service's own value rather than anything the call that started
//! the rotation carried, so it is of the form that member publishes
//! (`RotationTokenType`: `@length` 36..256, `@pattern` `^[a-zA-Z0-9\-]+$`), the same at every
//! step of one rotation, and a fresh one for the next rotation.
//!
//! Each step's view of the envelope is recorded BY THE ROTATION FUNCTION, through this
//! service's own operations, as the step's own tag: the key names the event carried and the
//! `RotationToken` among them. That is what makes the envelope observable without racing the
//! rotation — the observation is taken inside the step, by the only party the event reaches.
//! The function also hands the token it was given back to `PutSecretValue` as it stages the
//! candidate, so a token the write path would not accept cannot produce a rotation that
//! finishes.
//!
//! The rows span what the rule generalises over rather than one recorded request: whether the
//! `ClientRequestToken` of the rotation is one the caller named or one this service minted,
//! which rotation of the secret it is, and whether the call asked to rotate now (four step
//! invocations) or only to test the configuration it applied (the one `testSecret`
//! invocation).
//!
//! Every wait below looks for the STATE the rotation reaches rather than for a span to pass,
//! and the ceiling on the looking is derived from the bounds Lambda publishes for one
//! invocation, so it bounds the suite only so it cannot hang.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::execution::{
    ABANDON_GRACE, HOST_WAIT_CEILING, INIT_PHASE_LIMIT, PERMIT_WAIT,
};
use service_com_amazonaws_secretsmanager_secretsmanager::state::rotation::ROTATION_STEPS;
use service_com_amazonaws_secretsmanager_secretsmanager::state::ROTATION_TOKEN_CHARS;
use smithy_server_runtime::MultiServiceRouter;

use crate::secret_client_request_token::fresh_token;
use crate::secret_rotation_driver::{
    apply_grant, create_function, described, router, sm_ok, staged_versions, tag_value, Grant,
    CURRENT_STAGE,
};

/// The step a rotation that is NOT to start now is tested with: "If you set RotateImmediately
/// to false, Secrets Manager tests the rotation configuration by running the testSecret step
/// of the Lambda rotation function" (`RotateSecretRequest$RotateImmediately`, this service's
/// Smithy model).
const TEST_STEP: &str = "testSecret";

/// The tag key prefix the rotation function records each step's view of the envelope under;
/// the step's own name follows it. The function's source writes the same literal.
const ENVELOPE_TAG_PREFIX: &str = "envelope-";

/// What the rotation function appends to the value it stages, so a finished rotation is one
/// whose candidate came from the function's own `PutSecretValue`. Its source writes the same
/// literal.
const SUFFIX: &str = "-rotated";

/// How often this suite looks again while waiting for a state.
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// The longest this suite waits for a rotation to reach the state it settles in.
///
/// DERIVED rather than picked, exactly as the sibling rotation suites derive theirs: a
/// rotation finishes only once Secrets Manager has invoked the rotation function once per
/// documented step, and Lambda may spend its own published bounds on each of those
/// invocations — the wait for capacity to run in, the initialization of the execution
/// environment, the longest the run itself is waited for and the grace past that
/// (`service_com_amazonaws_lambda_awsgirapiservice::state::execution`).
const ROTATION_WAIT: Duration = PERMIT_WAIT
    .saturating_add(INIT_PHASE_LIMIT)
    .saturating_add(HOST_WAIT_CEILING)
    .saturating_add(ABANDON_GRACE)
    .saturating_mul(ROTATION_STEPS.len() as u32);

/// The rotation function this suite runs: before it does the step's own work it records the
/// envelope the invocation arrived with — the event's key names and its `RotationToken` — as
/// a tag of that step's own, and it stages the candidate with the token it was handed, which
/// is what a rotation function in a token-scoped setup does.
const ROTATION_FUNCTION: &str = r#"
import json

import boto3

ENVELOPE_TAG_PREFIX = "envelope-"
SUFFIX = "-rotated"


def lambda_handler(event, context):
    arn = event["SecretId"]
    step = event["Step"]
    client = boto3.client("secretsmanager")
    client.tag_resource(
        SecretId=arn,
        Tags=[{
            "Key": ENVELOPE_TAG_PREFIX + step,
            "Value": json.dumps({
                "keys": sorted(event.keys()),
                "rotation_token": event.get("RotationToken", ""),
            }),
        }],
    )
    if step == "createSecret":
        token = event["ClientRequestToken"]
        current = client.get_secret_value(SecretId=arn, VersionStage="AWSCURRENT")
        client.put_secret_value(
            SecretId=arn,
            ClientRequestToken=token,
            SecretString=current["SecretString"] + SUFFIX,
            VersionStages=["AWSPENDING"],
            RotationToken=event["RotationToken"],
        )
    elif step == "finishSecret":
        token = event["ClientRequestToken"]
        previous = None
        metadata = client.describe_secret(SecretId=arn)
        for version, stages in metadata["VersionIdsToStages"].items():
            if "AWSCURRENT" in stages:
                previous = version
        client.update_secret_version_stage(
            SecretId=arn,
            VersionStage="AWSCURRENT",
            MoveToVersionId=token,
            RemoveFromVersionId=previous,
        )
    return {"step": step}
"#;

/// The envelope one step's invocation arrived with, as the function recorded it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Envelope {
    /// Every key name the event carried, sorted.
    keys: Vec<String>,
    /// The `RotationToken` among them, empty when the event carried none.
    rotation_token: String,
}

/// Read what the function recorded for `step`, or `None` while that step has not run.
fn envelope(described: &Value, step: &str) -> Option<Envelope> {
    let recorded = tag_value(described, &format!("{ENVELOPE_TAG_PREFIX}{step}"))?;
    let parsed: Value = serde_json::from_str(&recorded).ok()?;
    Some(Envelope {
        keys: parsed["keys"]
            .as_array()?
            .iter()
            .map(|key| key.as_str().unwrap_or_default().to_string())
            .collect(),
        rotation_token: parsed["rotation_token"].as_str()?.to_string(),
    })
}

/// The four key names an invocation's event carries, sorted as the function records them.
fn expected_keys() -> Vec<String> {
    let mut keys = ["Step", "SecretId", "ClientRequestToken", "RotationToken"]
        .map(str::to_string)
        .to_vec();
    keys.sort();
    keys
}

/// Create the secret `name` holding `value`, and answer the id of the version it serves.
async fn create_secret(router: &MultiServiceRouter, case: &str, name: &str, value: &str) -> String {
    let created = sm_ok(
        router,
        case,
        "CreateSecret",
        &json!({"Name": name, "SecretString": value, "ClientRequestToken": fresh_token()}),
    )
    .await;
    created["VersionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a VersionId, got {created}"))
        .to_string()
}

/// Wait until the rotation of `secret_id` onto the version `staked` has FINISHED —
/// `AWSCURRENT` on that version, which only the last step moves — and answer what
/// `DescribeSecret` reported last.
async fn rotation_finished(
    router: &MultiServiceRouter,
    case: &str,
    secret_id: &str,
    staked: &str,
) -> Value {
    let deadline = Instant::now() + ROTATION_WAIT;
    loop {
        let described = described(router, case, secret_id).await;
        if staged_versions(&described, CURRENT_STAGE) == vec![staked.to_string()]
            && described["LastRotatedDate"].is_number()
        {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the rotation onto {staked:?} never finished, got {described}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Assert that `envelope` is the envelope one step of a rotation arrives with, and answer the
/// `RotationToken` it carried.
///
/// `version_id` is the `ClientRequestToken` of that rotation and `secret_arn` the secret's own
/// ARN: a token equal to either would be a value read off the event rather than an identifier
/// of the rotation.
fn carries_a_rotation_token(
    case: &str,
    step: &str,
    envelope: &Envelope,
    version_id: &str,
    secret_arn: &str,
) -> String {
    assert_eq!(
        envelope.keys,
        expected_keys(),
        "case {case:?}: expected the {step} event to carry {:?}, got {:?}",
        expected_keys(),
        envelope.keys
    );
    let token = envelope.rotation_token.clone();
    assert_eq!(
        token.chars().count(),
        ROTATION_TOKEN_CHARS,
        "case {case:?}: expected the {step} event's RotationToken to be \
         {ROTATION_TOKEN_CHARS} characters, got {} in {token:?}",
        token.chars().count()
    );
    // `RotationTokenType`'s own character set (`@pattern` ^[a-zA-Z0-9\-]+$).
    assert!(
        token
            .chars()
            .all(|held| held.is_ascii_alphanumeric() || held == '-'),
        "case {case:?}: expected the {step} event's RotationToken to be drawn from the \
         published character set, got {token:?}"
    );
    assert_ne!(
        token, version_id,
        "case {case:?}: expected the {step} event's RotationToken to identify the rotation \
         rather than repeat its ClientRequestToken, got {token:?}"
    );
    assert_ne!(
        token, secret_arn,
        "case {case:?}: expected the {step} event's RotationToken to identify the rotation \
         rather than repeat its SecretId, got {token:?}"
    );
    token
}

/// RULE: every step invocation of a rotation carries a `RotationToken` of the published form,
/// one identifier for the whole rotation and a fresh one for the next rotation — and the
/// function's own write presenting that token is what stages the candidate the rotation
/// finishes on.
///
/// The rows are the successive rotations of one secret, differing along whether the call named
/// the `ClientRequestToken` the rotation is staked on or let this service mint it, which is
/// the only part of the envelope a caller has any say in.
#[tokio::test]
async fn every_step_invocation_carries_the_rotations_own_token() {
    let router = router();
    let case = "the rotations of one secret";
    let name = "envelope-rotations";
    let stored = "the-current-value";
    create_secret(&router, case, name, stored).await;
    let secret_arn = described(&router, case, name).await["ARN"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let function = create_function(&router, case, "envelope-rotator", ROTATION_FUNCTION).await;
    apply_grant(&router, case, "envelope-rotator", Grant::Unscoped, &secret_arn).await;

    // (case, the ClientRequestToken the call names, or None for one this service mints)
    let rows: Vec<(String, Option<String>)> = vec![
        ("a rotation whose token this service mints".to_string(), None),
        (
            "a later rotation, under a token the caller named".to_string(),
            Some(fresh_token()),
        ),
    ];

    let mut value = stored.to_string();
    let mut tokens: Vec<String> = Vec::new();
    for (case, client_request_token) in &rows {
        let case = case.as_str();
        let mut request = json!({"SecretId": name, "RotationLambdaARN": function});
        if let Some(token) = client_request_token {
            request["ClientRequestToken"] = json!(token);
        }
        let started = sm_ok(&router, case, "RotateSecret", &request).await;
        let staked = started["VersionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a VersionId, got {started}"))
            .to_string();
        let settled = rotation_finished(&router, case, name, &staked).await;

        // Every step the rotation ran recorded the envelope it arrived with, and all four
        // carry ONE token: the identifier of this rotation.
        let mut of_this_rotation: Vec<String> = Vec::new();
        for step in ROTATION_STEPS {
            let recorded = envelope(&settled, step).unwrap_or_else(|| {
                panic!("case {case:?}: the {step} step recorded no envelope, got {settled}")
            });
            of_this_rotation.push(carries_a_rotation_token(
                case,
                step,
                &recorded,
                &staked,
                &secret_arn,
            ));
        }
        let first = of_this_rotation
            .first()
            .expect("the four steps recorded an envelope each")
            .clone();
        assert!(
            of_this_rotation.iter().all(|token| *token == first),
            "case {case:?}: expected one RotationToken for the whole rotation, got \
             {of_this_rotation:?}"
        );

        // The candidate this rotation finished on is the one the function staged with the
        // token it was handed, so the write path accepted that token.
        value = format!("{value}{SUFFIX}");
        let read = sm_ok(
            &router,
            case,
            "GetSecretValue",
            &json!({"SecretId": name, "VersionStage": CURRENT_STAGE}),
        )
        .await;
        assert_eq!(
            read["SecretString"].as_str(),
            Some(value.as_str()),
            "case {case:?}: expected the value the function staged under its RotationToken, \
             got {read}"
        );
        tokens.push(first);
    }

    // A fresh identifier per rotation: the token is the rotation's, not the secret's.
    assert_eq!(
        tokens.len(),
        rows.len(),
        "case {case:?}: expected one token per rotation, got {tokens:?}"
    );
    assert_ne!(
        tokens.first(),
        tokens.last(),
        "case {case:?}: expected each rotation to carry an identifier of its own, got {tokens:?}"
    );
}

/// RULE: the one invocation a call that asked NOT to rotate now makes — "Secrets Manager
/// tests the rotation configuration by running the testSecret step of the Lambda rotation
/// function" (`RotateSecretRequest$RotateImmediately`, this service's Smithy model) — is an
/// invocation of that function too, so its event carries the same envelope.
#[tokio::test]
async fn the_configuration_test_invocation_carries_a_rotation_token() {
    let router = router();
    let case = "a rotation configured but not started";
    let name = "envelope-deferred";
    create_secret(&router, case, name, "the-current-value").await;
    let secret_arn = described(&router, case, name).await["ARN"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let function = create_function(&router, case, "envelope-tester", ROTATION_FUNCTION).await;
    apply_grant(&router, case, "envelope-tester", Grant::Unscoped, &secret_arn).await;

    let started = sm_ok(
        &router,
        case,
        "RotateSecret",
        &json!({
            "SecretId": name,
            "RotationLambdaARN": function,
            "RotationRules": {"AutomaticallyAfterDays": 7},
            "RotateImmediately": false,
        }),
    )
    .await;
    let reported = started["VersionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a VersionId, got {started}"))
        .to_string();

    // The test runs off the response path, so this waits for the CONDITION it leaves behind:
    // the envelope the one invocation recorded.
    let deadline = Instant::now() + ROTATION_WAIT;
    let recorded = loop {
        let described = described(&router, case, name).await;
        if let Some(recorded) = envelope(&described, TEST_STEP) {
            break recorded;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the configuration test never reached the function, got {described}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    };
    carries_a_rotation_token(case, TEST_STEP, &recorded, &reported, &secret_arn);
}
