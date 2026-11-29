// SPDX-License-Identifier: CC0-1.0

//! The FORM a parameter policy's attributes have to be in, end to end over the front door.
//!
//! RULE under test: **a `Policies` attribute states one thing about the policy in the form
//! that thing has — the time an expiration comes due is an instant, the unit a notification's
//! period is measured in is one of the units the service states them in — and a put carrying
//! an attribute outside its form is refused 400 `InvalidPolicyAttributeException`, storing
//! nothing.** An attribute the service cannot read configures a policy that could never act,
//! so accepting it would record a policy nothing can ever do anything with.
//!
//! Source of the forms: "This policy deletes the parameter after it expires. When you create
//! the policy, you specify the expiration date" and a notification is raised "before or after
//! the expiration time is reached, in units of days or hours"
//! (`smithy_query(query="doc", shape="PutParameterRequest", member="Policies")`). The modelled
//! class is `InvalidPolicyAttributeException`, "a policy attribute or its value is invalid"
//! (`smithy_query(query="operation", operation="PutParameter")`).
//!
//! The rows differ along what the rule generalises over: for the instant, the SPELLING of the
//! time (the documented form with and without a fractional second, with an offset instead of
//! `Z`) and the ways a value is no instant at all (prose, an out-of-range field, an epoch
//! count, an empty string, a JSON value that is not a string); for the unit, each unit the
//! doc names, in either case, and tokens that name no unit of time the policy admits.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body. Nothing reaches into the
//! state struct: every refusal is followed by the read that shows nothing was stored.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, error_code, error_message, router};

/// The modelled class an attribute outside its form is refused as (httpError 400,
/// awsQueryError `InvalidPolicyAttributeException`).
const INVALID_ATTRIBUTE: &str = "InvalidPolicyAttributeException";

/// The sentence a time that is no instant is refused with: the value the request carried, and
/// nothing else of it.
fn invalid_timestamp(value: &str) -> String {
    format!("Invalid timestamp format: {value}.")
}

/// The sentence a unit outside the set is refused with: the units a period MAY be stated in,
/// listed as the service names the units themselves.
const INVALID_UNIT: &str = "Supported time units: DAYS HOURS";

/// An advanced-tier put of one policy against `name` — "Standard parameters … can't be
/// configured to use parameter policies"
/// (`smithy_query(query="doc", shape="PutParameterRequest", member="Tier")`).
async fn put(router: &MultiServiceRouter, name: &str, policy: Value) -> (u16, Value) {
    call(
        router,
        "PutParameter",
        &json!({
            "Name": name,
            "Type": "String",
            "Value": "never",
            "Tier": "Advanced",
            "Policies": json!([policy]).to_string(),
        }),
    )
    .await
}

/// Assert the put created nothing at all.
async fn created_nothing(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, read) = call(router, "GetParameter", &json!({ "Name": name })).await;
    assert_eq!(
        (status, error_code(&read).as_str()),
        (400, "ParameterNotFound"),
        "case {case:?}: a refused put must create nothing, got {status} {read}"
    );
}

/// Assert the put was served and its policy is reported back on the version it created.
async fn created_with_the_policy(router: &MultiServiceRouter, case: &str, name: &str, body: &Value) {
    assert_eq!(
        body["Version"].as_i64(),
        Some(1),
        "case {case:?}: expected the put to create a version, got {body}"
    );
    let (status, history) = call(router, "GetParameterHistory", &json!({ "Name": name })).await;
    let policies = history["Parameters"][0]["Policies"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default();
    assert_eq!(
        (status, policies),
        (200, 1),
        "case {case:?}: expected the accepted policy to be recorded on the version, got \
         {status} {history}"
    );
}

/// An expiration's time is an instant: the forms the service states one in are served, and a
/// value that is no instant is refused naming that value.
#[tokio::test]
async fn an_expiration_states_its_time_as_an_instant() {
    let router = router();

    // (case, the value the Timestamp attribute carries, whether it is an instant)
    let rows: &[(&str, Value, bool)] = &[
        (
            "the documented form, with a fractional second",
            json!("2035-01-01T00:00:00.000Z"),
            true,
        ),
        ("the same instant without one", json!("2035-06-30T23:59:59Z"), true),
        (
            "an instant stated at an offset instead of Z",
            json!("2035-06-30T23:59:59+02:00"),
            true,
        ),
        ("prose instead of a time", json!("tomorrow"), false),
        ("a field outside its range", json!("2035-13-01T00:00:00Z"), false),
        ("an epoch second count", json!("2051222400"), false),
        ("no value at all", json!(""), false),
        ("a JSON number rather than a time", json!(7), false),
        ("a JSON boolean rather than a time", json!(true), false),
    ];

    for (index, (case, stated, instant)) in rows.iter().enumerate() {
        let name = format!("/policies/expiration/{index}");
        let (status, body) = put(
            &router,
            &name,
            json!({
                "Type": "Expiration",
                "Version": "1.0",
                "Attributes": { "Timestamp": stated },
            }),
        )
        .await;
        if *instant {
            assert_eq!(
                status, 200,
                "case {case:?} ({stated}): expected the instant to be accepted, got {status} \
                 {body}"
            );
            created_with_the_policy(&router, case, &name, &body).await;
            continue;
        }
        // The sentence names the value the request carried, however the document spelled it.
        let quoted = stated
            .as_str()
            .map_or_else(|| stated.to_string(), str::to_string);
        assert_eq!(
            (status, error_code(&body), error_message(&body)),
            (400, INVALID_ATTRIBUTE.to_string(), invalid_timestamp(&quoted)),
            "case {case:?} ({stated}): expected the attribute refusal, got {status} {body}"
        );
        created_nothing(&router, case, &name).await;
    }
}

/// A notification's period is measured in one of the units the service states them in: those
/// units are served, and any other token is refused with the set.
#[tokio::test]
async fn a_notification_states_its_period_in_one_of_the_units() {
    let router = router();

    // (case, the value the Unit attribute carries, whether it names a unit). The units are
    // "days or hours"; the refusal lists them upper-case, so which case a document writes one
    // in is not what the attribute states.
    let rows: &[(&str, Value, bool)] = &[
        ("the unit the examples use", json!("Days"), true),
        ("the other unit the doc names", json!("Hours"), true),
        ("the same unit upper-case, as the refusal lists it", json!("DAYS"), true),
        ("a unit of time no policy is measured in", json!("Weeks"), false),
        ("a finer unit than the doc names", json!("Minutes"), false),
        ("a unit naming nothing of time", json!("Parsecs"), false),
        ("no value at all", json!(""), false),
        ("a JSON number rather than a unit", json!(7), false),
    ];

    // Both notification types measure a period, so both are held to the same unit set
    // (`Policies` doc: ExpirationNotification is measured from the expiration, and
    // NoChangeNotification from the parameter's own last change).
    for (index, (case, stated, unit)) in rows.iter().enumerate() {
        let name = format!("/policies/notification/{index}");
        let (status, body) = put(
            &router,
            &name,
            json!({
                "Type": "NoChangeNotification",
                "Version": "1.0",
                "Attributes": { "After": "7", "Unit": stated },
            }),
        )
        .await;
        if *unit {
            assert_eq!(
                status, 200,
                "case {case:?} ({stated}): expected the unit to be accepted, got {status} {body}"
            );
            created_with_the_policy(&router, case, &name, &body).await;
            continue;
        }
        assert_eq!(
            (status, error_code(&body), error_message(&body)),
            (400, INVALID_ATTRIBUTE.to_string(), INVALID_UNIT.to_string()),
            "case {case:?} ({stated}): expected the attribute refusal, got {status} {body}"
        );
        assert!(
            !error_message(&body).contains(&name),
            "case {case:?}: the sentence carries nothing of the request, got {}",
            error_message(&body)
        );
        created_nothing(&router, case, &name).await;
    }
}

/// The forms hold wherever a policy states them: an expiration beside the notification it is
/// measured from is refused for EITHER attribute being outside its form, and the whole
/// document is refused — so one unreadable attribute stores none of them.
#[tokio::test]
async fn one_unreadable_attribute_refuses_the_whole_document() {
    let router = router();

    // (case, the expiration's time, the notification's unit, the sentence the put is refused
    // with — `None` where the document stands)
    let rows: &[(&str, &str, &str, Option<String>)] = &[
        ("both attributes in form", "2035-01-01T00:00:00.000Z", "Days", None),
        (
            "the expiration's time is not an instant",
            "next year",
            "Days",
            Some(invalid_timestamp("next year")),
        ),
        (
            "the notification's unit names no unit",
            "2035-01-01T00:00:00.000Z",
            "Fortnights",
            Some(INVALID_UNIT.to_string()),
        ),
    ];

    for (index, (case, timestamp, unit, refusal)) in rows.iter().enumerate() {
        let name = format!("/policies/set/{index}");
        let (status, body) = call(
            &router,
            "PutParameter",
            &json!({
                "Name": name,
                "Type": "String",
                "Value": "never",
                "Tier": "Advanced",
                "Policies": json!([
                    {
                        "Type": "Expiration",
                        "Version": "1.0",
                        "Attributes": { "Timestamp": timestamp },
                    },
                    {
                        "Type": "ExpirationNotification",
                        "Version": "1.0",
                        "Attributes": { "Before": "7", "Unit": unit },
                    },
                ])
                .to_string(),
            }),
        )
        .await;
        let Some(sentence) = refusal else {
            assert_eq!(
                (status, body["Version"].as_i64()),
                (200, Some(1)),
                "case {case:?}: expected the document to be served, got {status} {body}"
            );
            continue;
        };
        assert_eq!(
            (status, error_code(&body), error_message(&body)),
            (400, INVALID_ATTRIBUTE.to_string(), sentence.clone()),
            "case {case:?}: expected the attribute refusal, got {status} {body}"
        );
        created_nothing(&router, case, &name).await;
    }
}
