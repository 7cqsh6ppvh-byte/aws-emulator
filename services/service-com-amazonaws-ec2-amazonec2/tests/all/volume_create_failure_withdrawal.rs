// SPDX-License-Identifier: CC0-1.0

//! What a client watching EBS volume notifications is told about a create that CANNOT produce
//! its volume, end to end over the wire.
//!
//! THE RULE: a `CreateVolume` whose encryption key will not produce the volume's data key is
//! accepted and answered with a `creating` volume, and the OUTCOME of that create is then
//! published as `failed` with the cause the service that refused it stated, naming in the
//! envelope's `resources` the volume AND that key; the volume the call answered with is then
//! taken back, which is published as the SAME call's `deleteVolume` / `deleted` outcome
//! carrying the create's own `request-id`, after which `DescribeVolumes` refuses that id with
//! `InvalidVolume.NotFound`. A create whose key WILL serve publishes one `available` outcome
//! naming the volume alone, is never withdrawn, and reads back encrypted under that key.
//!
//! So a client that watches volume notifications to learn an encryption-key problem killed a
//! volume is told which key killed it, and is told the failed volume is gone, instead of
//! waiting for a volume that will never appear.
//!
//! The rows span the KEY STATE that decides the outcome — a key KMS serves, one that is
//! disabled, one scheduled for deletion, and one that was disabled and then re-enabled, the
//! judgement being made at the instant of the create — because that is what the rule
//! generalises over. The wiring, the queue and the event helpers are
//! [`crate::volume_create_notifications`]'s, which pins the one-envelope-per-create half of
//! the same rule.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message};
use super::volume_create_notifications::{
    create_volume, delivered_for, drain, emulator, key, kms_ok, names_volume, only_event, p,
    watched_queue, AVAILABLE, CREATE_VOLUME_EVENT, DELETED, DELETE_VOLUME_EVENT, DELIVERY_BUDGET,
    EC2_EVENT_SOURCE, FAILED, POLL_INTERVAL, REGION, VOLUME_NOTIFICATION,
};

/// The error code `DescribeVolumes` answers for an id the account holds no volume for, and the
/// fixed text of the sentence it carries — spelled out here rather than imported, so a wrong
/// constant in the implementation cannot make this suite pass.
const VOLUME_NOT_FOUND: &str = "InvalidVolume.NotFound";

/// How many further drains a row makes when asserting that NOTHING more arrives, so an
/// envelope published late still fails the row.
const HELD_READS: usize = 4;

/// What one row asks for and must therefore see.
struct Row {
    case: &'static str,
    /// The key id the create names.
    key_id: String,
    /// The ARN KMS names that key by, which a failed outcome carries beside the volume.
    key_arn: String,
    /// Whether the key refuses the volume's data key, and so whether the create's outcome is
    /// `failed` and the volume is taken back.
    refused: bool,
    /// The `cause` the published outcome must carry: the sentence the service that refused the
    /// key stated, and the empty string for an outcome that did not fail.
    cause: String,
}

/// What `DescribeVolumes` answers about the volume `volume_id`: the status and the body.
async fn described(router: &MultiServiceRouter, volume_id: &str) -> (u16, String) {
    call(
        router,
        REGION,
        "DescribeVolumes",
        &[p("VolumeId.1", volume_id)],
    )
    .await
}

/// Look at `volume_id` until `DescribeVolumes` reports the state `state` for it, so what the
/// row asserts next is asserted then and not before.
async fn until_volume_state(
    router: &MultiServiceRouter,
    case: &str,
    volume_id: &str,
    state: &str,
) -> String {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    loop {
        let (status, body) = described(router, volume_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeVolumes must answer 200 for {volume_id}, got {status} with \
             {body}"
        );
        if element(&body, "status").as_deref() == Some(state) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {volume_id} must reach {state}, got {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// THE RULE over the key states a create's encryption key can be in.
#[tokio::test]
async fn a_create_its_key_refuses_is_published_failed_and_then_withdrawn() {
    let setup = "the volume notification wiring";
    let router = emulator();
    let url = watched_queue(&router, setup, "ebs-volume-key-failures").await;

    // Every key is minted by AWS KMS itself and moved into the state its row is about through
    // KMS's own API — including the one that is disabled and then repaired, whose row proves
    // the judgement is made at the instant of the create rather than once per key.
    let (serving, serving_arn) = key(&router, "a serving key").await;
    let (disabled, disabled_arn) = key(&router, "a disabled key").await;
    kms_ok(
        &router,
        "a disabled key",
        "DisableKey",
        json!({ "KeyId": &disabled }),
    )
    .await;
    let (pending, pending_arn) = key(&router, "a key pending deletion").await;
    kms_ok(
        &router,
        "a key pending deletion",
        "ScheduleKeyDeletion",
        json!({ "KeyId": &pending, "PendingWindowInDays": 7 }),
    )
    .await;
    let (repaired, repaired_arn) = key(&router, "a re-enabled key").await;
    kms_ok(
        &router,
        "a re-enabled key",
        "DisableKey",
        json!({ "KeyId": &repaired }),
    )
    .await;
    kms_ok(
        &router,
        "a re-enabled key",
        "EnableKey",
        json!({ "KeyId": &repaired }),
    )
    .await;

    let rows = vec![
        Row {
            case: "a key KMS produces a data key under",
            key_id: serving.clone(),
            key_arn: serving_arn,
            refused: false,
            cause: String::new(),
        },
        Row {
            case: "a disabled key",
            key_id: disabled.clone(),
            key_arn: disabled_arn.clone(),
            refused: true,
            // The sentence KMS states about a key in that state, which names the key and what
            // about it refused the data key.
            cause: format!("{disabled_arn} is disabled."),
        },
        Row {
            case: "a key scheduled for deletion",
            key_id: pending.clone(),
            key_arn: pending_arn.clone(),
            refused: true,
            cause: format!("{pending_arn} is pending deletion."),
        },
        Row {
            case: "a key disabled and then re-enabled",
            key_id: repaired.clone(),
            key_arn: repaired_arn,
            refused: false,
            cause: String::new(),
        },
    ];

    // Every envelope drained while a row was waiting for its own, so nothing another row
    // published is lost to this row's poll.
    let mut spare: Vec<Value> = Vec::new();
    for row in &rows {
        let case = row.case;
        let (volume_id, volume_arn) = create_volume(
            &router,
            case,
            vec![p("Encrypted", "true"), p("KmsKeyId", row.key_id.clone())],
        )
        .await;

        // The create is ACCEPTED either way, and the volume it answers with is `creating`:
        // what a key refuses is the volume coming into being, not the call.
        let (status, body) = described(&router, &volume_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the accepted volume {volume_id} is readable, got {status} {body}"
        );

        // A refused create publishes its outcome AND the withdrawal of the volume it answered
        // with; one that is served publishes the outcome only.
        let want = if row.refused { 2 } else { 1 };
        let delivered = delivered_for(&router, case, &url, &volume_arn, want, &mut spare).await;
        assert_eq!(
            delivered.len(),
            want,
            "case {case:?}: exactly {want} notification(s) are published for {volume_id}, got \
             {delivered:?}"
        );

        let created = only_event(case, &delivered, CREATE_VOLUME_EVENT);
        assert_eq!(
            created["source"].as_str(),
            Some(EC2_EVENT_SOURCE),
            "case {case:?}: expected the source {EC2_EVENT_SOURCE}, got {created}"
        );
        assert_eq!(
            created["detail-type"].as_str(),
            Some(VOLUME_NOTIFICATION),
            "case {case:?}: expected the detail-type {VOLUME_NOTIFICATION}, got {created}"
        );
        assert_eq!(
            created["region"].as_str(),
            Some(REGION),
            "case {case:?}: the outcome is published in the call's Region, got {created}"
        );
        let expected_result = if row.refused { FAILED } else { AVAILABLE };
        assert_eq!(
            created["detail"]["result"].as_str(),
            Some(expected_result),
            "case {case:?}: expected the result {expected_result}, got {created}"
        );
        assert_eq!(
            created["detail"]["cause"].as_str(),
            Some(row.cause.as_str()),
            "case {case:?}: expected the cause {:?}, got {created}",
            row.cause
        );
        // The resources the outcome IMPLICATES: the volume, and the key that refused it where
        // one did.
        let mut expected_resources = vec![volume_arn.clone()];
        if row.refused {
            expected_resources.push(row.key_arn.clone());
        }
        let resources: Vec<String> = created["resources"]
            .as_array()
            .map(|resources| {
                resources
                    .iter()
                    .map(|resource| resource.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            resources, expected_resources,
            "case {case:?}: expected the resources {expected_resources:?}, got {created}"
        );
        let request_id = created["detail"]["request-id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the outcome names its call, got {created}"))
            .to_string();

        if row.refused {
            // THE WITHDRAWAL: the same call's own compensating delete.
            let withdrawal = only_event(case, &delivered, DELETE_VOLUME_EVENT);
            assert_eq!(
                withdrawal["detail"]["result"].as_str(),
                Some(DELETED),
                "case {case:?}: expected the result {DELETED}, got {withdrawal}"
            );
            assert_eq!(
                withdrawal["detail"]["cause"].as_str(),
                Some(""),
                "case {case:?}: the withdrawal itself failed at nothing, got {withdrawal}"
            );
            assert_eq!(
                withdrawal["detail"]["request-id"].as_str(),
                Some(request_id.as_str()),
                "case {case:?}: the withdrawal is what became of the create {request_id:?}, got \
                 {withdrawal}"
            );
            assert_eq!(
                withdrawal["resources"].as_array().map(Vec::len),
                Some(1),
                "case {case:?}: the withdrawal names the one volume that left, got {withdrawal}"
            );

            // AND THE VOLUME IS GONE: the withdrawal the events report is the account's own
            // view of that id, refused with the sentence that names it.
            let (status, body) = described(&router, &volume_id).await;
            assert_eq!(
                status, 400,
                "case {case:?}: a withdrawn volume is refused, got {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                VOLUME_NOT_FOUND,
                "case {case:?}: expected {VOLUME_NOT_FOUND}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                format!("The volume '{volume_id}' does not exist."),
                "case {case:?}: expected the sentence naming {volume_id}, got {body}"
            );
        } else {
            // A key that serves creates the volume: it reaches `available`, reports itself
            // encrypted under that key, and nothing else is ever published about it.
            let body = until_volume_state(&router, case, &volume_id, AVAILABLE).await;
            assert_eq!(
                element(&body, "encrypted").as_deref(),
                Some("true"),
                "case {case:?}: {volume_id} is encrypted, got {body}"
            );
            let reported = element(&body, "kmsKeyId").unwrap_or_default();
            assert!(
                reported.contains(&row.key_id),
                "case {case:?}: expected the volume's key to name {:?}, got {reported:?} in \
                 {body}",
                row.key_id
            );
            for read in 0..HELD_READS {
                for event in drain(&router, case, &url).await {
                    assert!(
                        !names_volume(&event, &volume_arn),
                        "case {case:?}, read {read}: a volume that was created is never \
                         withdrawn, got {event}"
                    );
                    spare.push(event);
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }
    }
}
