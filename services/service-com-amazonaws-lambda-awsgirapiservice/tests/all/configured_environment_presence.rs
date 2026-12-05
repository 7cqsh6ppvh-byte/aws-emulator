// SPDX-License-Identifier: CC0-1.0

//! The `Environment` a PUBLISHED VERSION carries: the environment the function was
//! configured with when the version was published, read back through the version's own
//! projections, end to end over HTTP.
//!
//! RULE: a published version freezes the configuration it was published from, and that
//! configuration reports the environment a call CONFIGURED — its `Variables` being the map
//! the function holds, empty where the configuring call named no variable — while a function
//! no call ever configured an environment for carries no `Environment` member at all. Neither
//! `Environment` nor its `Variables` map is modelled with a default
//! (`smithy_query(query="shape",shape="Environment")`,
//! `smithy_query(query="shape",shape="EnvironmentResponse")`), so an environment configured
//! with no variable is reported as a present structure with an empty map rather than erased:
//! a client reading a version back to decide what to write can tell it from no environment.
//!
//! The rows differ along what the rule generalises over: how the configuring call states the
//! structure (not at all, carrying no member, carrying an empty map, carrying one variable,
//! carrying several) and which projection of the version answers it (`PublishVersion`'s own
//! answer, `GetFunctionConfiguration` and `GetFunction` at that qualifier). A second case
//! changes the unpublished configuration after the publish, because a version carries the
//! environment it froze and not the one `$LATEST` holds now.
//!
//! The clock-driven `Pending` -> `Active` and `InProgress` -> `Successful` moves are brought
//! forward by moving the stored due instants into the past, so nothing here sleeps.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_update_due, package_bytes, router_on, zip_file, Answer, ROLE,
};

/// Where `CreateFunction` is bound, and the per-function operations under it.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The member under test, and the map its structure carries.
const ENVIRONMENT: &str = "Environment";
const VARIABLES: &str = "Variables";

/// The body of an answer as text, for an assertion that has to show what came back.
fn text(answer: &Answer) -> String {
    String::from_utf8_lossy(&answer.body).to_string()
}

/// `CreateFunction` for a function of `name`, stating `environment` as its `Environment`
/// where the row states one at all.
async fn create_with(
    router: &MultiServiceRouter,
    name: &str,
    environment: Option<&Value>,
) -> Answer {
    let mut body = json!({
        "FunctionName": name,
        "Role": ROLE,
        "Runtime": "python3.12",
        "Handler": "index.handler",
        "Code": { "ZipFile": zip_file(&package_bytes(64)) },
    });
    if let Some(environment) = environment {
        body[ENVIRONMENT] = environment.clone();
    }
    create_function(router, &body).await
}

/// `PublishVersion` (`POST /2015-03-31/functions/{FunctionName}/versions`): the version this
/// publish minted, beside the `Environment` its own answer carries.
async fn publish(router: &MultiServiceRouter, name: &str) -> (String, Option<Value>) {
    let published = json_call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/versions"),
        &json!({}),
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "function {name:?}: expected 201 from PublishVersion, got {} {}",
        published.status,
        text(&published)
    );
    let body = published.json();
    let version = body
        .get("Version")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("function {name:?}: PublishVersion must report a Version"))
        .to_string();
    (version, body.get(ENVIRONMENT).cloned())
}

/// Every projection of ONE identity of the function `name` — the unpublished configuration
/// when `qualifier` is `None`, a published version otherwise — beside the `Environment`
/// member it carries.
async fn read_environments(
    router: &MultiServiceRouter,
    name: &str,
    qualifier: Option<&str>,
) -> Vec<(&'static str, Option<Value>)> {
    let query = qualifier.map(|at| format!("?Qualifier={at}")).unwrap_or_default();
    let read = json_call(
        router,
        "GET",
        &format!("{FUNCTIONS_URI}/{name}{query}"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        read.status,
        200,
        "function {name:?} at {qualifier:?}: expected 200 from GetFunction, got {} {}",
        read.status,
        text(&read)
    );
    let configuration = json_call(
        router,
        "GET",
        &format!("{FUNCTIONS_URI}/{name}/configuration{query}"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        configuration.status,
        200,
        "function {name:?} at {qualifier:?}: expected 200 from GetFunctionConfiguration, got {} \
         {}",
        configuration.status,
        text(&configuration)
    );
    vec![
        (
            "GetFunction",
            read.json()["Configuration"].get(ENVIRONMENT).cloned(),
        ),
        (
            "GetFunctionConfiguration",
            configuration.json().get(ENVIRONMENT).cloned(),
        ),
    ]
}

#[tokio::test]
async fn a_published_version_carries_the_environment_it_was_configured_with() {
    // Each row: how the create states `Environment`, and the member every projection of the
    // version must then report — `None` meaning no member at all. A create that states the
    // structure configures an environment whatever it names inside it, and the structure's
    // only member is the map, so a row stating no member and a row stating an empty one are
    // both an environment of no variable.
    let rows: [(&str, Option<Value>, Option<Value>); 5] = [
        ("no Environment member at all", None, None),
        (
            "an Environment carrying an empty Variables map",
            Some(json!({ VARIABLES: {} })),
            Some(json!({ VARIABLES: {} })),
        ),
        (
            "an Environment carrying no member",
            Some(json!({})),
            Some(json!({ VARIABLES: {} })),
        ),
        (
            "an Environment carrying one variable",
            Some(json!({ VARIABLES: { "STAGE": "beta" } })),
            Some(json!({ VARIABLES: { "STAGE": "beta" } })),
        ),
        (
            "an Environment carrying several variables",
            Some(json!({ VARIABLES: { "STAGE": "beta", "TIER": "2", "REGION_LABEL": "home" } })),
            Some(json!({ VARIABLES: { "STAGE": "beta", "TIER": "2", "REGION_LABEL": "home" } })),
        ),
    ];

    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    for (index, (case, stated, expected)) in rows.iter().enumerate() {
        let name = format!("published-env-{index}");
        let created = create_with(&router, &name, stated.as_ref()).await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: expected 201 from CreateFunction, got {} {}",
            created.status,
            text(&created)
        );
        make_update_due(&engine);

        let (version, frozen) = publish(&router, &name).await;
        assert_eq!(
            frozen.as_ref(),
            expected.as_ref(),
            "case {case:?}: expected PublishVersion to answer {ENVIRONMENT} as {expected:?}, \
             got {frozen:?}"
        );
        make_update_due(&engine);
        for (reader, reported) in read_environments(&router, &name, Some(&version)).await {
            assert_eq!(
                reported.as_ref(),
                expected.as_ref(),
                "case {case:?}: expected {reader} at version {version} to report {ENVIRONMENT} \
                 as {expected:?}, got {reported:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_version_keeps_the_environment_it_froze_when_the_unpublished_one_changes() {
    // A version published from a function configured with an environment of no variable keeps
    // exactly that, whatever later updates do to the unpublished configuration: the two
    // identities are read separately, so a client that reads the version back sees the
    // configured-but-empty environment it was published with.
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let name = "published-env-frozen";
    let created = create_with(&router, name, Some(&json!({ VARIABLES: {} }))).await;
    assert_eq!(
        created.status,
        201,
        "expected 201 from CreateFunction, got {} {}",
        created.status,
        text(&created)
    );
    make_update_due(&engine);
    let (version, frozen) = publish(&router, name).await;
    assert_eq!(
        frozen,
        Some(json!({ VARIABLES: {} })),
        "expected the publish to freeze the configured environment of no variable, got \
         {frozen:?}"
    );

    // Each row: what the update installs on the unpublished configuration, and what the
    // unpublished identity must then report — the version's own answer never moving.
    for (case, applied, unpublished) in [
        (
            "variables installed after the publish",
            json!({ ENVIRONMENT: { VARIABLES: { "STAGE": "beta" } } }),
            Some(json!({ VARIABLES: { "STAGE": "beta" } })),
        ),
        (
            "the variables emptied again",
            json!({ ENVIRONMENT: { VARIABLES: {} } }),
            Some(json!({ VARIABLES: {} })),
        ),
    ] {
        make_update_due(&engine);
        let updated = json_call(
            &router,
            "PUT",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            &applied,
        )
        .await;
        assert_eq!(
            updated.status,
            200,
            "case {case:?}: expected 200 from UpdateFunctionConfiguration, got {} {}",
            updated.status,
            text(&updated)
        );
        make_update_due(&engine);
        for (reader, reported) in read_environments(&router, name, None).await {
            assert_eq!(
                reported.as_ref(),
                unpublished.as_ref(),
                "case {case:?}: expected {reader} to report the unpublished {ENVIRONMENT} as \
                 {unpublished:?}, got {reported:?}"
            );
        }
        for (reader, reported) in read_environments(&router, name, Some(&version)).await {
            assert_eq!(
                reported,
                Some(json!({ VARIABLES: {} })),
                "case {case:?}: expected {reader} at version {version} to keep the frozen \
                 {ENVIRONMENT} of no variable, got {reported:?}"
            );
        }
    }
}
