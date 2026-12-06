// SPDX-License-Identifier: CC0-1.0

//! How this service refuses a submitted USER ATTRIBUTE whose value is longer than an
//! attribute value may be, over the wire, driven exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: the ceiling on a user attribute's VALUE is a check against the
//! pool's schema rather than a clause about a member position, so a request submitting a
//! longer value is refused HTTP 400 `InvalidParameterException` with the sentence stated per
//! ATTRIBUTE — `The value of the attribute <the attribute the request named> must have a
//! length less than or equal to <the maximum> characters` — and the rejected value is quoted
//! nowhere. The maximum is the one the model declares: `AttributeType.Value` targets
//! `AttributeValueType` (`smithy_query(query="shape",shape="AttributeType")`).
//!
//! The rows differ along what the rule generalises over: which operation submits the
//! attributes (both registrations), WHICH attribute carries the value (a standard claim and
//! a custom one), where in the submitted list it sits (first and second), and how far past
//! the maximum the value is (one character and far past it) — the sentence naming the
//! model's maximum either way. A value AT the maximum is the boundary: it is no refusal of
//! this rule.
//!
//! The same sentence refuses the same value on the two attribute UPDATES, which reach it in
//! their own handler from the pool's schema beside the submitted pairs
//! (`attribute_write_value_rules.rs` holds those rows), so this file covers the registration
//! half and does not restate theirs.
//!
//! The harness is the one `log_delivery_configuration.rs` builds for this service, reached
//! through the test crate root rather than copied.

use serde_json::{json, Value};

use crate::log_delivery_configuration::{call, error_code, error_message, router};

/// The error every refusal below carries.
const INVALID_PARAMETER_EXCEPTION: &str = "InvalidParameterException";

/// The most characters one user attribute's value may carry: `AttributeValueType`'s
/// `@length` maximum (`smithy_query(query="shape",shape="AttributeValueType")`).
const MAX_ATTRIBUTE_VALUE_CHARS: usize = 2048;

/// A `UserPoolId` inside `UserPoolIdType`'s rules: a request refused for this ceiling never
/// reaches a handler, so no pool has to exist.
const POOL_ID: &str = "us-east-1_attributeceiling";

/// A `ClientId` inside `ClientIdType`'s rules, for the self-service registration.
const CLIENT_ID: &str = "1h57kf5cpq17m0eml12EXAMPLE";

/// A `Username` inside `UsernameType`'s rules.
const USERNAME: &str = "jane.doe";

/// The sentence a value past the ceiling earns, over the attribute it was submitted for and
/// the maximum its value may have.
fn ceiling_sentence(attribute: &str, maximum: usize) -> String {
    format!(
        "The value of the attribute {attribute} must have a length less than or equal to \
         {maximum} characters"
    )
}

/// The two registrations, each submitting `attributes` as the new account's user attributes.
fn registrations(attributes: &Value) -> Vec<(&'static str, Value)> {
    vec![
        (
            "AdminCreateUser",
            json!({
                "UserPoolId": POOL_ID,
                "Username": USERNAME,
                "UserAttributes": attributes,
            }),
        ),
        (
            "SignUp",
            json!({
                "ClientId": CLIENT_ID,
                "Username": USERNAME,
                "Password": "Passw0rd!2024",
                "UserAttributes": attributes,
            }),
        ),
    ]
}

#[tokio::test]
async fn a_submitted_attribute_value_past_the_ceiling_is_refused_per_attribute() {
    let router = router();

    // (case, the attributes submitted, the attribute the sentence must name, the rejected
    // value no response may carry)
    let past_by_one = "v".repeat(MAX_ATTRIBUTE_VALUE_CHARS + 1);
    let far_past = "w".repeat(MAX_ATTRIBUTE_VALUE_CHARS * 3);
    let rows: Vec<(&str, Value, &str, &str)> = vec![
        (
            "a custom attribute one character past the ceiling",
            json!([{ "Name": "custom:memo", "Value": past_by_one }]),
            "custom:memo",
            &past_by_one,
        ),
        (
            "a standard claim far past the ceiling, which names the model's maximum",
            json!([{ "Name": "email", "Value": far_past }]),
            "email",
            &far_past,
        ),
        (
            "the SECOND attribute of the submitted list",
            json!([
                { "Name": "email", "Value": "jane@example.com" },
                { "Name": "custom:memo", "Value": past_by_one },
            ]),
            "custom:memo",
            &past_by_one,
        ),
        (
            "a developer-only custom attribute",
            json!([{ "Name": "dev:custom:memo", "Value": past_by_one }]),
            "dev:custom:memo",
            &past_by_one,
        ),
    ];

    for (case, attributes, attribute, rejected) in rows {
        let expected = ceiling_sentence(attribute, MAX_ATTRIBUTE_VALUE_CHARS);
        for (operation, body) in registrations(&attributes) {
            let (status, payload) = call(&router, operation, &body).await;
            assert_eq!(
                (status, error_code(&payload)),
                (400, INVALID_PARAMETER_EXCEPTION),
                "case {case:?} on {operation}: expected a 400 {INVALID_PARAMETER_EXCEPTION}, \
                 got {status} with {payload}"
            );
            let message = error_message(&payload);
            assert_eq!(
                message, expected,
                "case {case:?} on {operation}: expected {expected:?}, got {message:?}"
            );
            let rendered = payload.to_string();
            assert!(
                !rendered.contains(rejected),
                "case {case:?} on {operation}: the refusal must carry the rejected value \
                 nowhere, got a response of {} bytes",
                rendered.len()
            );
        }
    }
}

#[tokio::test]
async fn a_value_within_the_ceiling_is_not_refused_for_it() {
    let router = router();

    // The boundary: a value AT the maximum, and an empty one, are values an attribute may
    // hold, so each request is answered by what it addresses — a pool this suite never
    // created — rather than by this sentence.
    let rows: Vec<(&str, Value)> = vec![
        (
            "a value of exactly the maximum",
            json!([{
                "Name": "custom:memo",
                "Value": "v".repeat(MAX_ATTRIBUTE_VALUE_CHARS),
            }]),
        ),
        (
            "a blank value, which removes an attribute rather than storing one",
            json!([{ "Name": "custom:memo", "Value": "" }]),
        ),
    ];
    for (case, attributes) in rows {
        for (operation, body) in registrations(&attributes) {
            let (_, payload) = call(&router, operation, &body).await;
            let message = error_message(&payload);
            assert!(
                !message.contains("must have a length less than or equal to"),
                "case {case:?} on {operation}: no ceiling refusal is owed here, got {payload}"
            );
        }
    }
}
