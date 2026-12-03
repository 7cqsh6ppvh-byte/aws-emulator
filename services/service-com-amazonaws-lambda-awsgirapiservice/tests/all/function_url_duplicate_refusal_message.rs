// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the WORDING a duplicate `CreateFunctionUrlConfig` is refused with.
//!
//! The rule under test: a qualifier has at most one function URL, so a second
//! `CreateFunctionUrlConfig` on a qualifier that already has one is refused with the modelled
//! `ResourceConflictException` (HTTP 409) stating what the create was for — the ARN of the
//! configuration it was asked on, in the bracketed `[functionArn = …]` form — and then the
//! reason it was refused, that ARN being the sentence's only variable part; and a create that
//! resolves NO function is refused with the modelled `ResourceNotFoundException` (HTTP 404)
//! stating that the function does not exist and nothing of the request, which is the sentence
//! this API date's function-URL family carries.
//!
//! The rows differ along what the rule generalises over: the qualifier the existing URL sits on
//! (the unpublished version and an alias — the two a function URL's `Qualifier` pattern
//! admits), the documented `FunctionName` form the second request addresses the function by,
//! and whether the second create describes the same configuration or another — none of which
//! changes the sentence beyond the ARN it names.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, function_arn, json_call, package_bytes, router_on, zip_file, Answer, ACCOUNT,
    ROLE,
};

/// The modelled refusal a second create answers with, and the status the model binds it to
/// (`smithy_query(query="operation", operation="CreateFunctionUrlConfig")`:
/// `ResourceConflictException`, `@httpError(409)`).
const CONFLICT_CODE: &str = "ResourceConflictException";
const CONFLICT_STATUS: u16 = 409;

/// The fixed text of that refusal, either side of the one ARN it names.
const CONFLICT_PREFIX: &str = "Failed to create function url config for [functionArn = ";
const CONFLICT_SUFFIX: &str =
    "]. Error message:  FunctionUrlConfig exists for this Lambda function";

/// The modelled refusal a create that resolves no function answers with, the status the model
/// binds it to (`ResourceNotFoundException`, `@httpError(404)`), and its WHOLE sentence.
const NOT_FOUND_CODE: &str = "ResourceNotFoundException";
const NOT_FOUND_STATUS: u16 = 404;
const ABSENT_FUNCTION_MESSAGE: &str = "Function does not exist";

/// The `message` of a wire error, under either casing the JSON envelope uses.
fn message(answer: &Answer) -> String {
    answer
        .string("message")
        .or_else(|| answer.string("Message"))
        .unwrap_or_else(|| String::from_utf8_lossy(&answer.body).to_string())
}

/// `CreateFunctionUrlConfig` on the function `reference` names, at `qualifier` when one is
/// named.
async fn create_url_config(
    router: &MultiServiceRouter,
    reference: &str,
    qualifier: Option<&str>,
    body: &Value,
) -> Answer {
    let query = qualifier.map_or_else(String::new, |value| format!("?Qualifier={value}"));
    json_call(
        router,
        "POST",
        &format!("/2021-10-31/functions/{reference}/url{query}"),
        body,
    )
    .await
}

/// A function to attach a URL to, publishing version 1 when asked.
async fn given_function(router: &MultiServiceRouter, name: &str, publish: bool) {
    let answer = create_function(
        router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Publish": publish,
            "Code": { "ZipFile": zip_file(&package_bytes(64)) },
        }),
    )
    .await;
    assert_eq!(
        answer.status,
        201,
        "CreateFunction {name:?} must succeed, got {} {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
}

/// One row: the case, the function, the qualifier the URL sits on, the form the second create
/// addresses the function by, and the body that second create carries.
struct Row {
    case: &'static str,
    function: &'static str,
    publish: bool,
    qualifier: Option<&'static str>,
    second_reference: fn(&str) -> String,
    second_body: Value,
}

/// The ARN of the configuration a create was asked on: the function's own for the unpublished
/// version, and the `:<qualifier>`-suffixed one for any other — the form
/// `smithy_query(query="shape", shape="NameSpacedFunctionArn")` admits.
fn configuration_arn(name: &str, qualifier: Option<&str>) -> String {
    match qualifier {
        None => function_arn(name),
        Some(qualifier) => format!("{}:{qualifier}", function_arn(name)),
    }
}

#[tokio::test]
async fn a_second_create_states_the_configuration_it_was_asked_on() {
    let rows: Vec<Row> = vec![
        Row {
            case: "the unpublished configuration, addressed by name",
            function: "url-conflict-name",
            publish: false,
            qualifier: None,
            second_reference: str::to_string,
            second_body: json!({ "AuthType": "NONE" }),
        },
        Row {
            case: "the unpublished configuration, addressed by the function's ARN",
            function: "url-conflict-arn",
            publish: false,
            qualifier: None,
            second_reference: function_arn,
            second_body: json!({ "AuthType": "NONE" }),
        },
        Row {
            case: "a second create describing a different configuration",
            function: "url-conflict-other-config",
            publish: false,
            qualifier: None,
            second_reference: str::to_string,
            second_body: json!({ "AuthType": "AWS_IAM", "InvokeMode": "RESPONSE_STREAM" }),
        },
        Row {
            case: "an alias",
            function: "url-conflict-alias",
            publish: true,
            qualifier: Some("live"),
            second_reference: str::to_string,
            second_body: json!({ "AuthType": "NONE" }),
        },
    ];

    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    for row in &rows {
        let case = row.case;
        given_function(&router, row.function, row.publish).await;
        // The `Qualifier` a function URL may be created on is an ALIAS (its pattern admits no
        // version number), so a row that names one has the function carry an alias of that
        // name pointing at the version it published.
        if let Some(alias) = row.qualifier {
            let created = json_call(
                &router,
                "POST",
                &format!("/2015-03-31/functions/{}/aliases", row.function),
                &json!({ "Name": alias, "FunctionVersion": "1" }),
            )
            .await;
            assert_eq!(
                created.status,
                201,
                "case {case:?}: the alias must be created, got {} {}",
                created.status,
                String::from_utf8_lossy(&created.body)
            );
        }
        let first = create_url_config(
            &router,
            row.function,
            row.qualifier,
            &json!({ "AuthType": "NONE" }),
        )
        .await;
        assert_eq!(
            first.status,
            201,
            "case {case:?}: the first create must succeed, got {} {}",
            first.status,
            String::from_utf8_lossy(&first.body)
        );

        let reference = (row.second_reference)(row.function);
        let second =
            create_url_config(&router, &reference, row.qualifier, &row.second_body).await;
        let expected = format!(
            "{CONFLICT_PREFIX}{}{CONFLICT_SUFFIX}",
            configuration_arn(row.function, row.qualifier)
        );
        let answered = (second.status, second.error_code(), message(&second));
        assert!(
            answered.0 == CONFLICT_STATUS
                && answered.1.ends_with(CONFLICT_CODE)
                && answered.2 == expected,
            "case {case:?}: expected {CONFLICT_STATUS} {CONFLICT_CODE} {expected:?}, got {:?} \
             {:?} {:?}",
            answered.0,
            answered.1,
            answered.2
        );
    }
}

/// A create this operation cannot resolve a function for states that the function is not
/// there and NOTHING of the request — not the name the caller sent and not the ARN it resolved
/// to — which is the sentence the function-URL family of this API date carries.
#[tokio::test]
async fn a_create_naming_no_function_states_that_it_does_not_exist() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    given_function(&router, "url-absent-reference", true).await;

    // The rows differ along WHICH identifier resolved to nothing: a name no function was
    // created under, each documented form of such a name, and a qualifier a held function
    // does not carry.
    let rows: Vec<(&str, String)> = vec![
        ("a name no function was created under", "absent".to_string()),
        (
            "the full ARN of such a function",
            function_arn("absent-by-arn"),
        ),
        (
            "the partial ARN of such a function",
            format!("{ACCOUNT}:function:absent-partial"),
        ),
        (
            "an alias a held function does not carry",
            "url-absent-reference:live".to_string(),
        ),
    ];
    for (case, reference) in &rows {
        let refused = create_url_config(&router, reference, None, &json!({ "AuthType": "NONE" }))
            .await;
        let answered = (refused.status, refused.error_code(), message(&refused));
        assert!(
            answered.0 == NOT_FOUND_STATUS
                && answered.1.ends_with(NOT_FOUND_CODE)
                && answered.2 == ABSENT_FUNCTION_MESSAGE,
            "case {case:?}: expected {NOT_FOUND_STATUS} {NOT_FOUND_CODE} \
             {ABSENT_FUNCTION_MESSAGE:?}, got {:?} {:?} {:?}",
            answered.0,
            answered.1,
            answered.2
        );
    }
}
