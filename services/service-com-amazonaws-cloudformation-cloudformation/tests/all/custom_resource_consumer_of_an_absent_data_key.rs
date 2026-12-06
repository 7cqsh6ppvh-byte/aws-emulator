// SPDX-License-Identifier: CC0-1.0

//! A resource whose `Fn::GetAtt` reads a key the custom-resource provider's response `Data`
//! does NOT carry, end to end over the awsQuery wire.
//!
//! RULE: a custom resource's attributes are exactly the `Data` its provider answered with, so a
//! declaration reading one is resolved only once that answer is in hand — and a declaration
//! naming a key the answer LACKS fails the resource that reads it: CloudFormation records one
//! `CREATE_FAILED` event for that resource whose `ResourceStatusReason` is the vendor-response
//! attribute error naming the attribute read and the response object it was read from (the
//! stack, the provider's logical id and the id of the request that answer answered), never
//! sends that resource's own provider a request, and takes the stack to `ROLLBACK_COMPLETE`.
//! A key the `Data` DOES carry resolves to its value, which is what the consuming resource is
//! created with, and the stack completes.
//!
//! `stack_configuration_and_provider_limits.rs` holds the wording of that diagnostic for one
//! absent key; this suite holds the whole leg a client observes — the single event, the stack's
//! rollback, and the provider request the failed consumer is never sent — over the set of ways
//! a key can be absent.
//!
//! Every assertion drives the emulator through its own wire: the stack operations over
//! CloudFormation's awsQuery endpoint, and each provider's answer as the plain, unsigned HTTP
//! `PUT` to the published `ResponseURL`, through the shared sequence
//! [`super::custom_resource_providers`] spells once. Nothing here answers for the CONSUMER: a
//! row whose stack concluded because this suite released it would therefore fail.
//!
//! The rows differ along what the rule generalises over: whether the key read is one the answer
//! carries, HOW it is absent (a name nothing in the answer resembles, a name differing from a
//! present one only in case, and an answer carrying no `Data` at all), how many entries the
//! answer carries, and which spelling of `Fn::GetAtt` reads it (the two-part array form and the
//! dotted short form).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::provisioning::custom_resource;
use service_com_amazonaws_cloudformation_cloudformation::state::status;

use crate::custom_resource_providers::{
    awaited_request, awaited_request_of_type, emulator, put_response,
};
use crate::harness::create_stack;
use crate::stack_lifecycle::{
    describe_stack, resource_event_reason, resource_event_statuses, xml_text,
};
use crate::stack_configuration_and_provider_limits::topic_arn;
use crate::custom_resource_providers::PROVIDER_TOPIC;

/// The logical ids every row's template declares: the provider whose answer carries the `Data`,
/// and the resource whose own declaration reads one of its keys.
const PROVIDER: &str = "Provider";
const CONSUMER: &str = "Consumer";

/// The key the provider's answer carries for the rows that answer with any `Data` at all, and
/// the value it carries under it — text a form body and an XML envelope both have to deliver
/// unharmed.
const PRESENT: &str = "Present";
const PRESENT_VALUE: &str = "https://provisioned.example.invalid/queue?v=1 & ✓";

/// A second entry the answer carries, so a row reading a key the answer lacks is reading one
/// absent from an answer that carried several.
const OTHER: &str = "Other";
const OTHER_VALUE: &str = "second";

/// The `PhysicalResourceId` the provider mints for itself.
const PROVIDER_INSTANCE: &str = "provider-instance";

/// How long one observation of work the CLOCK owes — a stack concluding, a provider request
/// being published, an event becoming readable — goes on looking before this suite calls it a
/// hang, and how long it hands the runtime back between two looks.
///
/// A generous wall-clock DEADLINE over a loop that waits for the CONDITION: a row fails only
/// when the work never happened, never because the host was busy, and nothing here asserts how
/// long anything took.
const BUDGET: Duration = Duration::from_secs(60);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The template one row deploys: the provider, and the consumer whose own property reads
/// `attribute` of it.
fn template(attribute: &str, dotted: bool) -> String {
    let read = if dotted {
        json!({"Fn::GetAtt": format!("{PROVIDER}.{attribute}")})
    } else {
        json!({"Fn::GetAtt": [PROVIDER, attribute]})
    };
    json!({
        "Resources": {
            PROVIDER: {
                "Type": "Custom::Source",
                "Properties": {custom_resource::SERVICE_TOKEN: topic_arn(PROVIDER_TOPIC)},
            },
            CONSUMER: {
                "Type": "Custom::Sink",
                "Properties": {
                    custom_resource::SERVICE_TOKEN: topic_arn(PROVIDER_TOPIC),
                    "Value": read,
                },
            },
        },
    })
    .to_string()
}

/// The status `stack_name` reports, with the body that reported it.
async fn reported(case: &str, router: &MultiServiceRouter, stack_name: &str) -> (String, String) {
    let (code, body) = describe_stack(router, stack_name).await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStacks({stack_name}) must answer, got {code} {body}"
    );
    (xml_text(&body, "StackStatus").unwrap_or_default(), body)
}

/// Answer the provider's `Create` with `data`, and the stack id and request id that answer
/// answered — which is the response OBJECT the attribute error names.
async fn provider_answered(
    case: &str,
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    stack_name: &str,
    data: &Value,
) -> (String, String) {
    let deadline = Instant::now() + BUDGET;
    loop {
        if let Some((stack_id, request, _)) = awaited_request(engine, stack_name, PROVIDER) {
            // The consumer is asked NOTHING before the provider has answered: what its
            // declaration reads is not resolved yet.
            let held = awaited_request(engine, stack_name, CONSUMER);
            assert!(
                held.is_none(),
                "case {case:?}: the consumer may not be asked before the provider answers, got \
                 {held:?}"
            );
            let (code, body) = put_response(
                router,
                engine,
                &stack_id,
                PROVIDER,
                &request.request_id,
                &json!({
                    "Status": custom_resource::SUCCESS,
                    "PhysicalResourceId": PROVIDER_INSTANCE,
                    "Data": data,
                }),
            )
            .await;
            assert_eq!(
                code, 200,
                "case {case:?}: the provider's answer must be accepted, got {code} with {body}"
            );
            return (stack_id, request.request_id);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the provider was never sent a request about {PROVIDER}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Poll the stack until it leaves every `*_IN_PROGRESS` status, answering only the requests the
/// PROVIDER is sent — the teardown a rollback owes it — and asserting at every look that the
/// consumer is sent none.
async fn settled_without_asking_the_consumer(
    case: &str,
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    stack_name: &str,
) -> (String, String) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let held = awaited_request(engine, stack_name, CONSUMER);
        assert!(
            held.is_none(),
            "case {case:?}: a consumer whose attribute never resolved must be sent no provider \
             request at all, got {held:?}"
        );
        let (reported_status, body) = reported(case, router, stack_name).await;
        if !reported_status.ends_with("_IN_PROGRESS") {
            return (reported_status, body);
        }
        if let Some((stack_id, request, _)) =
            awaited_request_of_type(engine, stack_name, PROVIDER, "Delete")
        {
            put_response(
                router,
                engine,
                &stack_id,
                PROVIDER,
                &request.request_id,
                &json!({
                    "Status": custom_resource::SUCCESS,
                    "PhysicalResourceId": PROVIDER_INSTANCE,
                }),
            )
            .await;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {stack_name:?} never left an in-progress status; last was \
             {reported_status:?} with {body}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The `ResourceStatusReason` the stack recorded for `logical_id` reaching `resource_status`,
/// polled for: a stack's events become readable as its own clock reaches them.
async fn recorded_reason(
    case: &str,
    router: &MultiServiceRouter,
    stack_name: &str,
    logical_id: &str,
    resource_status: &str,
) -> String {
    let deadline = Instant::now() + BUDGET;
    loop {
        let reason = resource_event_reason(router, stack_name, logical_id, resource_status).await;
        if !reason.is_empty() {
            return reason;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {stack_name:?} never recorded a {resource_status} event for \
             {logical_id:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The request the consumer is sent once the provider's answer has released it, polled for.
async fn consumer_request(
    case: &str,
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    stack_name: &str,
) -> (String, custom_resource::ProviderRequest) {
    let deadline = Instant::now() + BUDGET;
    loop {
        if let Some((stack_id, request, _)) = awaited_request(engine, stack_name, CONSUMER) {
            return (stack_id, request);
        }
        let (reported_status, body) = reported(case, router, stack_name).await;
        assert!(
            reported_status.ends_with("_IN_PROGRESS"),
            "case {case:?}: the stack concluded without ever asking the consumer, got \
             {reported_status:?} with {body}"
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the consumer was never sent a request"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One row of either table: the answer's `Data`, and the key the consumer reads off it.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    /// The `Data` the provider answers the `Create` with.
    data: fn() -> Value,
    /// The attribute the consumer's declaration reads.
    attribute: &'static str,
    /// Whether that read is spelled in the dotted short form.
    dotted: bool,
}

/// A consumer reading a key the provider's answer CARRIES is created with that key's value,
/// and the stack completes.
#[tokio::test]
async fn a_consumer_reading_a_key_the_data_carries_is_created_with_its_value() {
    let rows: &[Row] = &[
        Row {
            case: "a key the answer carries, read as an array",
            stack_name: "data-key-present-array",
            data: || json!({PRESENT: PRESENT_VALUE, OTHER: OTHER_VALUE}),
            attribute: PRESENT,
            dotted: false,
        },
        Row {
            case: "the same key, read in the dotted short form",
            stack_name: "data-key-present-dotted",
            data: || json!({PRESENT: PRESENT_VALUE}),
            attribute: PRESENT,
            dotted: true,
        },
    ];
    for row in rows {
        let case = row.case;
        let (router, engine) = emulator(case).await;
        let (code, body) = create_stack(
            &router,
            row.stack_name,
            &template(row.attribute, row.dotted),
            &[],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must be accepted, got {code} with {body}"
        );
        let (stack_id, _) =
            provider_answered(case, &router, &engine, row.stack_name, &(row.data)()).await;
        assert!(
            !stack_id.is_empty(),
            "case {case:?}: the stack the provider answered for must have an id"
        );
        // The consumer's own request carries what `Fn::GetAtt` resolved to against the answer.
        let (_, request) = consumer_request(case, &router, &engine, row.stack_name).await;
        assert_eq!(
            request.properties.get("Value").and_then(Value::as_str),
            Some(PRESENT_VALUE),
            "case {case:?}: expected the consumer to be asked with the published value, got {:?}",
            request.properties
        );
        let (code, body) = put_response(
            &router,
            &engine,
            &stack_id,
            CONSUMER,
            &request.request_id,
            &json!({
                "Status": custom_resource::SUCCESS,
                "PhysicalResourceId": "consumer-instance",
            }),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the consumer's answer must be accepted, got {code} with {body}"
        );
        let deadline = Instant::now() + BUDGET;
        let settled = loop {
            let (reported_status, body) = reported(case, &router, row.stack_name).await;
            if !reported_status.ends_with("_IN_PROGRESS") {
                break reported_status;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: {:?} never concluded; last was {reported_status:?} with {body}",
                row.stack_name
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        };
        assert_eq!(
            settled,
            status::CREATE_COMPLETE,
            "case {case:?}: both resources answered, so the stack must complete, got {settled}"
        );
    }
}

/// A consumer reading a key the provider's answer LACKS fails with the vendor-response
/// attribute error — once — is sent no provider request of its own, and rolls the stack back.
#[tokio::test]
async fn a_consumer_reading_a_key_the_data_lacks_fails_and_rolls_the_stack_back() {
    let rows: &[Row] = &[
        Row {
            case: "a key the answer does not carry at all",
            stack_name: "data-key-absent",
            data: || json!({PRESENT: PRESENT_VALUE, OTHER: OTHER_VALUE}),
            attribute: "Missing",
            dotted: false,
        },
        Row {
            // An attribute name is matched as the answer spelled it: a key differing only in
            // case is a key the answer does not carry.
            case: "a key differing from a present one only in case",
            stack_name: "data-key-case",
            data: || json!({PRESENT: PRESENT_VALUE}),
            attribute: "present",
            dotted: false,
        },
        Row {
            case: "an answer carrying no Data at all",
            stack_name: "data-key-no-data",
            data: || json!({}),
            attribute: PRESENT,
            dotted: false,
        },
        Row {
            case: "an absent key read in the dotted short form",
            stack_name: "data-key-absent-dotted",
            data: || json!({PRESENT: PRESENT_VALUE}),
            attribute: "Absent",
            dotted: true,
        },
    ];
    for row in rows {
        let case = row.case;
        let (router, engine) = emulator(case).await;
        let (code, body) = create_stack(
            &router,
            row.stack_name,
            &template(row.attribute, row.dotted),
            &[],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must be accepted, got {code} with {body}"
        );
        let (stack_id, request_id) =
            provider_answered(case, &router, &engine, row.stack_name, &(row.data)()).await;

        let (settled, body) =
            settled_without_asking_the_consumer(case, &router, &engine, row.stack_name).await;
        assert_eq!(
            settled,
            status::ROLLBACK_COMPLETE,
            "case {case:?}: a key the answer lacks must roll the stack back, got {settled} with \
             {body}"
        );

        // What is missing is a member of the VENDOR's response, so the diagnostic names the
        // attribute read and the response object it was read from: the stack, the provider and
        // the request that answer answered.
        let expected = custom_resource::vendor_response_missing_attribute(
            row.attribute,
            &stack_id,
            PROVIDER,
            &request_id,
        );
        let reason = recorded_reason(case, &router, row.stack_name, CONSUMER, "CREATE_FAILED").await;
        assert_eq!(
            reason, expected,
            "case {case:?}: expected the vendor-response attribute error {expected:?}, got \
             {reason:?}"
        );
        // ONE such event: the resource is failed once, not once per look.
        let statuses = resource_event_statuses(&router, case, row.stack_name, CONSUMER).await;
        let failures = statuses
            .iter()
            .filter(|reported| *reported == "CREATE_FAILED")
            .count();
        assert_eq!(
            failures, 1,
            "case {case:?}: expected exactly one CREATE_FAILED event for {CONSUMER:?}, got \
             {statuses:?}"
        );
    }
}
