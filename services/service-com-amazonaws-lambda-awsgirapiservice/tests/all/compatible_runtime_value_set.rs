// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the runtime identifiers a LAYER LISTING's compatibility filter
//! admits, and for what it refuses one outside that set with.
//!
//! RULE: `CompatibleRuntime` narrows a layer listing to the layers (or layer versions) that
//! declare compatibility with the runtime identifier it names, and the identifiers it admits
//! are the ones this service accepts for a layer's compatibility — every runtime the model's
//! `Runtime` enum publishes PLUS the retired identifiers and the Greengrass runtime ARNs that
//! enum does not carry. A value outside that set is refused HTTP 400 with the one clause AWS
//! words for an enumerated member — the value as submitted, the member name, and the WHOLE
//! admitted set — while every value inside it is taken, answering the layers that declare it
//! and an empty page for one no held layer declares.
//!
//! The rows differ along what the rule generalises over: which of the two operations binds
//! the member (`ListLayers` and `ListLayerVersions`, whose `CompatibleRuntime` both target
//! `Runtime`), the way a value can fall outside the set (the wrong case of a published
//! runtime, the wrong case of one admitted beyond the model, a family with no version, a
//! near miss of a retired identifier, a near miss of a Greengrass runtime ARN, and the empty
//! value), and — on the accepting side — which KIND of admitted identifier is driven: a
//! published runtime, a retired one, an internal one and a Greengrass runtime ARN, each of
//! the 63 in turn.
//!
//! Every suite drives real HTTP requests through the router, so what is asserted is the wire
//! behaviour: the status, the message, and the entries each filter reports. The harness
//! (`Answer`, `json_call`, `router_on`) is the one `function_lifecycle.rs` publishes.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{json_call, router_on, zip_file, Answer};

/// The status every refusal in this suite carries (`InvalidParameterValueException` and the
/// framework's own constraint refusal are both HTTP 400 on this service).
const REFUSAL_STATUS: u16 = 400;

/// Every runtime identifier the compatibility filter admits, in the order the refusal lists
/// them.
///
/// Source: the answer the corpus unit
/// `lambda-lls-list-filter-and-paging-parameter-mistakes` carries for a `CompatibleRuntime`
/// outside the set, at `ListLayers` (step task#1) and at `ListLayerVersions` (step task#5).
/// It holds every value of the model's `Runtime` enum (`smithy_query(query="shape",
/// shape="Runtime")`) plus the retired identifiers `ruby2.6`, `python2.7-greengrass`,
/// `go1.9`, `nodejs8.x`, `nodejs8.9` and `python3.4`, the internal `nasa` and `byol`, and one
/// Greengrass runtime ARN per partition.
const ADMITTED: [&str; 63] = [
    "ruby2.6",
    "dotnetcore1.0",
    "python3.7",
    "nodejs8.10",
    "nasa",
    "ruby2.7",
    "python2.7-greengrass",
    "dotnetcore2.0",
    "python3.8",
    "java21",
    "java8.al2023",
    "dotnet6",
    "dotnetcore2.1",
    "python3.9",
    "java11",
    "nodejs6.10",
    "provided",
    "dotnetcore3.1",
    "dotnet8",
    "arn:aws-cn:greengrass:::runtime/function/executable",
    "java25",
    "java17",
    "nodejs",
    "nodejs4.3",
    "java8.al2",
    "java17.al2023",
    "arn:aws-us-gov:greengrass:::runtime/function/executable",
    "custom",
    "go1.x",
    "dotnet10",
    "nodejs20.x",
    "go1.9",
    "byol",
    "nodejs10.x",
    "provided.al2023",
    "nodejs22.x",
    "java11.al2023",
    "python3.10",
    "java8",
    "nodejs12.x",
    "python3.11",
    "nodejs24.x",
    "nodejs8.x",
    "python3.12",
    "nodejs14.x",
    "nodejs8.9",
    "nodejs26.x",
    "python3.13",
    "python3.14",
    "nodejs16.x",
    "python3.15",
    "provided.al2",
    "ruby4.0",
    "nodejs4.3-edge",
    "nodejs18.x",
    "arn:aws:greengrass:::runtime/function/executable",
    "ruby3.2",
    "python3.4",
    "ruby3.3",
    "ruby3.4",
    "ruby2.5",
    "python3.6",
    "python2.7",
];

/// The layer every suite publishes, declaring one runtime it is compatible with.
const HELD: &str = "compatible-runtime-layer";

/// The runtime that layer declares, one the model publishes.
const DECLARED: &str = "python3.12";

/// A second layer, declaring another published runtime, so a filter that reported both would
/// fail the assertions below rather than pass for free.
const OTHER: &str = "compatible-runtime-other-layer";

/// The runtime the second layer declares.
const OTHER_DECLARED: &str = "nodejs20.x";

/// Layer archive bytes; only their length and digest reach the API.
fn archive_bytes(length: usize) -> Vec<u8> {
    (0..length)
        .map(|index| u8::try_from(index % 251).unwrap_or(0))
        .collect()
}

/// The body of an answer, for a failing assertion to report.
fn text(answer: &Answer) -> String {
    String::from_utf8_lossy(&answer.body).to_string()
}

/// The `message` of a wire error, under either casing the two envelopes use.
fn message(answer: &Answer) -> String {
    answer
        .string("message")
        .or_else(|| answer.string("Message"))
        .unwrap_or_default()
}

/// Publish one version of `name`, declaring `runtime` as a runtime it is compatible with.
async fn publish(router: &MultiServiceRouter, name: &str, runtime: &str) {
    let body = json!({
        "Content": { "ZipFile": zip_file(&archive_bytes(48)) },
        "CompatibleRuntimes": [runtime],
    });
    let answer = json_call(
        router,
        "POST",
        &format!("/2018-10-31/layers/{name}/versions"),
        &body,
    )
    .await;
    assert_eq!(
        answer.status,
        201,
        "publishing {name:?} for {runtime:?}: expected 201, got {} {}",
        answer.status,
        text(&answer)
    );
}

/// An emulator holding the two layers above, each with one published version.
async fn emulator_holding_two_layers() -> MultiServiceRouter {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    publish(&router, HELD, DECLARED).await;
    publish(&router, OTHER, OTHER_DECLARED).await;
    router
}

/// The two operations that bind the member, each with the URI it is reached at
/// (`smithy_query(query="operation", operation="ListLayers,ListLayerVersions")`).
fn listings() -> [(&'static str, String); 2] {
    [
        ("ListLayers", "/2018-10-31/layers".to_string()),
        (
            "ListLayerVersions",
            format!("/2018-10-31/layers/{HELD}/versions"),
        ),
    ]
}

/// The clause a value outside the admitted set is refused with: the envelope AWS words one
/// broken constraint in, the value as submitted, the member name, and the whole admitted set.
fn expected_refusal(value: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at 'compatibleRuntime' failed to \
         satisfy constraint: Member must satisfy enum value set: [{}]",
        ADMITTED.join(", ")
    )
}

/// RULE: a compatibility filter naming an identifier outside the admitted set is refused
/// HTTP 400, stating the value, the member and the whole set this service admits — at both
/// operations that bind the member, and however the value falls outside the set.
#[tokio::test]
async fn a_filter_outside_the_admitted_set_is_refused_with_the_whole_set() {
    let router = emulator_holding_two_layers().await;

    // (what makes the value one the set does not hold, the value itself)
    let outside: [(&str, &str); 7] = [
        ("the wrong case of a published runtime", "Nodejs20.x"),
        ("the upper case of a published runtime", "NODEJS20.X"),
        ("the wrong case of a retired identifier", "RUBY2.6"),
        ("a runtime family with no version", "python"),
        ("a near miss of a retired identifier", "nodejs8"),
        (
            "a near miss of a Greengrass runtime ARN",
            "arn:aws:greengrass:::runtime/function/executables",
        ),
        ("the empty value", ""),
    ];

    for (operation, uri) in &listings() {
        for (why, value) in outside {
            let case = format!("{operation} filtered by {value:?} ({why})");
            let answer = json_call(
                &router,
                "GET",
                &format!("{uri}?CompatibleRuntime={value}"),
                &Value::Null,
            )
            .await;
            assert_eq!(
                answer.status,
                REFUSAL_STATUS,
                "case {case:?}: expected {REFUSAL_STATUS}, got {} {}",
                answer.status,
                text(&answer)
            );
            let worded = message(&answer);
            assert_eq!(
                worded,
                expected_refusal(value),
                "case {case:?}: expected the clause over the admitted set, got {worded:?}"
            );
        }
    }
}

/// RULE (the other half): every identifier the set admits is one both listings TAKE — the
/// set a refusal advertises is the set the member accepts — whether it is a runtime the model
/// publishes, a retired or internal identifier, or a Greengrass runtime ARN.
#[tokio::test]
async fn every_admitted_identifier_is_taken_by_both_listings() {
    let router = emulator_holding_two_layers().await;

    for (operation, uri) in &listings() {
        for admitted in ADMITTED {
            let case = format!("{operation} filtered by {admitted:?}");
            let answer = json_call(
                &router,
                "GET",
                &format!("{uri}?CompatibleRuntime={admitted}"),
                &Value::Null,
            )
            .await;
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: an admitted identifier must be taken, got {} {}",
                answer.status,
                text(&answer)
            );
        }
    }
}

/// RULE (what the filter DOES with an admitted value): the listing reports the layers whose
/// newest held version declares the identifier, and an EMPTY page — not a refusal — for an
/// identifier no held layer declares, including the ones admitted beyond the model's enum.
#[tokio::test]
async fn an_admitted_filter_reports_the_layers_that_declare_it() {
    let router = emulator_holding_two_layers().await;

    // (the filter, the layers it must report)
    let expectations: [(&str, Vec<&str>); 5] = [
        (DECLARED, vec![HELD]),
        (OTHER_DECLARED, vec![OTHER]),
        // Admitted beyond the model's enum, declared by no held layer.
        ("nodejs8.x", Vec::new()),
        ("python3.4", Vec::new()),
        ("arn:aws:greengrass:::runtime/function/executable", Vec::new()),
    ];

    for (filter, expected) in expectations {
        let case = format!("ListLayers filtered by {filter:?}");
        let answer = json_call(
            &router,
            "GET",
            &format!("/2018-10-31/layers?CompatibleRuntime={filter}"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: expected 200, got {} {}",
            answer.status,
            text(&answer)
        );
        let reported: Vec<String> = answer
            .json()
            .get("Layers")
            .and_then(Value::as_array)
            .map(|layers| {
                layers
                    .iter()
                    .filter_map(|layer| layer.get("LayerName").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            reported,
            expected
                .iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<String>>(),
            "case {case:?}: expected exactly the layers declaring it, got {reported:?}"
        );

        // The per-layer listing narrows the same way, over the versions of the one layer.
        let case = format!("ListLayerVersions on {HELD:?} filtered by {filter:?}");
        let answer = json_call(
            &router,
            "GET",
            &format!("/2018-10-31/layers/{HELD}/versions?CompatibleRuntime={filter}"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: expected 200, got {} {}",
            answer.status,
            text(&answer)
        );
        let versions = answer
            .json()
            .get("LayerVersions")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or_default();
        let expected_versions = usize::from(filter == DECLARED);
        assert_eq!(
            versions,
            expected_versions,
            "case {case:?}: expected {expected_versions} version(s), got {versions} {}",
            text(&answer)
        );
    }
}
