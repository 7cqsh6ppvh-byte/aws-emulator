// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the WORDING of the refusals a configuration Lambda cannot apply is
//! answered with: SnapStart asked for on a runtime that does not carry it, provisioned
//! concurrency asked for on a version SnapStart is applied to, and a routing configuration
//! an alias could not route invocations by.
//!
//! RULE: each of these conditions has ONE sentence of its own, as AWS words that condition
//! — fixed text, except where AWS's sentence has a slot, which is filled from the request or
//! from the configuration in force: the SnapStart sentence OPENS with the runtime the
//! setting was applied to, and the other three carry no value of the request at all. The
//! sentence belongs to the CONDITION rather than to one operation, so every operation that
//! reaches the condition answers the same one, and a refused write persists nothing.
//!
//! Every row drives real HTTP requests through the router and reads the configuration back,
//! so a refusal that still changed something fails here. The rows differ along what the rule
//! generalises over: the runtime the setting was applied to (each family that carries
//! SnapStart, a release just below each published minimum, and families that carry it in no
//! version), WHICH operation wrote the configuration (the create and the update, the create
//! of an alias and the update of one), the QUALIFIER provisioned concurrency was asked for
//! (each of two published versions and an alias over one), the shape of the routing
//! configuration (which version is the primary, which the additional one, and the weight it
//! carries) and the order the two versions appear in.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_update_due, package_bytes, router_on, zip_file, Answer, ROLE,
};

/// Where `CreateFunction` and the function-scoped operations are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where `PutProvisionedConcurrencyConfig` and its read are bound.
const PROVISIONED_CONCURRENCY_PREFIX: &str = "/2019-09-30/functions";

/// A second execution role, so two versions of one function can run as different
/// principals. Satisfies the model's `RoleArn` pattern exactly as [`ROLE`] does.
const OTHER_ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec-two";

/// The modelled 400 a configuration Lambda will not apply is refused with.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The modelled 409 a request that conflicts with the state of the resource gets.
const RESOURCE_CONFLICT: &str = "ResourceConflictException";

/// The `SnapStart$ApplyOn` value that asks for a snapshot, and the one that asks for none.
const APPLY_ON_PUBLISHED_VERSIONS: &str = "PublishedVersions";
/// See [`APPLY_ON_PUBLISHED_VERSIONS`].
const APPLY_ON_NONE: &str = "None";

/// The sentence a version SnapStart is applied to refuses provisioned concurrency with:
/// fixed text, spelled out here so a change to the crate's constant fails this suite.
const PROVISIONED_CONCURRENCY_CONFLICT: &str = "The operation cannot be performed at this time. \
     Provisioned Concurrency is not supported for SnapStart enabled functions";

/// The sentence a routing configuration on an alias that invokes the UNPUBLISHED version is
/// refused with: fixed text, naming no version of the request.
const ON_LATEST: &str = "$LATEST is not supported for an alias pointing to more than 1 version";

/// The sentence a routing configuration whose two versions do not run as one execution role
/// is refused with: fixed text as well.
const ROLE_MISMATCH: &str = "Specified versions must be associated with the same execution role";

/// The whole SnapStart refusal for a runtime that does not carry it: the runtime opens the
/// sentence, which is the one slot AWS's wording has.
fn snap_start_refusal(runtime: &str) -> String {
    format!("{runtime} is not supported for SnapStart enabled functions.")
}

/// The body of an answer, for a failure message.
fn body_text(answer: &Answer) -> String {
    String::from_utf8_lossy(&answer.body).to_string()
}

/// The `message` of a wire error, however the protocol spells the member.
fn message_of(answer: &Answer) -> String {
    answer
        .string("message")
        .or_else(|| answer.string("Message"))
        .unwrap_or_default()
}

/// Assert `answer` is the refusal `code` at `status` carrying exactly `expected`.
fn assert_refused(case: &str, answer: &Answer, status: u16, code: &str, expected: &str) {
    assert_eq!(
        (answer.status, answer.error_code()),
        (status, code.to_string()),
        "case {case:?}: expected {status} {code}, got {} {}",
        answer.status,
        body_text(answer)
    );
    let reported = message_of(answer);
    assert_eq!(
        reported, expected,
        "case {case:?}: expected the message {expected:?}, got {reported:?}"
    );
}

/// `CreateFunction` for one function running `runtime` as `role`, with whatever members
/// `extras` adds.
async fn create_named(
    router: &MultiServiceRouter,
    name: &str,
    runtime: &str,
    role: &str,
    extras: &Value,
) -> Answer {
    let mut body = json!({
        "FunctionName": name,
        "Role": role,
        "Runtime": runtime,
        "Handler": "index.handler",
        "Code": { "ZipFile": zip_file(&package_bytes(64)) },
    });
    if let Some(members) = extras.as_object() {
        for (member, value) in members {
            body[member] = value.clone();
        }
    }
    create_function(router, &body).await
}

/// Create one function and assert it was stored.
async fn create_stored(router: &MultiServiceRouter, name: &str, runtime: &str, role: &str) {
    let answer = create_named(router, name, runtime, role, &json!({})).await;
    assert_eq!(
        answer.status,
        201,
        "setup {name:?}: expected 201 from CreateFunction, got {} {}",
        answer.status,
        body_text(&answer)
    );
}

/// `UpdateFunctionConfiguration` with the members `body` states.
async fn update_configuration(
    router: &MultiServiceRouter,
    name: &str,
    body: &Value,
) -> Answer {
    json_call(
        router,
        "PUT",
        &format!("{FUNCTIONS_URI}/{name}/configuration"),
        body,
    )
    .await
}

/// `GetFunctionConfiguration` at a qualifier, or at the unpublished version when none is
/// given.
async fn read_configuration(
    router: &MultiServiceRouter,
    name: &str,
    qualifier: Option<&str>,
) -> Answer {
    let uri = match qualifier {
        Some(qualifier) => {
            format!("{FUNCTIONS_URI}/{name}/configuration?Qualifier={qualifier}")
        }
        None => format!("{FUNCTIONS_URI}/{name}/configuration"),
    };
    json_call(router, "GET", &uri, &Value::Null).await
}

/// `PublishVersion`, which freezes the function's current configuration as its next
/// version, and answer the version number it minted.
async fn publish_version(router: &MultiServiceRouter, name: &str, description: &str) -> String {
    let answer = json_call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/versions"),
        &json!({ "Description": description }),
    )
    .await;
    assert_eq!(
        answer.status,
        201,
        "setup {name:?}: expected 201 from PublishVersion, got {} {}",
        answer.status,
        body_text(&answer)
    );
    answer
        .string("Version")
        .unwrap_or_else(|| panic!("setup {name:?}: PublishVersion must report a version"))
}

/// `CreateAlias` on `function`.
async fn create_alias(router: &MultiServiceRouter, function: &str, body: &Value) -> Answer {
    json_call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/aliases"),
        body,
    )
    .await
}

/// `UpdateAlias` for the alias `name` of `function`.
async fn update_alias(
    router: &MultiServiceRouter,
    function: &str,
    name: &str,
    body: &Value,
) -> Answer {
    json_call(
        router,
        "PUT",
        &format!("{FUNCTIONS_URI}/{function}/aliases/{name}"),
        body,
    )
    .await
}

/// `GetAlias` for the alias `name` of `function`.
async fn read_alias(router: &MultiServiceRouter, function: &str, name: &str) -> Answer {
    json_call(
        router,
        "GET",
        &format!("{FUNCTIONS_URI}/{function}/aliases/{name}"),
        &Value::Null,
    )
    .await
}

/// RULE: SnapStart can be applied only to a runtime that carries the snapshot/restore
/// machinery, and a request applying it to any other runtime is refused with the sentence
/// that OPENS with that runtime — on both operations that write a configuration, leaving
/// the stored setting where it was.
///
/// The rows are each supported family at its published minimum and above it, the release
/// just below two of those minima, and families that carry SnapStart in no version at all.
/// Source for the set: AWS's SnapStart documentation, "Supported runtimes" (Java 11 and
/// later, Python 3.12 and later, .NET 8 and later).
#[tokio::test]
async fn the_snap_start_refusal_opens_with_the_runtime_it_was_applied_to() {
    let rows: &[(&str, bool)] = &[
        ("java11", true),
        ("java21", true),
        ("python3.12", true),
        ("dotnet8", true),
        ("java8.al2", false),
        ("python3.11", false),
        ("dotnet6", false),
        ("nodejs22.x", false),
        ("ruby3.4", false),
        ("go1.x", false),
        ("provided.al2023", false),
    ];

    for (index, (runtime, supported)) in rows.iter().enumerate() {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let applied = json!({ "SnapStart": { "ApplyOn": APPLY_ON_PUBLISHED_VERSIONS } });
        let created_name = format!("snap-create-{index}");
        let updated_name = format!("snap-update-{index}");

        let created = create_named(&router, &created_name, runtime, ROLE, &applied).await;
        create_stored(&router, &updated_name, runtime, ROLE).await;
        make_update_due(&engine);
        let updated = update_configuration(&router, &updated_name, &applied).await;

        if *supported {
            assert_eq!(
                (created.status, updated.status),
                (201, 200),
                "case {runtime:?}: expected both writes to be served, got {} {} / {} {}",
                created.status,
                body_text(&created),
                updated.status,
                body_text(&updated)
            );
            let stored = updated.json()["SnapStart"]["ApplyOn"].clone();
            assert_eq!(
                stored,
                json!(APPLY_ON_PUBLISHED_VERSIONS),
                "case {runtime:?}: expected the applied setting to be stored, got {stored:?}"
            );
            continue;
        }

        let expected = snap_start_refusal(runtime);
        assert_refused(
            &format!("CreateFunction on {runtime}"),
            &created,
            400,
            INVALID_PARAMETER,
            &expected,
        );
        assert_refused(
            &format!("UpdateFunctionConfiguration on {runtime}"),
            &updated,
            400,
            INVALID_PARAMETER,
            &expected,
        );
        // The refused update left the setting where it was: SnapStart is applied to
        // nothing.
        let read = read_configuration(&router, &updated_name, None).await;
        let stored = read.json()["SnapStart"]["ApplyOn"].clone();
        assert_eq!(
            stored,
            json!(APPLY_ON_NONE),
            "case {runtime:?}: a refused update must leave SnapStart applied to nothing, got \
             {stored:?} in {}",
            body_text(&read)
        );
        // ... and the refused create stored no function at all.
        let absent = read_configuration(&router, &created_name, None).await;
        assert_eq!(
            absent.status,
            404,
            "case {runtime:?}: a refused create must store no function, got {} {}",
            absent.status,
            body_text(&absent)
        );
    }
}

/// RULE: provisioned concurrency keeps initialised environments of a version warm and
/// SnapStart restores each environment from a snapshot instead, so a request allocating it
/// on a version SnapStart is applied to is refused with ONE fixed sentence, whichever
/// qualifier addressed that version and whatever the runtime under it — and nothing is
/// allocated.
///
/// The rows differ along what the rule generalises over: the runtime the version runs
/// (two families that carry SnapStart), the qualifier the allocation was asked for (each of
/// two published versions, and an alias over one of them) and the amount asked for.
#[tokio::test]
async fn provisioned_concurrency_on_a_snap_start_version_keeps_one_sentence() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let applied = json!({ "SnapStart": { "ApplyOn": APPLY_ON_PUBLISHED_VERSIONS } });

    // Two SnapStart functions, each with two published versions, and an alias over the
    // first version of the first function.
    for (function, runtime) in [("snap-pc-python", "python3.12"), ("snap-pc-java", "java21")] {
        let created = create_named(&router, function, runtime, ROLE, &applied).await;
        assert_eq!(
            created.status,
            201,
            "setup {function:?}: expected 201 from CreateFunction, got {} {}",
            created.status,
            body_text(&created)
        );
        make_update_due(&engine);
        publish_version(&router, function, "the first snapshot").await;
        make_update_due(&engine);
        publish_version(&router, function, "the second snapshot").await;
    }
    let aliased = create_alias(
        &router,
        "snap-pc-python",
        &json!({ "Name": "live", "FunctionVersion": "1" }),
    )
    .await;
    assert_eq!(
        aliased.status,
        201,
        "setup: expected 201 from CreateAlias, got {} {}",
        aliased.status,
        body_text(&aliased)
    );

    // A function of the same two runtimes WITHOUT SnapStart, as the complement: the same
    // allocation is served there.
    for (function, runtime) in [("plain-pc-python", "python3.12"), ("plain-pc-java", "java21")] {
        create_stored(&router, function, runtime, ROLE).await;
        make_update_due(&engine);
        publish_version(&router, function, "the first snapshot").await;
    }

    // (case, the function, the qualifier the allocation is asked for, the amount, refused)
    let rows: &[(&str, &str, &str, i64, bool)] = &[
        ("a python version", "snap-pc-python", "1", 1, true),
        ("its second version", "snap-pc-python", "2", 5, true),
        ("an alias over a version", "snap-pc-python", "live", 2, true),
        ("a java version", "snap-pc-java", "1", 1, true),
        ("its second version", "snap-pc-java", "2", 3, true),
        ("a python version without SnapStart", "plain-pc-python", "1", 1, false),
        ("a java version without SnapStart", "plain-pc-java", "1", 2, false),
    ];

    for (case, function, qualifier, amount, refused) in rows {
        let uri = format!(
            "{PROVISIONED_CONCURRENCY_PREFIX}/{function}/provisioned-concurrency\
             ?Qualifier={qualifier}"
        );
        let answer = json_call(
            &router,
            "PUT",
            &uri,
            &json!({ "ProvisionedConcurrentExecutions": amount }),
        )
        .await;
        let read = json_call(&router, "GET", &uri, &Value::Null).await;
        if *refused {
            assert_refused(
                case,
                &answer,
                409,
                RESOURCE_CONFLICT,
                PROVISIONED_CONCURRENCY_CONFLICT,
            );
            assert_eq!(
                read.status,
                404,
                "case {case:?}: a refused allocation must leave no configuration, got {} {}",
                read.status,
                body_text(&read)
            );
        } else {
            assert_eq!(
                answer.status,
                202,
                "case {case:?}: expected 202, got {} {}",
                answer.status,
                body_text(&answer)
            );
            assert_eq!(
                read.status,
                200,
                "case {case:?}: the allocation must be readable back, got {} {}",
                read.status,
                body_text(&read)
            );
        }
    }
}

/// One row of the routing-configuration table: what the alias write states, and either the
/// sentence its refusal must carry or nothing at all, for a configuration Lambda routes by.
struct RoutingRow {
    case: &'static str,
    /// `FunctionVersion` the alias invokes.
    function_version: &'static str,
    /// `RoutingConfig.AdditionalVersionWeights`, as the request states it.
    weights: Value,
    /// The sentence the refusal must carry, and `None` for an accepted configuration.
    refusal: Option<&'static str>,
}

/// The rows: the unpublished version as the primary at three weights, two versions that run
/// as different roles in both orders, and the acceptable configuration beside them.
fn routing_rows() -> Vec<RoutingRow> {
    vec![
        RoutingRow {
            case: "the unpublished version as the primary",
            function_version: "$LATEST",
            weights: json!({ "1": 0.5 }),
            refusal: Some(ON_LATEST),
        },
        RoutingRow {
            case: "the unpublished version with a small weight beside it",
            function_version: "$LATEST",
            weights: json!({ "1": 0.1 }),
            refusal: Some(ON_LATEST),
        },
        RoutingRow {
            case: "the unpublished version with the second version weighted",
            function_version: "$LATEST",
            weights: json!({ "2": 0.9 }),
            refusal: Some(ON_LATEST),
        },
        RoutingRow {
            case: "two versions whose roles differ",
            function_version: "1",
            weights: json!({ "3": 0.5 }),
            refusal: Some(ROLE_MISMATCH),
        },
        RoutingRow {
            case: "the same two versions the other way round",
            function_version: "3",
            weights: json!({ "1": 0.25 }),
            refusal: Some(ROLE_MISMATCH),
        },
        RoutingRow {
            case: "two published versions that run as one role",
            function_version: "1",
            weights: json!({ "2": 0.5 }),
            refusal: None,
        },
    ]
}

/// RULE: an alias that splits its invocations shifts traffic between two SNAPSHOTS of the
/// function that run as ONE execution role, so a routing configuration naming the
/// unpublished version as the primary, and one naming a second version that runs as another
/// role, are each refused with their own fixed sentence — on both operations that write an
/// alias, leaving the stored alias as it was.
#[tokio::test]
async fn a_routing_configuration_an_alias_cannot_route_by_keeps_its_own_sentence() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    const FUNCTION: &str = "weighted-wording";

    // Versions 1 and 2 run as one role; version 3 is published after the role changed, so
    // it runs as another. A publish freezes the configuration in force, so each one follows
    // a change to it.
    create_stored(&router, FUNCTION, "python3.12", ROLE).await;
    make_update_due(&engine);
    publish_version(&router, FUNCTION, "the first snapshot").await;
    make_update_due(&engine);
    publish_version(&router, FUNCTION, "the second snapshot").await;
    make_update_due(&engine);
    let moved = update_configuration(&router, FUNCTION, &json!({ "Role": OTHER_ROLE })).await;
    assert_eq!(
        moved.status,
        200,
        "setup: expected 200 from UpdateFunctionConfiguration, got {} {}",
        moved.status,
        body_text(&moved)
    );
    make_update_due(&engine);
    publish_version(&router, FUNCTION, "the third snapshot").await;

    // The alias every UPDATE row rewrites: it invokes version 1 and routes nothing, so a
    // refused update is visible as that configuration still standing.
    let standing = create_alias(
        &router,
        FUNCTION,
        &json!({ "Name": "standing", "FunctionVersion": "1" }),
    )
    .await;
    assert_eq!(
        standing.status,
        201,
        "setup: expected 201 from CreateAlias, got {} {}",
        standing.status,
        body_text(&standing)
    );

    for (index, row) in routing_rows().iter().enumerate() {
        let case = row.case;
        let routing = json!({ "RoutingConfig": { "AdditionalVersionWeights": row.weights } });
        let mut created_body = json!({
            "Name": format!("created-{index}"),
            "FunctionVersion": row.function_version,
        });
        created_body["RoutingConfig"] = routing["RoutingConfig"].clone();
        let created = create_alias(&router, FUNCTION, &created_body).await;

        let mut updated_body = json!({ "FunctionVersion": row.function_version });
        updated_body["RoutingConfig"] = routing["RoutingConfig"].clone();
        let updated = update_alias(&router, FUNCTION, "standing", &updated_body).await;

        match row.refusal {
            Some(expected) => {
                assert_refused(
                    &format!("CreateAlias with {case}"),
                    &created,
                    400,
                    INVALID_PARAMETER,
                    expected,
                );
                assert_refused(
                    &format!("UpdateAlias with {case}"),
                    &updated,
                    400,
                    INVALID_PARAMETER,
                    expected,
                );
                // The refused create stored no alias...
                let absent = read_alias(&router, FUNCTION, &format!("created-{index}")).await;
                assert_eq!(
                    absent.status,
                    404,
                    "case {case:?}: a refused create must store no alias, got {} {}",
                    absent.status,
                    body_text(&absent)
                );
                // ... and the refused update left the standing one routing nothing.
                let standing = read_alias(&router, FUNCTION, "standing").await;
                let held = standing.json();
                assert_eq!(
                    held["FunctionVersion"],
                    json!("1"),
                    "case {case:?}: a refused update must leave the alias where it was, got {}",
                    body_text(&standing)
                );
                assert!(
                    held.get("RoutingConfig").is_none(),
                    "case {case:?}: a refused update must leave the alias routing nothing, got {}",
                    body_text(&standing)
                );
            }
            None => {
                assert_eq!(
                    created.status,
                    201,
                    "case {case:?}: expected 201 from CreateAlias, got {} {}",
                    created.status,
                    body_text(&created)
                );
                assert_eq!(
                    updated.status,
                    200,
                    "case {case:?}: expected 200 from UpdateAlias, got {} {}",
                    updated.status,
                    body_text(&updated)
                );
                let weights = updated.json()["RoutingConfig"]["AdditionalVersionWeights"].clone();
                assert_eq!(
                    weights, row.weights,
                    "case {case:?}: expected the weights to be stored, got {weights:?}"
                );
            }
        }
    }
}
