// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SUCCESS STATUS of `DeleteFunction` — the status this service's
//! answer to an accepted delete carries.
//!
//! The rule under test:
//!
//! > `DeleteFunction` reports its status through the `StatusCode` member its output carries
//! > `@httpResponseCode` on (`smithy_query(query="operation", operation="DeleteFunction")`),
//! > and a successful delete answers `204 No Content` with no member of its own: the function,
//! > or the one version a `Qualifier` named, is gone from this call on. The other deletes of
//! > this service answer the 204 their own `@http` traits state too.
//!
//! Recorded behaviour: corpus `simparity-wire-aws-v1`, where the successful `DeleteFunction`
//! of the fixtures `lambda-x2x-xlsx-layer-attach-mistakes-and-size-ceiling`,
//! `lambda-function-url-config-lifecycle`,
//! `update-event-invoke-config-event-age-range-edges` and
//! `update-event-invoke-config-retry-attempts-range-edges` each answer 204.
//!
//! The rows differ along what the rule generalises over: the documented `FunctionName` form
//! the request addresses the function by (the bare name, the full ARN, the partial
//! `account:function:name` form), WHAT is deleted (the whole function, with and without
//! versions and aliases of its own, and one published version on its own), and HOW the version
//! is named (the `Qualifier` parameter and a qualified `FunctionName`). Each row reads the
//! resource back afterwards, so a delete that answered the right status without removing
//! anything fails here. The control rows at the end drive the service's other four deletes.

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{call, create_function, router_on, Answer};

/// Where the function operations are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where `PublishLayerVersion` and `DeleteLayerVersion` are bound.
const LAYERS_URI: &str = "/2018-10-31/layers";

/// The status every delete of this service answers when it succeeds: the work is done and
/// there is nothing to report back.
const NO_CONTENT: u16 = 204;

/// The region the test harness's credential scope names, which is what the ARNs carry.
const REGION: &str = "us-east-1";

/// The account id every emulator ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// One row: how the function is addressed, and what the delete removes.
struct Row {
    case: &'static str,
    function: &'static str,
    /// How many versions are published before the delete, so the whole-function rows span a
    /// function that has versions and aliases of its own and one that has none.
    versions: usize,
    /// The alias created on the last published version, when the row makes one.
    alias: Option<&'static str>,
    /// How the request addresses the function, built from its name.
    reference: fn(&str) -> String,
    /// The `?Qualifier=` the delete carries, when the row deletes ONE version by parameter.
    qualifier: Option<&'static str>,
    /// Whether the row deletes one version by a QUALIFIED `FunctionName` instead.
    qualified_name: Option<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the whole function, addressed by its bare name",
            function: "del-status-bare",
            versions: 0,
            alias: None,
            reference: |name| name.to_string(),
            qualifier: None,
            qualified_name: None,
        },
        Row {
            case: "the whole function with versions and an alias, addressed by its full ARN",
            function: "del-status-arn",
            versions: 2,
            alias: Some("live"),
            reference: |name| format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{name}"),
            qualifier: None,
            qualified_name: None,
        },
        Row {
            case: "the whole function, addressed by the partial ARN form",
            function: "del-status-partial",
            versions: 1,
            alias: None,
            reference: |name| format!("{ACCOUNT}:function:{name}"),
            qualifier: None,
            qualified_name: None,
        },
        Row {
            case: "one published version, named by the Qualifier parameter",
            function: "del-status-version-query",
            versions: 1,
            alias: None,
            reference: |name| name.to_string(),
            qualifier: Some("1"),
            qualified_name: None,
        },
        Row {
            case: "one published version, named by a qualified FunctionName",
            function: "del-status-version-name",
            versions: 1,
            alias: None,
            reference: |name| name.to_string(),
            qualifier: None,
            qualified_name: Some("1"),
        },
    ]
}

/// Publish one version of `function` and report the label it was given.
async fn publish_version(router: &MultiServiceRouter, case: &str, function: &str) -> String {
    let answer = call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/versions"),
        &json!({}),
    )
    .await;
    assert_eq!(
        answer.status,
        201,
        "case {case:?}: PublishVersion must succeed, got {} {}",
        answer.status,
        answer.text()
    );
    answer.string("Version").unwrap_or_else(|| {
        panic!(
            "case {case:?}: PublishVersion must report a Version, got {}",
            answer.text()
        )
    })
}

/// `GetFunctionConfiguration` on one reference, optionally qualified.
async fn read_configuration(
    router: &MultiServiceRouter,
    reference: &str,
    qualifier: Option<&str>,
) -> Answer {
    let query = qualifier.map_or_else(String::new, |value| format!("?Qualifier={value}"));
    call(
        router,
        "GET",
        &format!("{FUNCTIONS_URI}/{reference}/configuration{query}"),
        &Value::Null,
    )
    .await
}

/// Assert `answer` is a successful delete: the 204 status, and a body carrying no member at
/// all — every member of this operation's output is bound to the status line (`StatusCode`
/// carries `@httpResponseCode`), so there is nothing for the body to report.
fn assert_deleted(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status,
        NO_CONTENT,
        "case {case:?}: DeleteFunction must answer {NO_CONTENT}, got {} {}",
        answer.status,
        answer.text()
    );
    let reported = answer.json();
    let members = reported.as_object().map_or(0, serde_json::Map::len);
    assert_eq!(
        members, 0,
        "case {case:?}: a successful delete reports no member of its own, got {reported}"
    );
}

/// RULE: a successful `DeleteFunction` answers 204 with no member of its own, whichever name
/// form it was addressed by and whether it removes the whole function or one of its versions.
#[tokio::test]
async fn a_successful_delete_function_answers_no_content() {
    for row in rows() {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let case = row.case;
        create_function(&router, row.function).await;

        let mut published = Vec::new();
        for _ in 0..row.versions {
            published.push(publish_version(&router, case, row.function).await);
        }
        if let Some(alias) = row.alias {
            let version = published
                .last()
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: an alias needs a published version"));
            let created = call(
                &router,
                "POST",
                &format!("{FUNCTIONS_URI}/{}/aliases", row.function),
                &json!({ "Name": alias, "FunctionVersion": version }),
            )
            .await;
            assert_eq!(
                created.status,
                201,
                "case {case:?}: CreateAlias must succeed, got {} {}",
                created.status,
                created.text()
            );
        }

        let reference = (row.reference)(row.function);
        let addressed = match row.qualified_name {
            Some(qualifier) => format!("{reference}:{qualifier}"),
            None => reference.clone(),
        };
        let query = row
            .qualifier
            .map_or_else(String::new, |value| format!("?Qualifier={value}"));
        let deleted = call(
            &router,
            "DELETE",
            &format!("{FUNCTIONS_URI}/{addressed}{query}"),
            &Value::Null,
        )
        .await;
        assert_deleted(case, &deleted);

        // What the delete removed, read back through the reader.
        let version = row.qualifier.or(row.qualified_name);
        if let Some(version) = version {
            let gone = read_configuration(&router, row.function, Some(version)).await;
            assert_eq!(
                gone.status,
                404,
                "case {case:?}: the deleted version must be gone, got {} {}",
                gone.status,
                gone.text()
            );
            let survives = read_configuration(&router, row.function, None).await;
            assert_eq!(
                survives.status,
                200,
                "case {case:?}: deleting one version must leave the function itself, got {} {}",
                survives.status,
                survives.text()
            );
            continue;
        }
        let gone = read_configuration(&router, row.function, None).await;
        assert_eq!(
            gone.status,
            404,
            "case {case:?}: the deleted function must be gone, got {} {}",
            gone.status,
            gone.text()
        );
        for version in &published {
            let version_gone = read_configuration(&router, row.function, Some(version)).await;
            assert_eq!(
                version_gone.status,
                404,
                "case {case:?}: version {version} must go with the function, got {} {}",
                version_gone.status,
                version_gone.text()
            );
        }
    }
}

/// RULE, over the service's OTHER deletes: each answers the 204 its own `@http` trait states,
/// so the status a delete of this service answers is the same whichever resource it removes.
#[tokio::test]
async fn the_services_other_deletes_answer_no_content_too() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "del-status-others";
    create_function(&router, function).await;
    let version = publish_version(&router, "the control rows", function).await;

    let created = call(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/aliases"),
        &json!({ "Name": "control", "FunctionVersion": version }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "setup: CreateAlias must succeed, got {} {}",
        created.status,
        created.text()
    );
    let url = call(
        &router,
        "POST",
        &format!("/2021-10-31/functions/{function}/url"),
        &json!({ "AuthType": "NONE" }),
    )
    .await;
    assert_eq!(
        url.status,
        201,
        "setup: CreateFunctionUrlConfig must succeed, got {} {}",
        url.status,
        url.text()
    );
    let reserved = call(
        &router,
        "PUT",
        &format!("/2017-10-31/functions/{function}/concurrency"),
        &json!({ "ReservedConcurrentExecutions": 1 }),
    )
    .await;
    assert_eq!(
        reserved.status,
        200,
        "setup: PutFunctionConcurrency must succeed, got {} {}",
        reserved.status,
        reserved.text()
    );
    let layer = call(
        &router,
        "POST",
        &format!("{LAYERS_URI}/del-status-layer/versions"),
        &json!({
            "Content": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode([0u8; 32]),
            },
        }),
    )
    .await;
    assert_eq!(
        layer.status,
        201,
        "setup: PublishLayerVersion must succeed, got {} {}",
        layer.status,
        layer.text()
    );

    let deletes: &[(&str, String)] = &[
        (
            "DeleteAlias",
            format!("{FUNCTIONS_URI}/{function}/aliases/control"),
        ),
        (
            "DeleteFunctionUrlConfig",
            format!("/2021-10-31/functions/{function}/url"),
        ),
        (
            "DeleteFunctionConcurrency",
            format!("/2017-10-31/functions/{function}/concurrency"),
        ),
        (
            "DeleteLayerVersion",
            format!("{LAYERS_URI}/del-status-layer/versions/1"),
        ),
    ];
    for (operation, uri) in deletes {
        let answer = call(&router, "DELETE", uri, &Value::Null).await;
        assert_eq!(
            answer.status,
            NO_CONTENT,
            "case {operation:?}: expected the modelled {NO_CONTENT}, got {} {}",
            answer.status,
            answer.text()
        );
    }

    // And the function itself, beside those deletes.
    let deleted = call(
        &router,
        "DELETE",
        &format!("{FUNCTIONS_URI}/{function}"),
        &Value::Null,
    )
    .await;
    assert_deleted("the function beside those deletes", &deleted);
}
