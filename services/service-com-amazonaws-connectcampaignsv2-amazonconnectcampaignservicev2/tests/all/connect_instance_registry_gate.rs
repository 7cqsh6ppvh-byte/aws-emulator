// SPDX-License-Identifier: CC0-1.0

//! The Amazon Connect instance registry gate, over every operation of this service
//! that merely requires a USABLE Connect instance, end to end over the wire.
//!
//! Every case drives real HTTP through the router the production entrypoint serves, so
//! each assertion exercises the restJson1 wire protocol, the modelled constraints and
//! the handlers together. The rule under test:
//!
//! * an operation that requires the Connect instance it names to be usable by
//!   Campaigns is refused with HTTP 404 `ResourceNotFoundException` carrying the
//!   sentence its own wire states for that class whenever EITHER half of usability
//!   fails — the account's Amazon Connect registry does not hold the instance, or no
//!   finished onboarding job has enabled it for Campaigns in the request's region — and
//!   persists nothing;
//! * the registry owns whether an instance exists, so its current contents decide the
//!   answer: an id removed from it stops being usable however this service's own
//!   onboarding record reads, and an id put back into it is usable again;
//! * every operation of the class answers that refusal with the same status and the
//!   same modelled error, so two of them cannot disagree about a request they both
//!   refuse;
//! * an operation on a record this service holds OF such an instance follows the
//!   registry too — its own record is no warrant to report on or to change an instance
//!   the account gave up — so the two operations on the instance's onboarding job are
//!   refused alike and the WRITE among them removes nothing.
//!
//! The rows differ along what the rule generalises over: which operation of the class
//! is called (all nine, spanning a write that mints a resource, the writes that
//! configure the instance, a delete and the pure reads — the reads of the instance's own
//! configuration and of its own onboarding job among them, with the delete of that job
//! driven by the tables below it), how the instance came to be
//! missing from the registry (removed after onboarding, or never held at all), the form
//! of the instance id, and the region the request is signed for.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::ops::types::{
    CommunicationLimits, EncryptionConfig,
};
use service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::state::{
    instance_config_not_found_message, instance_id_not_found_message,
    onboarding_job_not_found_message,
    ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State, StoredInstanceOnboarding,
    INSTANCE_NOT_FOUND_MESSAGE, INSTANCE_NOT_ONBOARDED_MESSAGE,
    ONBOARDING_FAILURE_KMS_KEY_NOT_FOUND, ONBOARDING_JOB_DURATION,
    ONBOARDING_JOB_NOT_FAILED_MESSAGE, ONBOARDING_STATUS_FAILED, ONBOARDING_STATUS_IN_PROGRESS,
    ONBOARDING_STATUS_SUCCEEDED,
};

use super::common::{call, error_code, error_message, onboard_instance, router_with_engine, Harness};
use super::instance_mutation_audit::{audit_capture, field, limits_body, records_for};

/// The region the cases sign for unless they are about more than one.
const REGION: &str = "us-east-1";

/// A second region, for the rows that assert the gate is the same wherever the request
/// is signed for: the instance registry is the ACCOUNT's, so it answers the same
/// question at every regional endpoint.
const OTHER_REGION: &str = "eu-west-1";

/// The instance the per-operation rows work on.
const INSTANCE: &str = "registry-gate-instance";

/// Two Lambda function ARNs, so a row has one integration to act on in each phase: the
/// request driven while the registry holds the instance names the first, the one driven
/// after it is gone names the second — which is still stored, so a refusal of it can
/// only be about the instance.
const FIRST_FUNCTION: &str = "arn:aws:lambda:us-east-1:000000000000:function:registry-gate-first";
const SECOND_FUNCTION: &str = "arn:aws:lambda:us-east-1:000000000000:function:registry-gate-second";

/// One request: its HTTP method, its path, and its body (`Value::Null` for a request
/// that carries none).
type Request = (&'static str, String, Value);

/// One row of the class table: the operation, the request to drive while the account
/// holds the instance, the one to drive once it does not, and the sentence that
/// operation's own wire states for an instance it cannot use.
type ClassRow = (&'static str, Request, Request, fn(&str) -> String);

/// A `lambda` `IntegrationConfig` for `function_arn` (`LambdaIntegrationConfig$functionArn`,
/// from `smithy_query(query="shape", shape="IntegrationConfig")`).
fn lambda_config(function_arn: &str) -> Value {
    json!({"lambda": {"functionArn": function_arn}})
}

/// The `IntegrationIdentifier` naming the integration [`lambda_config`] configures
/// (`LambdaIntegrationIdentifier$functionArn`, from
/// `smithy_query(query="shape", shape="IntegrationIdentifier")`).
fn lambda_identifier(function_arn: &str) -> Value {
    json!({"lambda": {"functionArn": function_arn}})
}

/// An `InstanceCommunicationLimitsConfig` whose `communicationLimitsList` holds `count`
/// entries, each inside `CommunicationLimit`'s modelled bounds — the config carried by
/// the one builder this crate keeps for that body
/// ([`super::instance_mutation_audit::limits_body`]), so the cases that COMPARE what a
/// read projects against what a put wrote name the same shape the put sent.
fn limits_config(count: usize) -> Value {
    limits_body(count)["communicationLimitsConfig"].clone()
}

/// How many `communicationLimitsList` entries `record` holds for its instance — `None`
/// when no call has configured any, and `Some(0)` for a config naming an empty list.
///
/// Read off the stored record rather than off a response, so a case can say what the
/// store itself holds for an instance.
fn stored_entry_count(record: &StoredInstanceOnboarding) -> Option<usize> {
    record
        .communication_limits
        .as_ref()
        .map(|config| match config.all_channel_subtypes.as_ref() {
            Some(CommunicationLimits::communicationLimitsList(list)) => list.len(),
            None => 0,
        })
}

/// A minimal telephony `CreateCampaign` body for `instance` under `name`: both
/// `outboundMode` and `defaultOutboundConfig` are required by the model.
fn campaign_body(instance: &str, name: &str) -> Value {
    json!({
        "name": name,
        "connectInstanceId": instance,
        "channelSubtypeConfig": {"telephony": {
            "outboundMode": {"agentless": {}},
            "defaultOutboundConfig": {"connectContactFlowId": "flow-0001"},
        }},
    })
}

/// Every operation of this refusal class, each with TWO requests for `instance`: one to
/// drive while the account's registry holds the instance, which must be served, and one
/// to drive once it does not, which must be refused, plus the sentence that operation's
/// own wire states for an instance it cannot use. Both requests name resources the
/// fixture really set up, so the registry is the only difference between the two phases.
///
/// The class is every operation that needs a USABLE instance: starting an onboarding
/// job, creating a campaign, the instance-integration operations, the two on the
/// instance's communication limits, and the two reads of the instance's own records —
/// its Campaigns configuration and the onboarding job that wrote it. The
/// status and the
/// code are the class's; which sentence each one states is a fact of its own wire, and
/// `instance_refusal_messages.rs` tables all of them.
fn class_operations(instance: &str) -> Vec<ClassRow> {
    let onboarding = format!("/v2/connect-instance/{instance}/onboarding");
    let integrations = format!("/v2/connect-instance/{instance}/integrations");
    let limits = format!("/v2/connect-instance/{instance}/communication-limits");
    let config = format!("/v2/connect-instance/{instance}/config");
    let onboarding_body = json!({"encryptionConfig": {"enabled": false}});
    vec![
        (
            "StartInstanceOnboardingJob",
            ("PUT", onboarding.clone(), onboarding_body.clone()),
            ("PUT", onboarding.clone(), onboarding_body),
            instance_id_not_found_message,
        ),
        (
            "GetInstanceOnboardingJobStatus",
            ("GET", onboarding.clone(), Value::Null),
            ("GET", onboarding, Value::Null),
            onboarding_job_not_found_message,
        ),
        (
            "CreateCampaign",
            (
                "PUT",
                "/v2/campaigns".to_string(),
                campaign_body(instance, "while-the-account-holds-the-instance"),
            ),
            (
                "PUT",
                "/v2/campaigns".to_string(),
                campaign_body(instance, "once-the-account-does-not"),
            ),
            usability_sentence,
        ),
        (
            "PutConnectInstanceIntegration",
            (
                "PUT",
                integrations.clone(),
                json!({"integrationConfig": lambda_config(FIRST_FUNCTION)}),
            ),
            (
                "PUT",
                integrations.clone(),
                json!({"integrationConfig": lambda_config(SECOND_FUNCTION)}),
            ),
            instance_config_not_found_message,
        ),
        (
            "DeleteConnectInstanceIntegration",
            (
                "POST",
                format!("{integrations}/delete"),
                json!({"integrationIdentifier": lambda_identifier(FIRST_FUNCTION)}),
            ),
            (
                "POST",
                format!("{integrations}/delete"),
                json!({"integrationIdentifier": lambda_identifier(SECOND_FUNCTION)}),
            ),
            instance_config_not_found_message,
        ),
        (
            "ListConnectInstanceIntegrations",
            ("GET", integrations.clone(), Value::Null),
            ("GET", integrations, Value::Null),
            usability_sentence,
        ),
        (
            "PutInstanceCommunicationLimits",
            ("PUT", limits.clone(), limits_body(1)),
            ("PUT", limits.clone(), limits_body(2)),
            usability_sentence,
        ),
        (
            "GetInstanceCommunicationLimits",
            ("GET", limits.clone(), Value::Null),
            ("GET", limits, Value::Null),
            usability_sentence,
        ),
        (
            "GetConnectInstanceConfig",
            ("GET", config.clone(), Value::Null),
            ("GET", config, Value::Null),
            instance_config_not_found_message,
        ),
    ]
}

/// The fixed sentence about an instance that is not usable by Campaigns, as a row's
/// sentence function.
fn usability_sentence(_instance: &str) -> String {
    INSTANCE_NOT_FOUND_MESSAGE.to_string()
}

/// Drive one [`Request`] of `region`'s endpoint.
async fn send(router: &Harness, region: &str, request: &Request) -> (u16, Value) {
    let (method, path, body) = request;
    call(router, region, method, path, body).await
}

/// Register `instance` in the account's Connect registry, onboard it to Campaigns in
/// `region` and wait for its job to report SUCCEEDED, then give it both integrations and
/// the communication-limits config the rows act on — so every operation of the class has
/// a resource to act on and both halves of usability hold.
///
/// The onboarding wait is on the CONDITION the job reaching its due instant produces, as
/// `super::common::onboard_instance` polls for it, rather than on a span of the clock.
async fn prepare(router: &Harness, region: &str, instance: &str) {
    onboard_instance(router, region, instance).await;

    let (status, body) = call(
        router,
        region,
        "PUT",
        &format!("/v2/connect-instance/{instance}/communication-limits"),
        &limits_body(1),
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture: configuring {instance:?}'s communication limits expected HTTP 200, \
         got {status} {body}"
    );

    for function_arn in [FIRST_FUNCTION, SECOND_FUNCTION] {
        let (status, body) = call(
            router,
            region,
            "PUT",
            &format!("/v2/connect-instance/{instance}/integrations"),
            &json!({"integrationConfig": lambda_config(function_arn)}),
        )
        .await;
        assert_eq!(
            status, 200,
            "fixture: integrating {function_arn:?} expected HTTP 200, got {status} {body}"
        );
    }
}

/// The refusal class as a comparable triple: the status, the error code and the message.
fn refusal(body: &Value, status: u16) -> (u16, String, String) {
    (
        status,
        error_code(body).to_string(),
        body.get("message")
            .and_then(Value::as_str)
            .unwrap_or("<no message>")
            .to_string(),
    )
}

/// Assert `(status, body)` is the modelled 404 for an instance that is not usable by
/// Campaigns, worded with `expected` — the sentence the answering operation's own wire
/// states.
fn assert_instance_not_found(case: &str, status: u16, body: &Value, expected: &str) {
    assert_eq!(
        status, 404,
        "case {case:?}: expected HTTP 404 for an instance the account does not hold, \
         got {status} {body}"
    );
    assert!(
        error_code(body).ends_with("ResourceNotFoundException"),
        "case {case:?}: expected ResourceNotFoundException, got {:?}",
        error_code(body)
    );
    assert_eq!(
        body.get("message").and_then(Value::as_str),
        Some(expected),
        "case {case:?}: expected the sentence this operation states for an instance not \
         usable by Campaigns, got {body}"
    );
}

/// The campaigns `region` lists, by name.
async fn campaign_names(router: &Harness, region: &str, case: &str) -> Vec<String> {
    let (status, body) = call(router, region, "POST", "/v2/campaigns-summary", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListCampaigns expected HTTP 200, got {status} {body}"
    );
    body["campaignSummaryList"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: ListCampaigns returned no list: {body}"))
        .iter()
        .filter_map(|summary| summary["name"].as_str().map(str::to_string))
        .collect()
}

#[tokio::test]
async fn every_operation_needing_a_usable_instance_is_refused_once_the_registry_loses_it() {
    let mut refusals: Vec<(&str, (u16, String))> = Vec::new();

    for (operation, served, refused, sentence) in class_operations(INSTANCE) {
        let (router, _engine) = router_with_engine();
        prepare(&router, REGION, INSTANCE).await;

        // Served while the account holds the instance, so the row's own request is
        // one this service answers: whatever the second phase answers is about the
        // registry and nothing else.
        let (status, body) = send(&router, REGION, &served).await;
        assert_eq!(
            status, 200,
            "case {operation:?}: expected HTTP 200 while the account holds the instance, \
             got {status} {body}"
        );

        assert!(
            router.deregister_connect_instance(INSTANCE),
            "case {operation:?}: the fixture registered the instance, so removing it \
             removes a record"
        );

        let (status, body) = send(&router, REGION, &refused).await;
        assert_instance_not_found(operation, status, &body, &sentence(INSTANCE));
        let (status, code, _) = refusal(&body, status);
        refusals.push((operation, (status, code)));
    }

    // The class is ONE refusal in status and code: every operation of it answers the
    // same 404 and the same modelled error, so two of them cannot disagree about
    // WHETHER a request they both refuse is a missing resource.
    let (first_operation, first) = refusals
        .first()
        .cloned()
        .expect("the class has operations");
    for (operation, answered) in &refusals {
        assert_eq!(
            answered, &first,
            "case {operation:?}: expected the same refusal {first_operation:?} gives \
             ({first:?}), got {answered:?}"
        );
    }
}

#[tokio::test]
async fn a_refused_create_mints_nothing_and_a_refused_put_stores_nothing() {
    let (router, _engine) = router_with_engine();
    prepare(&router, REGION, INSTANCE).await;

    // What the region holds before the registry loses the instance.
    let before = campaign_names(&router, REGION, "baseline").await;
    let (status, body) = call(
        &router,
        REGION,
        "GET",
        &format!("/v2/connect-instance/{INSTANCE}/integrations"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        status, 200,
        "baseline: listing the integrations expected HTTP 200, got {status} {body}"
    );
    let integrations_before = body["integrationSummaryList"].clone();

    assert!(
        router.deregister_connect_instance(INSTANCE),
        "the fixture registered the instance"
    );

    let (status, body) = call(
        &router,
        REGION,
        "PUT",
        "/v2/campaigns",
        &campaign_body(INSTANCE, "never-minted"),
    )
    .await;
    assert_instance_not_found(
        "CreateCampaign stores nothing",
        status,
        &body,
        INSTANCE_NOT_FOUND_MESSAGE,
    );
    assert!(
        body.get("id").is_none() && body.get("arn").is_none(),
        "case \"CreateCampaign stores nothing\": a refused create mints no id or ARN, got {body}"
    );

    let (status, body) = call(
        &router,
        REGION,
        "PUT",
        &format!("/v2/connect-instance/{INSTANCE}/integrations"),
        &json!({"integrationConfig": lambda_config(
            "arn:aws:lambda:us-east-1:000000000000:function:never-integrated"
        )}),
    )
    .await;
    assert_instance_not_found(
        "PutConnectInstanceIntegration stores nothing",
        status,
        &body,
        &instance_config_not_found_message(INSTANCE),
    );

    // Putting the instance back into the registry makes it usable again — the gate
    // reads the registry's current contents rather than latching — and what it holds is
    // exactly what it held before the refusals.
    router.register_connect_instance(REGION, INSTANCE);
    let after = campaign_names(&router, REGION, "after the refusals").await;
    assert_eq!(
        after, before,
        "expected the refused create to have minted nothing, got {after:?} where {before:?} \
         was held"
    );
    let (status, body) = call(
        &router,
        REGION,
        "GET",
        &format!("/v2/connect-instance/{INSTANCE}/integrations"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        (status, &body["integrationSummaryList"]),
        (200, &integrations_before),
        "expected the refused put to have stored nothing, got {status} {body}"
    );

    // And a create for the re-registered instance is served again.
    let (status, body) = call(
        &router,
        REGION,
        "PUT",
        "/v2/campaigns",
        &campaign_body(INSTANCE, "minted-once-the-account-holds-it-again"),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the re-registered instance to be a campaign target again, \
         got {status} {body}"
    );
}

#[tokio::test]
async fn an_onboarding_record_alone_does_not_make_an_instance_usable() {
    // The other way the halves can disagree: this service holds a FINISHED onboarding
    // record for an id the account's registry never held at all. The registry owns
    // whether the instance exists, so every operation of the class refuses it.
    let instance = "onboarded-but-never-registered";

    for (operation, _served, refused, sentence) in class_operations(instance) {
        let (router, engine) = router_with_engine();
        let state =
            engine.state::<ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State>();
        let started = SystemTime::now() - (ONBOARDING_JOB_DURATION + Duration::from_secs(1));
        {
            let mut store = state.lock();
            store
                .start_instance_onboarding(
                    REGION,
                    instance,
                    EncryptionConfig::default(),
                    // A job whose encryption config asks for the service's own key
                    // needs no key of the caller's, so it settles SUCCEEDED.
                    None,
                    started,
                )
                .expect("room for one onboarding record");
            assert!(
                store.is_onboarded(REGION, instance, SystemTime::now()),
                "case {operation:?}: the fixture's onboarding record is due to have finished, \
                 so the onboarding half of usability holds"
            );
        }

        let (status, body) = send(&router, REGION, &refused).await;
        assert_instance_not_found(operation, status, &body, &sentence(instance));
    }
}

#[tokio::test]
async fn the_gate_follows_the_registry_for_every_id_form_and_region() {
    // Instance ids spanning `InstanceId` (len 1..256, pattern `^[-_.a-zA-Z0-9]+$`, from
    // `smithy_query(query="operation", operation="CreateCampaign")`): the shortest id,
    // the uuid form a Connect instance id takes, every punctuation character the pattern
    // admits, and the longest id the length bound allows.
    let ids: Vec<(&str, String)> = vec![
        ("one character (length minimum)", "a".to_string()),
        (
            "uuid form",
            "11111111-2222-3333-4444-555555555555".to_string(),
        ),
        ("every admitted punctuation", "A-z_0.9".to_string()),
        ("256 characters (length maximum)", "i".repeat(256)),
    ];

    for (form, instance) in ids {
        for region in [REGION, OTHER_REGION] {
            let case = format!("{form} in {region}");
            let (router, _engine) = router_with_engine();
            // Registered and onboarded, waiting for the job's reported status rather
            // than for a span of the clock.
            onboard_instance(&router, region, &instance).await;

            let (status, body) = call(
                &router,
                region,
                "PUT",
                "/v2/campaigns",
                &campaign_body(&instance, "target-while-registered"),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the onboarded, registered instance to be a campaign \
                 target, got {status} {body}"
            );

            // The registry loses the instance: it stops being a campaign target at the
            // same endpoint, with the same record still in this service's own store.
            assert!(
                router.deregister_connect_instance(&instance),
                "case {case:?}: the registered instance has a record to remove"
            );
            let (status, body) = call(
                &router,
                region,
                "PUT",
                "/v2/campaigns",
                &campaign_body(&instance, "target-once-deregistered"),
            )
            .await;
            assert_instance_not_found(&case, status, &body, INSTANCE_NOT_FOUND_MESSAGE);

            // Put back, and it is a target again.
            router.register_connect_instance(region, &instance);
            let (status, body) = call(
                &router,
                region,
                "PUT",
                "/v2/campaigns",
                &campaign_body(&instance, "target-once-registered-again"),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the re-registered instance to be a campaign target \
                 again, got {status} {body}"
            );
        }
    }
}

/// The two operations on the instance's communication limits follow the registry like
/// every other member of the class: once the account no longer holds the instance
/// neither the read nor the write is served, and the refused write persists NOTHING —
/// so the record still carries the config the last SERVED write left, which the read
/// projects again as soon as the account holds the instance once more.
///
/// The rows differ along what the rule generalises over: how many entries the served and
/// the refused `communicationLimitsList` carry (the empty list, one entry, and the
/// `@length` maximum of 2 — source: `smithy_query(query="shape",
/// shape="CommunicationLimits")`), the form of the instance id, and the region the
/// request is signed for.
#[tokio::test]
async fn the_communication_limits_pair_follows_the_registry_and_a_refused_put_stores_nothing() {
    // (case, the instance id, the region, the entries the served put writes, the
    // entries the refused put carries)
    let rows: Vec<(&str, String, &str, usize, usize)> = vec![
        ("one entry, then two", "a".to_string(), REGION, 1, 2),
        (
            "the @length maximum of two entries, then one",
            "11111111-2222-3333-4444-555555555555".to_string(),
            OTHER_REGION,
            2,
            1,
        ),
        (
            "an empty list: communicationLimitsList has no @length minimum",
            "A-z_0.9".to_string(),
            REGION,
            0,
            1,
        ),
        (
            "256 characters (length maximum), then an empty list",
            "i".repeat(256),
            OTHER_REGION,
            1,
            0,
        ),
    ];

    for (case, instance, region, served_entries, refused_entries) in rows {
        let (router, engine) = router_with_engine();
        let path = format!("/v2/connect-instance/{instance}/communication-limits");
        let served = limits_config(served_entries);
        onboard_instance(&router, region, &instance).await;

        // Written and projected while both halves of usability hold, so whatever the
        // second phase answers is about the registry and nothing else.
        let (status, body) = call(&router, region, "PUT", &path, &limits_body(served_entries)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 configuring the usable instance, \
             got {status} {body}"
        );
        let (status, body) = call(&router, region, "GET", &path, &Value::Null).await;
        assert_eq!(
            (status, &body["communicationLimitsConfig"]),
            (200, &served),
            "case {case:?}: expected the read to project the config just put, \
             got {status} {body}"
        );

        assert!(
            router.deregister_connect_instance(&instance),
            "case {case:?}: the onboarded instance has a registry record to remove"
        );

        let refused = limits_body(refused_entries);
        let (status, body) = call(&router, region, "PUT", &path, &refused).await;
        assert_instance_not_found(
            &format!("{case}: the write"),
            status,
            &body,
            INSTANCE_NOT_FOUND_MESSAGE,
        );
        let (status, body) = call(&router, region, "GET", &path, &Value::Null).await;
        assert_instance_not_found(
            &format!("{case}: the read"),
            status,
            &body,
            INSTANCE_NOT_FOUND_MESSAGE,
        );

        // The refused write left the record exactly as the served one did: the store
        // holds no configuration for an instance the account does not hold.
        let state =
            engine.state::<ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State>();
        let held = state
            .lock()
            .instance_onboarding(region, &instance)
            .map(stored_entry_count);
        assert_eq!(
            held,
            Some(Some(served_entries)),
            "case {case:?}: expected the refused put to leave the {served_entries} entries \
             the served put wrote, got {held:?}"
        );

        // Put the instance back, and the read is served again — projecting that same
        // config, since the refusals wrote nothing.
        router.register_connect_instance(region, &instance);
        let (status, body) = call(&router, region, "GET", &path, &Value::Null).await;
        assert_eq!(
            (status, &body["communicationLimitsConfig"]),
            (200, &served),
            "case {case:?}: expected the re-registered instance to project {served} again, \
             got {status} {body}"
        );
    }
}

/// A listing FILTERED by an instance is a question about that instance, so it follows
/// the registry too — in the words its own wire states for an instance it cannot list
/// the campaigns of (the modelled `ValidationException`, HTTP 400, and the service's
/// not-onboarded sentence), while the unfiltered listing over the same store is still
/// served and still holds the campaign.
///
/// The rows differ along what the rule generalises over: the form of the instance id and
/// the region the request is signed for.
#[tokio::test]
async fn a_filtered_listing_follows_the_registry_too() {
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "uuid form",
            "22222222-3333-4444-5555-666666666666".to_string(),
            REGION,
        ),
        (
            "256 characters (length maximum)",
            "c".repeat(256),
            OTHER_REGION,
        ),
    ];

    for (case, instance, region) in rows {
        let (router, _engine) = router_with_engine();
        onboard_instance(&router, region, &instance).await;
        let name = "listed-while-the-account-holds-the-instance";
        let (status, body) = call(
            &router,
            region,
            "PUT",
            "/v2/campaigns",
            &campaign_body(&instance, name),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the usable instance to be a campaign target, \
             got {status} {body}"
        );

        let filter = json!({"filters": {"instanceIdFilter": {"value": instance, "operator": "Eq"}}});
        let (status, body) = call(&router, region, "POST", "/v2/campaigns-summary", &filter).await;
        let listed: Vec<&str> = body["campaignSummaryList"]
            .as_array()
            .map(|summaries| {
                summaries
                    .iter()
                    .filter_map(|summary| summary["name"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            (status, listed),
            (200, vec![name]),
            "case {case:?}: expected the filtered listing to hold the instance's campaign, \
             got {status} {body}"
        );

        assert!(
            router.deregister_connect_instance(&instance),
            "case {case:?}: the onboarded instance has a registry record to remove"
        );

        let (status, body) = call(&router, region, "POST", "/v2/campaigns-summary", &filter).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 filtering by an instance the account does not \
             hold, got {status} {body}"
        );
        assert!(
            error_code(&body).ends_with("ValidationException"),
            "case {case:?}: expected ValidationException, got {:?}",
            error_code(&body)
        );
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(INSTANCE_NOT_ONBOARDED_MESSAGE),
            "case {case:?}: expected the sentence this operation states for an instance it \
             cannot list the campaigns of, got {body}"
        );

        // The refusal is about the FILTER and nothing else: the campaign is still in the
        // store, as the unfiltered listing of the same region reports.
        let names = campaign_names(&router, region, case).await;
        assert_eq!(
            names,
            vec![name.to_string()],
            "case {case:?}: expected the refusal to have removed nothing, got {names:?}"
        );

        // And the filtered listing is served again once the account holds the instance.
        router.register_connect_instance(region, &instance);
        let (status, body) = call(&router, region, "POST", "/v2/campaigns-summary", &filter).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the re-registered instance's listing to be served again, \
             got {status} {body}"
        );
    }
}

/// The READ of an instance's Campaigns configuration follows the registry exactly as the
/// two writers hanging off that same stored configuration do: once the account no longer
/// holds the instance all three answer the one refusal of this class — the 404
/// `ResourceNotFoundException` carrying the configuration sentence — so a caller cannot
/// be told the instance is configured by the read while every writer of that
/// configuration refuses to touch it.
///
/// The read reports and writes nothing, so the refusal leaves the record where it was:
/// the same configuration is projected again, byte for byte, as soon as the account holds
/// the instance once more.
///
/// The rows differ along what the rule generalises over: the form of the instance id
/// (`InstanceId`, len 1..256, pattern `^[-_.a-zA-Z0-9]+$`, from
/// `smithy_query(query="operation", operation="GetConnectInstanceConfig")`) and the region
/// the request is signed for.
#[tokio::test]
async fn the_config_read_follows_the_registry_and_agrees_with_the_writers_off_it() {
    let rows: Vec<(&str, String, &str)> = vec![
        ("one character (length minimum)", "a".to_string(), REGION),
        (
            "uuid form",
            "33333333-4444-5555-6666-777777777777".to_string(),
            OTHER_REGION,
        ),
        ("every admitted punctuation", "A-z_0.9".to_string(), REGION),
        ("256 characters (length maximum)", "d".repeat(256), REGION),
    ];

    for (case, instance, region) in rows {
        let (router, _engine) = router_with_engine();
        let config = format!("/v2/connect-instance/{instance}/config");
        let integrations = format!("/v2/connect-instance/{instance}/integrations");
        onboard_instance(&router, region, &instance).await;

        // Projected while both halves of usability hold, so whatever the second phase
        // answers is about the registry and nothing else.
        let (status, body) = call(&router, region, "GET", &config, &Value::Null).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the onboarded, registered instance's config to be \
             reported, got {status} {body}"
        );
        let projected = body["connectInstanceConfig"].clone();
        assert!(
            projected.is_object(),
            "case {case:?}: expected a connectInstanceConfig to compare later, got {body}"
        );

        assert!(
            router.deregister_connect_instance(&instance),
            "case {case:?}: the onboarded instance has a registry record to remove"
        );

        // The read and the two writes that hang off the very configuration it reports,
        // each driven against the instance the account no longer holds.
        let probes: Vec<(&str, &str, String, Value)> = vec![
            (
                "GetConnectInstanceConfig",
                "GET",
                config.clone(),
                Value::Null,
            ),
            (
                "PutConnectInstanceIntegration",
                "PUT",
                integrations.clone(),
                json!({"integrationConfig": lambda_config(FIRST_FUNCTION)}),
            ),
            (
                "DeleteConnectInstanceIntegration",
                "POST",
                format!("{integrations}/delete"),
                json!({"integrationIdentifier": lambda_identifier(FIRST_FUNCTION)}),
            ),
        ];
        let mut answers: Vec<(&str, (u16, String, String))> = Vec::new();
        for (operation, method, path, body) in &probes {
            let (status, answered) = call(&router, region, method, path, body).await;
            let probe = format!("{case}: {operation}");
            assert_instance_not_found(
                &probe,
                status,
                &answered,
                &instance_config_not_found_message(&instance),
            );
            answers.push((operation, refusal(&answered, status)));
        }
        let (first_operation, first) = answers
            .first()
            .cloned()
            .expect("the configuration class has operations");
        for (operation, answered) in &answers {
            assert_eq!(
                answered, &first,
                "case {case:?}: expected {operation} to answer what {first_operation} \
                 answers ({first:?}), got {answered:?}"
            );
        }

        // The refused read reported nothing and wrote nothing: the account holds the
        // instance again, and the configuration it projects is the one it projected
        // before.
        router.register_connect_instance(region, &instance);
        let (status, body) = call(&router, region, "GET", &config, &Value::Null).await;
        assert_eq!(
            (status, &body["connectInstanceConfig"]),
            (200, &projected),
            "case {case:?}: expected the re-registered instance to project {projected} \
             again, got {status} {body}"
        );
    }
}

/// What the stored onboarding record of a row below says, so the rows span every status
/// such a record can report: the status is read off the record's stored due instant and
/// its failure code, so a job due before the row runs reports its outcome and one due
/// after it is still in progress.
#[derive(Clone, Copy, Debug)]
enum Job {
    /// Due before the row runs, on no failure code: `SUCCEEDED`.
    Succeeded,
    /// Due before the row runs, on the `InstanceOnboardingJobFailureCode` of an
    /// encryption key that resolves to nothing: `FAILED`.
    Failed,
    /// Due well after the row runs, so it reports `IN_PROGRESS` however long the row
    /// takes on however loaded a host.
    InProgress,
}

impl Job {
    /// The instant the job started and the failure code it settles on, as
    /// `start_instance_onboarding` takes them.
    fn record(self) -> (SystemTime, Option<String>) {
        // One job duration and a second past it, so the job is due by the time the row
        // drives its first request without the row waiting for anything.
        let settled = SystemTime::now() - (ONBOARDING_JOB_DURATION + Duration::from_secs(1));
        match self {
            Job::Succeeded => (settled, None),
            Job::Failed => (
                settled,
                Some(ONBOARDING_FAILURE_KMS_KEY_NOT_FOUND.to_string()),
            ),
            // An hour out: no row runs that long, so the reported status is the one the
            // row asserts whatever the host's pace.
            Job::InProgress => (SystemTime::now() + Duration::from_secs(3600), None),
        }
    }

    /// The `InstanceOnboardingJobStatus$status` a record built from [`Self::record`]
    /// reports.
    fn status(self) -> &'static str {
        match self {
            Job::Succeeded => ONBOARDING_STATUS_SUCCEEDED,
            Job::Failed => ONBOARDING_STATUS_FAILED,
            Job::InProgress => ONBOARDING_STATUS_IN_PROGRESS,
        }
    }
}

/// The READ of an instance's onboarding job follows the registry exactly as every other
/// operation of the class does, whatever this service's own record says: the job is a job
/// OF an Amazon Connect instance, so once the account no longer holds that instance there
/// is no job to report on — the 404 `ResourceNotFoundException` carrying the sentence this
/// operation's wire states for that record — and reporting it is not the reader's to
/// decide from a record the registry's own answer contradicts.
///
/// The read writes nothing, so the refusal leaves the record where it was: the same status
/// is reported again as soon as the account holds the instance once more.
///
/// The rows differ along what the rule generalises over: what the stored record says (a
/// job that succeeded, one that failed, one still in progress), the form of the instance
/// id (`InstanceId`, len 1..256, pattern `^[-_.a-zA-Z0-9]+$`, from
/// `smithy_query(query="operation", operation="GetInstanceOnboardingJobStatus")`) and the
/// region the request is signed for.
#[tokio::test]
async fn the_onboarding_status_read_follows_the_registry_whatever_the_record_says() {
    let rows: Vec<(&str, String, &str, Job)> = vec![
        (
            "a succeeded job, one character (length minimum)",
            "a".to_string(),
            REGION,
            Job::Succeeded,
        ),
        (
            "a job still in progress, uuid form",
            "44444444-5555-6666-7777-888888888888".to_string(),
            OTHER_REGION,
            Job::InProgress,
        ),
        (
            "a failed job, every admitted punctuation",
            "A-z_0.9".to_string(),
            REGION,
            Job::Failed,
        ),
        (
            "a succeeded job, 256 characters (length maximum)",
            "e".repeat(256),
            OTHER_REGION,
            Job::Succeeded,
        ),
    ];

    for (case, instance, region, job) in rows {
        let (router, engine) = router_with_engine();
        let path = format!("/v2/connect-instance/{instance}/onboarding");
        router.register_connect_instance(region, &instance);
        let state =
            engine.state::<ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State>();
        let (started, failure_code) = job.record();
        state
            .lock()
            .start_instance_onboarding(
                region,
                &instance,
                EncryptionConfig::default(),
                failure_code,
                started,
            )
            .unwrap_or_else(|refused| {
                panic!("case {case:?}: room for one onboarding record, got {refused:?}")
            });

        // Reported while the account holds the instance, so whatever the next phase
        // answers is about the registry and nothing else.
        let (status, body) = call(&router, region, "GET", &path, &Value::Null).await;
        assert_eq!(
            (
                status,
                body.pointer("/connectInstanceOnboardingJobStatus/status")
                    .and_then(Value::as_str)
            ),
            (200, Some(job.status())),
            "case {case:?}: expected the stored job to be reported, got {status} {body}"
        );

        assert!(
            router.deregister_connect_instance(&instance),
            "case {case:?}: the registered instance has a registry record to remove"
        );

        let (status, body) = call(&router, region, "GET", &path, &Value::Null).await;
        assert_instance_not_found(
            case,
            status,
            &body,
            &onboarding_job_not_found_message(&instance),
        );

        // The refusal reported nothing and removed nothing: this service still holds
        // the record, which is why the read is the registry's answer and not a record
        // the refusal went and deleted.
        let held = state
            .lock()
            .instance_onboarding(region, &instance)
            .map(|record| record.status_at(SystemTime::now()));
        assert_eq!(
            held,
            Some(job.status()),
            "case {case:?}: expected the refused read to leave the stored record at \
             {:?}, got {held:?}",
            job.status()
        );

        // Put the instance back, and the same status is reported again.
        router.register_connect_instance(region, &instance);
        let (status, body) = call(&router, region, "GET", &path, &Value::Null).await;
        assert_eq!(
            (
                status,
                body.pointer("/connectInstanceOnboardingJobStatus/status")
                    .and_then(Value::as_str)
            ),
            (200, Some(job.status())),
            "case {case:?}: expected the re-registered instance's job to report {:?} \
             again, got {status} {body}",
            job.status()
        );
    }
}

/// Write the onboarding record `job` describes for `instance` in `region`, straight into
/// this service's own store — the state a row needs is "this service holds a record for
/// an id the registry does not", which no sequence of API calls can reach once the
/// account has given the id up.
fn store_onboarding_record(
    engine: &engine::InMemoryEngine,
    region: &str,
    instance: &str,
    job: Job,
    case: &str,
) {
    let (started, failure_code) = job.record();
    engine
        .state::<ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State>()
        .lock()
        .start_instance_onboarding(
            region,
            instance,
            EncryptionConfig::default(),
            failure_code,
            started,
        )
        .unwrap_or_else(|refused| {
            panic!("case {case:?}: room for one onboarding record, got {refused:?}")
        });
}

/// The status this service's own store reports for `instance`'s onboarding job in
/// `region` right now, or `None` when it holds no record of one.
fn held_status(
    engine: &engine::InMemoryEngine,
    region: &str,
    instance: &str,
) -> Option<&'static str> {
    engine
        .state::<ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State>()
        .lock()
        .instance_onboarding(region, instance)
        .map(|record| record.status_at(SystemTime::now()))
}

/// `DELETE /v2/connect-instance/{instance}/onboarding` through `region`'s endpoint.
async fn delete_onboarding_job(router: &Harness, region: &str, instance: &str) -> (u16, Value) {
    call(
        router,
        region,
        "DELETE",
        &format!("/v2/connect-instance/{instance}/onboarding"),
        &Value::Null,
    )
    .await
}

/// The WRITE on an instance's onboarding job follows the registry exactly as the read of
/// the same record does: the job is a job OF an Amazon Connect instance, so once the
/// account no longer holds that instance there is no job to clear — the 404
/// `ResourceNotFoundException` carrying the sentence this operation's wire states for that
/// record — and the refusal removes nothing, however this service's own record reads.
///
/// Once the account holds the id again the call answers by its OWN status rule, which is
/// what shows the registry decided only whether there was an instance to act on: a FAILED
/// job is cleared, and a job in any other status is the modelled conflict.
///
/// The rows differ along what the rule generalises over: what this service's store holds
/// (a job that failed — the one status this operation clears — one that succeeded, one
/// still in progress, and no record at all), the form of the instance id (`InstanceId`,
/// len 1..256, pattern `^[-_.a-zA-Z0-9]+$`, from
/// `smithy_query(query="operation", operation="DeleteInstanceOnboardingJob")`) and the
/// region the request is signed for.
#[tokio::test]
async fn the_onboarding_job_delete_follows_the_registry_whatever_the_record_says() {
    let rows: Vec<(&str, String, &str, Option<Job>)> = vec![
        (
            "a failed job, uuid form",
            "99999999-aaaa-bbbb-cccc-dddddddddddd".to_string(),
            REGION,
            Some(Job::Failed),
        ),
        (
            "a failed job, one character (length minimum)",
            "f".to_string(),
            OTHER_REGION,
            Some(Job::Failed),
        ),
        (
            "a succeeded job, every admitted punctuation",
            "D-e_1.7".to_string(),
            REGION,
            Some(Job::Succeeded),
        ),
        (
            "a job still in progress, 256 characters (length maximum)",
            "g".repeat(256),
            OTHER_REGION,
            Some(Job::InProgress),
        ),
        (
            "no onboarding record at all",
            "registry-gate-delete-without-a-record".to_string(),
            REGION,
            None,
        ),
    ];

    for (case, instance, region, job) in rows {
        let (router, engine) = router_with_engine();
        router.register_connect_instance(region, &instance);
        if let Some(job) = job {
            store_onboarding_record(&engine, region, &instance, job, case);
        }

        // The account gives the instance up — Amazon Connect's `DeleteInstance` is the
        // only call that drops an id from the registry.
        assert!(
            router.deregister_connect_instance(&instance),
            "case {case:?}: the registered instance has a registry record to remove"
        );

        let (status, body) = delete_onboarding_job(&router, region, &instance).await;
        assert_instance_not_found(
            case,
            status,
            &body,
            &onboarding_job_not_found_message(&instance),
        );

        // The refused delete removed nothing: this service still holds whatever it held,
        // at the status it held it at.
        let held = held_status(&engine, region, &instance);
        let expected = job.map(Job::status);
        assert_eq!(
            held, expected,
            "case {case:?}: expected the refused delete to leave the stored record at \
             {expected:?}, got {held:?}"
        );

        // The sibling operation on the very same record refuses the same request the same
        // way, so the two cannot disagree about an instance neither of them can serve.
        let path = format!("/v2/connect-instance/{instance}/onboarding");
        let (read_status, read_body) = call(&router, region, "GET", &path, &Value::Null).await;
        assert_eq!(
            (
                read_status,
                error_code(&read_body),
                error_message(&read_body)
            ),
            (status, error_code(&body), error_message(&body)),
            "case {case:?}: expected GetInstanceOnboardingJobStatus to refuse exactly as \
             the delete did ({status} {body}), got {read_status} {read_body}"
        );

        // Put the instance back, and the call answers by its own status rule.
        router.register_connect_instance(region, &instance);
        let (status, body) = delete_onboarding_job(&router, region, &instance).await;
        match job {
            Some(Job::Failed) => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the re-registered instance's failed job to be \
                     cleared, got {status} {body}"
                );
                let held = held_status(&engine, region, &instance);
                assert_eq!(
                    held, None,
                    "case {case:?}: expected the accepted delete to clear the record, got \
                     {held:?}"
                );
            }
            Some(Job::Succeeded | Job::InProgress) => {
                assert_eq!(
                    status, 409,
                    "case {case:?}: expected HTTP 409 deleting a job that has not failed, \
                     got {status} {body}"
                );
                assert!(
                    error_code(&body).ends_with("InvalidStateException"),
                    "case {case:?}: expected InvalidStateException, got {:?}",
                    error_code(&body)
                );
                assert_eq!(
                    error_message(&body),
                    ONBOARDING_JOB_NOT_FAILED_MESSAGE,
                    "case {case:?}: expected the fixed refusal text of a job that has not \
                     failed, got {body}"
                );
            }
            None => assert_instance_not_found(
                case,
                status,
                &body,
                &onboarding_job_not_found_message(&instance),
            ),
        }
    }
}

/// The refused delete is still an attempt to CHANGE a Connect instance, so it leaves
/// exactly one audit record, naming the modelled error it answered with rather than the
/// accepted outcome — and the accepted delete of the same record, once the account holds
/// the id again, leaves the accepted one.
///
/// Its instance ids are this case's own, because the capture the records land in is
/// process-wide.
#[tokio::test]
async fn the_refused_onboarding_job_delete_records_the_error_it_answered_with() {
    let captured = audit_capture();

    for (case, region, job) in [
        ("audit-registry-gate-delete-failed", REGION, Job::Failed),
        (
            "audit-registry-gate-delete-succeeded",
            OTHER_REGION,
            Job::Succeeded,
        ),
    ] {
        let (router, engine) = router_with_engine();
        router.register_connect_instance(region, case);
        store_onboarding_record(&engine, region, case, job, case);
        assert!(
            router.deregister_connect_instance(case),
            "case {case:?}: the registered instance has a registry record to remove"
        );

        let before = records_for(captured, case).len();
        let (status, body) = delete_onboarding_job(&router, region, case).await;
        assert_instance_not_found(case, status, &body, &onboarding_job_not_found_message(case));

        let mut after = records_for(captured, case);
        let added = after.split_off(before);
        let outcomes: Vec<(String, String)> = added
            .iter()
            .map(|record| (field(record, "operation"), field(record, "outcome")))
            .collect();
        assert_eq!(
            outcomes,
            vec![(
                "DeleteInstanceOnboardingJob".to_string(),
                "ResourceNotFoundException".to_string(),
            )],
            "case {case:?}: expected one record naming the refusal, got {outcomes:?} \
             ({added:?})"
        );
    }
}
