// SPDX-License-Identifier: CC0-1.0

//! The rule ACROSS this service's create operations: a conflict states the CLASS of the
//! collision and no identifier.
//!
//! RULE: a create refused because the identity it sent is already held is answered 409
//! `ConflictException` whose `Message` is its error class's own sentence — fixed text that
//! interpolates nothing of the refused request and nothing of the record it collided with, so
//! no ARN and no value of the colliding identity reaches the one field the error models.
//!
//! The service has two creates, and this suite spans BOTH of them in one table: the SLO
//! create, whose identity is the `Name` the caller chose, and the instrumentation
//! configuration create, whose identity is the service, environment, signal type and location
//! it names. Each answers the sentence of its own class, and neither carries an identifier —
//! which is what the sibling suites assert per operation ([`crate::refusal_prose`],
//! [`crate::slo_taken_identifier_sentence`], [`crate::refusal_wording`]) and what this one
//! asserts as the single rule both creates are held to.
//!
//! The rows differ along what the rule generalises over: which operation is refused, the form
//! of the identity that collides (the character classes the modelled
//! `ServiceLevelObjectiveName` pattern `^[0-9A-Za-z][-._0-9A-Za-z ]{0,126}[0-9A-Za-z]$`
//! admits, including the shortest name it admits; both modelled `InstrumentationType` values
//! and two programming languages), and the rest of the refused body, which the wording does
//! not depend on. The admitted side is driven on every row: a create whose identity DIFFERS
//! is served on the same store, so each refusal is about held state rather than the request.

use serde_json::{json, Value};

use crate::refusal_prose::{CONFLICT_SHAPE_DOC, OBJECTIVE_ALREADY_EXISTS};
use crate::refusal_wording::CONFIGURATION_CONFLICT;
use crate::slo_lifecycle::{call, name_path_segment, router, sli_config};

/// `POST /slo`, the SLO create's HTTP binding.
const SLO_URI: &str = "/slo";

/// `POST /create-instrumentation-configuration`, the instrumentation create's binding.
const CONFIGURATION_URI: &str = "/create-instrumentation-configuration";

/// The only `DynamicInstrumentationSignalType` the model declares
/// (`smithy_query(query="shape",shape="DynamicInstrumentationSignalType")` -> `["SNAPSHOT"]`).
const SNAPSHOT: &str = "SNAPSHOT";

/// The two `InstrumentationType` values the model declares
/// (`smithy_query(query="shape",shape="InstrumentationType")` -> `["BREAKPOINT", "PROBE"]`).
const BREAKPOINT: &str = "BREAKPOINT";
const PROBE: &str = "PROBE";

/// One refused create: the body that is admitted first, the body that collides with it, a body
/// whose identity differs (which must still be served), the sentence the refusal must read,
/// and the identity values none of them may carry.
struct Row {
    label: &'static str,
    uri: &'static str,
    stored: Value,
    duplicate: Value,
    free: Value,
    sentence: &'static str,
    /// Values of the colliding identity, and of the refused body, that the sentence may not
    /// interpolate.
    withheld: Vec<&'static str>,
    /// The `GET` the stored record is read back through, where the operation has one.
    read_back: Option<String>,
}

/// A `CodeLocation` in `language`, carrying the members that language requires of a location
/// being recorded: a `ClassName` for Java and a `CodeUnit` for Python.
fn code_location(language: &str, class_name: &str, code_unit: &str, file_path: &str) -> Value {
    json!({
        "Language": language,
        "ClassName": class_name,
        "CodeUnit": code_unit,
        "FilePath": file_path
    })
}

/// One `CreateInstrumentationConfiguration` body at the identity `(instrumentation_type,
/// service, environment, SNAPSHOT, location)`, satisfying every `@required` member the
/// operation declares.
fn configuration(
    instrumentation_type: &str,
    service: &str,
    environment: &str,
    location: Value,
    max_hits: u32,
) -> Value {
    json!({
        "InstrumentationType": instrumentation_type,
        "Service": service,
        "Environment": environment,
        "SignalType": SNAPSHOT,
        "Location": { "CodeLocation": location },
        "CaptureConfiguration": { "CodeCapture": { "CaptureLimits": { "MaxHits": max_hits } } }
    })
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "an SLO name repeated verbatim",
            uri: SLO_URI,
            stored: json!({ "Name": "held-objective",
                            "Description": "the stored one",
                            "SliConfig": sli_config("checkout", "GET /cart", 100.0) }),
            duplicate: json!({ "Name": "held-objective",
                               "SliConfig": sli_config("checkout", "GET /cart", 100.0) }),
            free: json!({ "Name": "another-objective",
                          "SliConfig": sli_config("checkout", "GET /cart", 100.0) }),
            sentence: OBJECTIVE_ALREADY_EXISTS,
            withheld: vec!["held-objective", "the stored one"],
            read_back: Some(format!("/slo/{}", name_path_segment("held-objective"))),
        },
        Row {
            label: "an SLO name carrying a space, refused with another body",
            uri: SLO_URI,
            stored: json!({ "Name": "held objective spaced",
                            "SliConfig": sli_config("orders", "POST /orders", 9.0) }),
            duplicate: json!({ "Name": "held objective spaced",
                               "Description": "a different description",
                               "SliConfig": sli_config("carts", "GET /c", 42.0),
                               "Goal": { "AttainmentGoal": 95.0 },
                               "Tags": [{ "Key": "team", "Value": "carts" }] }),
            free: json!({ "Name": "free objective spaced",
                          "SliConfig": sli_config("carts", "GET /c", 42.0) }),
            sentence: OBJECTIVE_ALREADY_EXISTS,
            withheld: vec!["held objective spaced", "a different description", "team"],
            read_back: Some(format!(
                "/slo/{}",
                name_path_segment("held objective spaced")
            )),
        },
        Row {
            label: "the shortest SLO name the pattern admits",
            uri: SLO_URI,
            stored: json!({ "Name": "7z",
                            "SliConfig": sli_config("payments", "GET /pay", 1.0) }),
            duplicate: json!({ "Name": "7z",
                               "RequestBasedSliConfig": {
                                   "RequestBasedSliMetricConfig": {
                                       "KeyAttributes": { "Type": "Service",
                                                          "Name": "payments",
                                                          "Environment": "prod" }
                                   }
                               } }),
            free: json!({ "Name": "8z",
                          "SliConfig": sli_config("payments", "GET /pay", 1.0) }),
            sentence: OBJECTIVE_ALREADY_EXISTS,
            withheld: vec!["7z"],
            read_back: Some(format!("/slo/{}", name_path_segment("7z"))),
        },
        Row {
            label: "a breakpoint configuration at a held identity",
            uri: CONFIGURATION_URI,
            stored: configuration(
                BREAKPOINT,
                "payment-service",
                "eks:cluster-prod/namespace",
                code_location(
                    "Java",
                    "com.example.CartService",
                    "checkout-service.jar",
                    "src/main/java/com/example/CartService.java",
                ),
                3,
            ),
            // The same four identity dimensions, a different capture limit: the uniqueness
            // rule is on the identity alone, so this collides.
            duplicate: configuration(
                BREAKPOINT,
                "payment-service",
                "eks:cluster-prod/namespace",
                code_location(
                    "Java",
                    "com.example.CartService",
                    "checkout-service.jar",
                    "src/main/java/com/example/CartService.java",
                ),
                7,
            ),
            free: configuration(
                BREAKPOINT,
                "payment-service",
                "eks:cluster-prod/namespace",
                code_location(
                    "Java",
                    "com.example.OrderService",
                    "checkout-service.jar",
                    "src/main/java/com/example/OrderService.java",
                ),
                3,
            ),
            sentence: CONFIGURATION_CONFLICT,
            withheld: vec![
                "payment-service",
                "eks:cluster-prod/namespace",
                "Java",
                "com.example.CartService",
                "src/main/java/com/example/CartService.java",
                SNAPSHOT,
                BREAKPOINT,
            ],
            read_back: None,
        },
        Row {
            label: "a probe configuration at a held identity in another environment",
            uri: CONFIGURATION_URI,
            stored: configuration(
                PROBE,
                "checkout-service",
                "ec2:production",
                code_location("Python", "CheckoutView", "checkout.py", "app/checkout.py"),
                1,
            ),
            duplicate: configuration(
                PROBE,
                "checkout-service",
                "ec2:production",
                code_location("Python", "CheckoutView", "checkout.py", "app/checkout.py"),
                9,
            ),
            // Another LOCATION in the same scope is another identity, so it is served: the
            // uniqueness rule is on the four dimensions the create's own doc names, and the
            // instrumentation type is not one of them.
            free: configuration(
                PROBE,
                "checkout-service",
                "ec2:production",
                code_location("Python", "CartView", "cart.py", "app/cart.py"),
                1,
            ),
            sentence: CONFIGURATION_CONFLICT,
            withheld: vec![
                "checkout-service",
                "ec2:production",
                "Python",
                "CheckoutView",
                "app/checkout.py",
                SNAPSHOT,
                PROBE,
            ],
            read_back: None,
        },
    ]
}

/// Every ARN anywhere in `value`, however deeply nested: what a refusal of a create that
/// collided with the record this value describes must NOT carry.
fn arns_in(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::String(text) if text.starts_with("arn:") => found.push(text.clone()),
        Value::Array(items) => {
            for item in items {
                arns_in(item, found);
            }
        }
        Value::Object(members) => {
            for member in members.values() {
                arns_in(member, found);
            }
        }
        _ => {}
    }
}

/// RULE: both creates refuse a held identity with their own class's sentence, and neither
/// sentence carries an identifier — no ARN, and no value of the identity that collided.
#[tokio::test]
async fn every_create_conflict_states_its_class_and_no_identifier() {
    for row in rows() {
        let router = router();

        let (status, created) = call(&router, "POST", row.uri, Some(row.stored.clone())).await;
        assert_eq!(
            status, 200,
            "case {}: expected the first create to be admitted, got {status} with {created}",
            row.label
        );
        let mut stored_arns = Vec::new();
        arns_in(&created, &mut stored_arns);
        assert!(
            !stored_arns.is_empty(),
            "case {}: expected the admitted create to answer an ARN, got {created}",
            row.label
        );

        let (status, answer) = call(&router, "POST", row.uri, Some(row.duplicate.clone())).await;
        assert_eq!(
            status, 409,
            "case {}: expected HTTP 409 for a held identity, got {status} with {answer}",
            row.label
        );
        assert_eq!(
            answer["__type"].as_str(),
            Some("ConflictException"),
            "case {}: expected a ConflictException, got {answer}",
            row.label
        );

        let message = answer["Message"].as_str().unwrap_or_default();
        assert_eq!(
            message, row.sentence,
            "case {}: expected {:?}, got {message:?}",
            row.label, row.sentence
        );
        // The sentence is the refusal's own wording, not the documentation of the error shape.
        assert_ne!(
            message, CONFLICT_SHAPE_DOC,
            "case {}: expected this error class's sentence, not the shape's documentation, got \
             {message:?}",
            row.label
        );
        // No ARN at all, and in particular not one of the record the create collided with.
        assert!(
            !message.contains("arn:"),
            "case {}: expected a sentence naming no ARN, got {message:?}",
            row.label
        );
        for arn in &stored_arns {
            assert!(
                !message.contains(arn.as_str()),
                "case {}: expected a sentence carrying nothing of the held record, not its ARN \
                 {arn:?}, got {message:?}",
                row.label
            );
        }
        // And no value of the identity that collided, nor of the rest of the refused body.
        for withheld in &row.withheld {
            assert!(
                !message.contains(withheld),
                "case {}: expected a sentence carrying no {withheld:?}, got {message:?}",
                row.label
            );
        }

        // The refused create wrote nothing: where the operation has a read, the record is
        // still the one the admitted create answered.
        if let Some(uri) = row.read_back.as_deref() {
            let (status, fetched) = call(&router, "GET", uri, None).await;
            assert_eq!(
                status, 200,
                "case {}: expected the held record to still be readable, got {status} with \
                 {fetched}",
                row.label
            );
            assert_eq!(
                fetched["Slo"], created["Slo"],
                "case {}: expected a refused create to leave the record untouched, got {:?}",
                row.label, fetched["Slo"]
            );
        }

        // The admitted side, on the same store: a create whose identity DIFFERS is served, so
        // the refusal above is about the held identity and not about the request.
        let (status, admitted) = call(&router, "POST", row.uri, Some(row.free.clone())).await;
        assert_eq!(
            status, 200,
            "case {}: expected a free identity to be created, got {status} with {admitted}",
            row.label
        );
    }
}
