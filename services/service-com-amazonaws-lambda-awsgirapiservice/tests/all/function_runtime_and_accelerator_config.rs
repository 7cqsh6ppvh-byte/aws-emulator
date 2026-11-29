// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the two settings a function's configuration gained with the model
//! update — `FunctionConfiguration$RuntimeConfig` and `$AcceleratorConfig` — over real HTTP
//! requests through the router.
//!
//! The RULE under test: a configuration member the model declares on `CreateFunction` and on
//! `UpdateFunctionConfiguration` is STORED as the caller stated it and reported back by every
//! operation that reports a function's configuration — the create itself,
//! `GetFunctionConfiguration`, `GetFunction`, `PublishVersion` and the update — a function
//! that stated neither reports neither, and an update changes the members it states and leaves
//! the ones it omits where they were. The two members are
//! `FunctionRuntimeConfig` ("the customer-managed runtime configuration for your function.
//! Specifies the customer-managed runtime and the runtime alias that your function uses",
//! whose `RuntimeArn` and `RuntimeAlias` are both required) and `AcceleratorConfig` ("the
//! accelerator resource settings for a Lambda execution environment", whose required
//! `AcceleratorMemorySize` is an `intEnum`).
//!
//! The rows differ along what the rule generalises over: the accelerator memory sizes the
//! model's own `AcceleratorMemoryGB` admits (`smithy_query(query="shape",
//! shape="AcceleratorMemoryGB")`: 3, 6, 12, 16, 24 and 48 — tested on an entry each, including
//! both published bounds), the runtime alias and runtime ARN stated, and whether the function
//! states one setting, both, or neither.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, make_update_due, package_bytes, router_on,
    zip_file, Answer, ACCOUNT, REGION, ROLE,
};

/// Where the function operations are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A customer-managed runtime ARN satisfying `FunctionRuntimeArn`'s own pattern
/// (`^arn:[a-z-]+:lambda:[a-z0-9-]+:\d{12}:runtime/.+$`, `@length(min: 48, max: 2048)`).
fn runtime_arn(name: &str) -> String {
    format!("arn:aws:lambda:{REGION}:{ACCOUNT}:runtime/{name}")
}

/// `GetFunctionConfiguration` on a function reference, at `qualifier` when one is named.
async fn get_configuration(
    router: &smithy_server_runtime::MultiServiceRouter,
    reference: &str,
    qualifier: Option<&str>,
) -> Answer {
    let query = qualifier.map_or_else(String::new, |qualifier| format!("?Qualifier={qualifier}"));
    json_call(
        router,
        "GET",
        &format!("{FUNCTIONS_URI}/{reference}/configuration{query}"),
        &Value::Null,
    )
    .await
}

/// `GetFunction` on a function reference, whose `Configuration` carries the same shape.
async fn get_function(
    router: &smithy_server_runtime::MultiServiceRouter,
    reference: &str,
) -> Answer {
    json_call(
        router,
        "GET",
        &format!("{FUNCTIONS_URI}/{reference}"),
        &Value::Null,
    )
    .await
}

/// One row: the runtime and accelerator settings a function is created with, and the ones an
/// update then states.
struct Case {
    case: &'static str,
    function: &'static str,
    /// The `RuntimeConfig` the create states, and `None` for a function that states none.
    runtime: Option<(&'static str, &'static str)>,
    /// The `AcceleratorMemorySize` the create states, and `None` for a function that states no
    /// `AcceleratorConfig`.
    accelerator: Option<i64>,
    /// The `AcceleratorMemorySize` an update then states, and `None` for an update that states
    /// no `AcceleratorConfig` at all — which must leave the stored one where it was.
    updated_accelerator: Option<i64>,
}

/// The rows: the published bounds of `AcceleratorMemoryGB` (3 and 48) and entries between
/// them, a function that states a runtime configuration without an accelerator, one that
/// states an accelerator without a runtime configuration, and one that states neither.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "both settings, at the smallest accelerator the model admits",
            function: "runtime-config-floor",
            runtime: Some(("inference-runtime", "stable")),
            accelerator: Some(3),
            updated_accelerator: Some(6),
        },
        Case {
            case: "both settings, at the largest accelerator the model admits",
            function: "runtime-config-ceiling",
            runtime: Some(("vision-runtime", "canary_1")),
            accelerator: Some(48),
            updated_accelerator: Some(24),
        },
        Case {
            case: "an accelerator the issue did not name, kept by an update that omits it",
            function: "runtime-config-middle",
            runtime: Some(("ranking-runtime", "live")),
            accelerator: Some(16),
            updated_accelerator: None,
        },
        Case {
            case: "a runtime configuration without an accelerator",
            function: "runtime-config-only",
            runtime: Some(("batch-runtime", "stable")),
            accelerator: None,
            updated_accelerator: Some(12),
        },
        Case {
            case: "an accelerator without a runtime configuration",
            function: "accelerator-config-only",
            runtime: None,
            accelerator: Some(6),
            updated_accelerator: Some(3),
        },
        Case {
            case: "neither setting",
            function: "no-runtime-or-accelerator-config",
            runtime: None,
            accelerator: None,
            updated_accelerator: None,
        },
    ]
}

/// The `RuntimeConfig` a row expects to be reported, or `Value::Null`.
fn expected_runtime(case: &Case) -> Value {
    case.runtime.map_or(Value::Null, |(name, alias)| {
        json!({ "RuntimeArn": runtime_arn(name), "RuntimeAlias": alias })
    })
}

/// The `AcceleratorConfig` for `size`, or `Value::Null`.
fn expected_accelerator(size: Option<i64>) -> Value {
    size.map_or(Value::Null, |size| {
        json!({ "AcceleratorMemorySize": size })
    })
}

#[tokio::test]
async fn a_function_reports_the_runtime_and_accelerator_settings_it_was_created_with() {
    for case in cases() {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let mut body = json!({
            "FunctionName": case.function,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Publish": true,
            "Code": { "ZipFile": zip_file(&package_bytes(32)) },
        });
        if let Some((name, alias)) = case.runtime {
            body["RuntimeConfig"] =
                json!({ "RuntimeArn": runtime_arn(name), "RuntimeAlias": alias });
        }
        if let Some(size) = case.accelerator {
            body["AcceleratorConfig"] = json!({ "AcceleratorMemorySize": size });
        }

        let created = create_function(&router, &body).await;
        assert_eq!(
            (
                created.status,
                created.json()["RuntimeConfig"].clone(),
                created.json()["AcceleratorConfig"].clone(),
            ),
            (
                201,
                expected_runtime(&case),
                expected_accelerator(case.accelerator),
            ),
            "case {:?}: the create must report the settings it was given, got {} {}",
            case.case,
            created.status,
            String::from_utf8_lossy(&created.body)
        );
        make_activation_due(&engine);

        // Read back through every operation that reports a function's configuration: the
        // values are persisted, not echoed by the create alone.
        let configuration = get_configuration(&router, case.function, None).await;
        assert_eq!(
            (
                configuration.status,
                configuration.json()["RuntimeConfig"].clone(),
                configuration.json()["AcceleratorConfig"].clone(),
            ),
            (
                200,
                expected_runtime(&case),
                expected_accelerator(case.accelerator),
            ),
            "case {:?}: GetFunctionConfiguration must report what was stored, got {} {}",
            case.case,
            configuration.status,
            String::from_utf8_lossy(&configuration.body)
        );
        let function = get_function(&router, case.function).await;
        assert_eq!(
            (
                function.json()["Configuration"]["RuntimeConfig"].clone(),
                function.json()["Configuration"]["AcceleratorConfig"].clone(),
            ),
            (
                expected_runtime(&case),
                expected_accelerator(case.accelerator),
            ),
            "case {:?}: GetFunction must report what was stored, got {}",
            case.case,
            String::from_utf8_lossy(&function.body)
        );

        // The version the create published froze the same configuration, and a version
        // published now reports it too.
        let version = get_configuration(&router, case.function, Some("1")).await;
        assert_eq!(
            (
                version.json()["RuntimeConfig"].clone(),
                version.json()["AcceleratorConfig"].clone(),
            ),
            (
                expected_runtime(&case),
                expected_accelerator(case.accelerator),
            ),
            "case {:?}: the published version must carry the same settings, got {}",
            case.case,
            String::from_utf8_lossy(&version.body)
        );

        // An update states the members it changes and leaves the ones it omits alone.
        let mut update = json!({ "Description": "updated" });
        if let Some(size) = case.updated_accelerator {
            update["AcceleratorConfig"] = json!({ "AcceleratorMemorySize": size });
        }
        let updated = json_call(
            &router,
            "PUT",
            &format!("{FUNCTIONS_URI}/{}/configuration", case.function),
            &update,
        )
        .await;
        let expected_after_update =
            expected_accelerator(case.updated_accelerator.or(case.accelerator));
        assert_eq!(
            (
                updated.status,
                updated.json()["RuntimeConfig"].clone(),
                updated.json()["AcceleratorConfig"].clone(),
            ),
            (200, expected_runtime(&case), expected_after_update.clone()),
            "case {:?}: the update must report the settings in effect, got {} {}",
            case.case,
            updated.status,
            String::from_utf8_lossy(&updated.body)
        );
        make_update_due(&engine);
        let after = get_configuration(&router, case.function, None).await;
        assert_eq!(
            (
                after.json()["RuntimeConfig"].clone(),
                after.json()["AcceleratorConfig"].clone(),
            ),
            (expected_runtime(&case), expected_after_update),
            "case {:?}: the read after the update must report what was stored, got {}",
            case.case,
            String::from_utf8_lossy(&after.body)
        );

        // And a version published after the update freezes what the function now holds.
        let published = json_call(
            &router,
            "POST",
            &format!("{FUNCTIONS_URI}/{}/versions", case.function),
            &json!({}),
        )
        .await;
        assert_eq!(
            (
                published.status,
                published.json()["RuntimeConfig"].clone(),
                published.json()["AcceleratorConfig"].clone(),
            ),
            (
                201,
                expected_runtime(&case),
                expected_accelerator(case.updated_accelerator.or(case.accelerator)),
            ),
            "case {:?}: PublishVersion must freeze the settings in effect, got {} {}",
            case.case,
            published.status,
            String::from_utf8_lossy(&published.body)
        );
    }
}

/// Every value `AcceleratorMemoryGB` admits, from `smithy_query(query="shape",
/// shape="AcceleratorMemoryGB")`: 3, 6, 12, 16, 24 and 48 GB.
const ACCELERATOR_MEMORY_SIZES: [i64; 6] = [3, 6, 12, 16, 24, 48];

#[tokio::test]
async fn every_accelerator_memory_size_the_model_admits_is_stored_and_reported() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    for size in ACCELERATOR_MEMORY_SIZES {
        let name = format!("accelerator-{size}");
        let created = create_function(
            &router,
            &json!({
                "FunctionName": name,
                "Role": ROLE,
                "Runtime": "python3.12",
                "Handler": "index.handler",
                "AcceleratorConfig": { "AcceleratorMemorySize": size },
                "Code": { "ZipFile": zip_file(&package_bytes(32)) },
            }),
        )
        .await;
        assert_eq!(
            (created.status, created.json()["AcceleratorConfig"].clone()),
            (201, expected_accelerator(Some(size))),
            "case {size}: the create must report the accelerator it was given, got {} {}",
            created.status,
            String::from_utf8_lossy(&created.body)
        );
        make_activation_due(&engine);
        let read = get_configuration(&router, &name, None).await;
        assert_eq!(
            (read.status, read.json()["AcceleratorConfig"].clone()),
            (200, expected_accelerator(Some(size))),
            "case {size}: the read must report what was stored, got {} {}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
    }
}
