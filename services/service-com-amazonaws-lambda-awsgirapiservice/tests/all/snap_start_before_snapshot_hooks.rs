// SPDX-License-Identifier: CC0-1.0

//! The SnapStart SNAPSHOT a published version is taken from, and what the runtime hooks the
//! function registered do to that version.
//!
//! RULE: publishing a version of a function whose `SnapStart.ApplyOn` is `PublishedVersions`
//! takes a snapshot of an INITIALIZED execution environment, which runs the function's own
//! initialization and every before-snapshot runtime hook that initialization registered
//! (`snapshot_restore_py`) — so the version settles `Active` only when all of that returned,
//! and settles `State` `Failed` with `StateReasonCode` `FunctionError` and `StateReason` "An
//! error occurred during function initialization." when any of it raised. A version in that
//! state cannot be invoked: `Invoke` of that qualifier is refused with
//! `ResourceConflictException` naming the state it is in, while `$LATEST` — which is not
//! snapshotted — keeps serving.
//!
//! Every row drives real HTTP requests through the production router and a real deployment
//! package: the hooks are registered by the package's own module-level code and RUN by the
//! publish, so what each row asserts is the outcome of really executing the caller's Python.
//!
//! The rows differ along what the rule generalises over: WHAT the initialization does (a hook
//! that returns, a hook that raises, several hooks of which a later one raises, module-level
//! code that raises before any hook is registered, and a package that registers no hook at
//! all) and WHETHER the function applies SnapStart at all — a function that does not is never
//! snapshotted, so the same raising hook leaves its version usable. The second test pins what a
//! failed version refuses, that `$LATEST` is unaffected, and that a republish once the hook no
//! longer raises settles `Active` and serves.

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{await_function_active, call, router_on, Answer};

/// Where the function operations are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The execution role every function of this suite runs as.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The runtime these functions run, which is a release SnapStart is supported on and the one
/// whose runtime hooks are a Python module.
const RUNTIME: &str = "python3.12";

/// The handler every package of this suite ships, at the entry
/// [`crate::synchronous_invoke_run::package`] writes the source as.
const HANDLER: &str = "lambda_function.lambda_handler";

/// The variable a row's own source reads to decide whether its hook raises, so ONE function can
/// be republished with the hook fixed.
const FAIL_VARIABLE: &str = "HOOK_RAISES";

/// The longest this suite waits for a version to leave `Pending`.
///
/// Generous: the settle is owed by the clock, and the snapshot before it stands a real Python
/// interpreter up, so what the wait allows for is the emulator's work and not a guess at how
/// fast the host runs. The CONDITION is what is waited for, by looking again.
const SETTLE_BUDGET: Duration = Duration::from_secs(60);

/// How long this suite waits between two readings while it waits for that condition.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The `State` a version reports while its snapshot is still being taken.
const PENDING: &str = "Pending";

/// The `State` a version whose initialization failed settles into, with the reason and the
/// reason code it carries beside it.
const FAILED: &str = "Failed";
/// See [`FAILED`].
const FUNCTION_ERROR: &str = "FunctionError";
/// See [`FAILED`].
const INITIALIZATION_REASON: &str = "An error occurred during function initialization.";

/// The `State` a version whose snapshot was taken settles into.
const ACTIVE: &str = "Active";

/// What `SnapStartResponse$OptimizationStatus` reports for a version of a function that
/// applies SnapStart, and for one that does not.
const OPTIMIZATION_ON: &str = "On";
/// See [`OPTIMIZATION_ON`].
const OPTIMIZATION_OFF: &str = "Off";

/// A package whose before-snapshot hook returns, and whose handler answers what it was given.
const HOOK_THAT_RETURNS: &str = r#"
from snapshot_restore_py import register_before_snapshot

RAN = []


@register_before_snapshot
def before_snapshot():
    RAN.append("before")


def lambda_handler(event, context):
    return {"handled": True}
"#;

/// The same, with the hook raising when the function's own environment says so — the package
/// one function of this suite is republished with the hook fixed.
const HOOK_THAT_RAISES: &str = r#"
import os

from snapshot_restore_py import register_before_snapshot


@register_before_snapshot
def before_snapshot():
    if os.environ.get("HOOK_RAISES") == "yes":
        raise RuntimeError("the before-snapshot hook could not reach its dependency")


def lambda_handler(event, context):
    return {"handled": True}
"#;

/// A package registering SEVERAL hooks, of which a later one raises: every registered hook is
/// run, so the failure is the one that raised rather than the first that was registered.
const SEVERAL_HOOKS: &str = r#"
from snapshot_restore_py import register_before_snapshot

RAN = []


@register_before_snapshot
def first():
    RAN.append("first")


@register_before_snapshot
def second():
    raise ValueError("the second hook failed")


def lambda_handler(event, context):
    return {"handled": True, "ran": RAN}
"#;

/// A package whose module-level code raises before any hook is registered: the initialization
/// the snapshot is taken of fails, which is the same thing to the version.
const MODULE_THAT_RAISES: &str = r#"
raise RuntimeError("the module could not be initialized")


def lambda_handler(event, context):
    return {"handled": True}
"#;

/// A package that registers no hook at all: the initialization is the import alone.
const NO_HOOK: &str = r#"
def lambda_handler(event, context):
    return {"handled": True}
"#;

/// Lambda alone, on its own engine: everything this suite drives is this service's own.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    router_on(&engine)
}

/// Create the function `name` running `source`, applying SnapStart when `snap_start` says so,
/// and wait out the provisioning window the create documents.
async fn given_function(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    source: &str,
    snap_start: bool,
    variables: Value,
) {
    let mut body = json!({
        "FunctionName": name,
        "Role": ROLE,
        "Runtime": RUNTIME,
        "Handler": HANDLER,
        "Timeout": 10,
        "Environment": { "Variables": variables },
        "Code": {
            "ZipFile": base64::engine::general_purpose::STANDARD
                .encode(crate::synchronous_invoke_run::package(source)),
        },
    });
    if snap_start {
        body.as_object_mut()
            .expect("the create body is an object")
            .insert(
                "SnapStart".to_string(),
                json!({ "ApplyOn": "PublishedVersions" }),
            );
    }
    let created = call(router, "POST", FUNCTIONS_URI, &body).await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: CreateFunction {name:?} must answer 201, got {} {}",
        created.status,
        created.text()
    );
    await_function_active(router, case, name).await;
}

/// `GetFunctionConfiguration` of `name`, for the qualifier `qualifier` names.
///
/// The wait for the FUNCTION to settle is the shared one these suites already have
/// ([`await_function_active`]); what this suite adds is the wait for one published VERSION to
/// leave `Pending` ([`await_version_settled`]), which no other suite needs.
async fn configuration(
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
    call(router, "GET", &uri, &Value::Null).await
}

/// `PublishVersion` of `name`, which must be accepted, answering what it reported.
async fn publish(router: &MultiServiceRouter, case: &str, name: &str) -> Answer {
    let published = call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/versions"),
        &json!({}),
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "case {case:?}: PublishVersion {name:?} must answer 201, got {} {}",
        published.status,
        published.text()
    );
    published
}

/// Wait until the version `qualifier` of `name` has LEFT `Pending`, and answer the
/// configuration it then reports.
///
/// The condition is what is waited for: the snapshot of a SnapStart version is taken before
/// the version settles, so a reading is taken again until the state is no longer the
/// transitional one or the budget above runs out.
async fn await_version_settled(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    qualifier: &str,
) -> Answer {
    let deadline = Instant::now() + SETTLE_BUDGET;
    loop {
        let read = configuration(router, name, Some(qualifier)).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: GetFunctionConfiguration of {name:?}:{qualifier} must answer 200, \
             got {} {}",
            read.status,
            read.text()
        );
        if read.string("State").as_deref() != Some(PENDING) {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: version {qualifier} of {name:?} must leave {PENDING}, last read {}",
            read.text()
        );
        ::tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// `Invoke` of `name`, for the qualifier `qualifier` names.
async fn invoke(router: &MultiServiceRouter, name: &str, qualifier: Option<&str>) -> Answer {
    let uri = match qualifier {
        Some(qualifier) => format!("{FUNCTIONS_URI}/{name}/invocations?Qualifier={qualifier}"),
        None => format!("{FUNCTIONS_URI}/{name}/invocations"),
    };
    call(router, "POST", &uri, &json!({})).await
}

/// The three members a version's settled lifecycle is read as.
fn settled_lifecycle(read: &Answer) -> (Option<String>, Option<String>, Option<String>) {
    (
        read.string("State"),
        read.string("StateReasonCode"),
        read.string("StateReason"),
    )
}

/// What one row expects of the version it publishes.
struct Expected {
    state: &'static str,
    reason_code: Option<&'static str>,
    reason: Option<&'static str>,
    optimization: &'static str,
}

/// The version a function whose initialization succeeded settles into.
fn usable(optimization: &'static str) -> Expected {
    Expected {
        state: ACTIVE,
        reason_code: None,
        reason: None,
        optimization,
    }
}

/// The version a function whose initialization FAILED settles into.
fn unusable() -> Expected {
    Expected {
        state: FAILED,
        reason_code: Some(FUNCTION_ERROR),
        reason: Some(INITIALIZATION_REASON),
        optimization: OPTIMIZATION_ON,
    }
}

/// RULE: the version settles on what the SNAPSHOT came to — every before-snapshot hook and the
/// initialization around it returning, or any of it raising — and a function that applies no
/// SnapStart is not snapshotted at all.
#[tokio::test]
async fn a_published_snap_start_version_settles_on_what_its_before_snapshot_hooks_came_to() {
    let router = router();

    // (case, the package's source, whether the function applies SnapStart, what it settles into)
    let rows: [(&str, &str, bool, Expected); 6] = [
        (
            "a before-snapshot hook that returns",
            HOOK_THAT_RETURNS,
            true,
            usable(OPTIMIZATION_ON),
        ),
        (
            "a before-snapshot hook that raises",
            HOOK_THAT_RAISES,
            true,
            unusable(),
        ),
        (
            "several hooks, of which a later one raises",
            SEVERAL_HOOKS,
            true,
            unusable(),
        ),
        (
            "module-level code that raises before any hook is registered",
            MODULE_THAT_RAISES,
            true,
            unusable(),
        ),
        (
            "a package that registers no hook at all",
            NO_HOOK,
            true,
            usable(OPTIMIZATION_ON),
        ),
        (
            "the raising hook on a function that applies no snapstart",
            HOOK_THAT_RAISES,
            false,
            usable(OPTIMIZATION_OFF),
        ),
    ];

    for (index, (case, source, snap_start, expected)) in rows.into_iter().enumerate() {
        let name = format!("snapstart-hook-{index}");
        given_function(
            &router,
            case,
            &name,
            source,
            snap_start,
            json!({ FAIL_VARIABLE: "yes" }),
        )
        .await;

        let published = publish(&router, case, &name).await;
        assert_eq!(
            published.string("Version").as_deref(),
            Some("1"),
            "case {case:?}: the publish must report the version it created, got {}",
            published.text()
        );

        let settled = await_version_settled(&router, case, &name, "1").await;
        assert_eq!(
            settled_lifecycle(&settled),
            (
                Some(expected.state.to_string()),
                expected.reason_code.map(str::to_string),
                expected.reason.map(str::to_string),
            ),
            "case {case:?}: expected the version to settle {} {:?} {:?}, got {}",
            expected.state,
            expected.reason_code,
            expected.reason,
            settled.text()
        );
        let optimization = settled
            .json()
            .get("SnapStart")
            .and_then(|snap| snap.get("OptimizationStatus"))
            .and_then(Value::as_str)
            .map(str::to_string);
        assert_eq!(
            optimization.as_deref(),
            Some(expected.optimization),
            "case {case:?}: expected OptimizationStatus {:?}, got {}",
            expected.optimization,
            settled.text()
        );
    }
}

/// RULE, what a failed version refuses and what is unaffected: such a version cannot be
/// invoked, `$LATEST` keeps serving, and a version published once the hook no longer raises
/// settles `Active` and serves.
#[tokio::test]
async fn a_version_whose_snapshot_failed_refuses_invocations_while_latest_keeps_serving() {
    const CASE: &str = "a raising hook, then the hook fixed";
    const FUNCTION: &str = "snapstart-hook-refusal";

    let router = router();
    given_function(
        &router,
        CASE,
        FUNCTION,
        HOOK_THAT_RAISES,
        true,
        json!({ FAIL_VARIABLE: "yes" }),
    )
    .await;

    let published = publish(&router, CASE, FUNCTION).await;
    assert_eq!(
        published.string("State").as_deref(),
        Some(PENDING),
        "case {CASE:?}: the snapshot of a SnapStart version is taken before it settles, so the \
         publish reports the transitional state, got {}",
        published.text()
    );
    let settled = await_version_settled(&router, CASE, FUNCTION, "1").await;
    assert_eq!(
        settled_lifecycle(&settled),
        (
            Some(FAILED.to_string()),
            Some(FUNCTION_ERROR.to_string()),
            Some(INITIALIZATION_REASON.to_string()),
        ),
        "case {CASE:?}: the hook raised, so the version must settle failed, got {}",
        settled.text()
    );

    // The version cannot be invoked: the state it is in is what the refusal names.
    let refused = invoke(&router, FUNCTION, Some("1")).await;
    assert_eq!(
        (refused.status, refused.error_code().contains("ResourceConflictException")),
        (409, true),
        "case {CASE:?}: a version whose initialization failed must refuse the invocation, got \
         {} {}",
        refused.status,
        refused.text()
    );
    assert_eq!(
        refused.string("Message").or_else(|| refused.string("message")),
        Some(format!(
            "The operation cannot be performed at this time. The function is currently in the \
             following state: {FAILED}"
        )),
        "case {CASE:?}: the refusal names the state the function is in, got {}",
        refused.text()
    );

    // `$LATEST` is not snapshotted, so it keeps serving the handler's own answer.
    let latest = invoke(&router, FUNCTION, None).await;
    assert_eq!(
        (latest.status, latest.header("x-amz-function-error")),
        (200, None),
        "case {CASE:?}: $LATEST must keep serving, got {} {}",
        latest.status,
        latest.text()
    );
    assert_eq!(
        latest.json(),
        json!({ "handled": true }),
        "case {CASE:?}: $LATEST must answer the handler's own value, got {}",
        latest.text()
    );

    // The hook no longer raises: the configuration change is the function's own environment,
    // and the version published after it is snapshotted again.
    let updated = call(
        &router,
        "PUT",
        &format!("{FUNCTIONS_URI}/{FUNCTION}/configuration"),
        &json!({ "Environment": { "Variables": { FAIL_VARIABLE: "no" } } }),
    )
    .await;
    assert_eq!(
        updated.status,
        200,
        "case {CASE:?}: UpdateFunctionConfiguration must answer 200, got {} {}",
        updated.status,
        updated.text()
    );
    await_function_active(&router, CASE, FUNCTION).await;

    let republished = publish(&router, CASE, FUNCTION).await;
    let version = republished
        .string("Version")
        .unwrap_or_else(|| panic!("case {CASE:?}: no Version in {}", republished.text()));
    let settled = await_version_settled(&router, CASE, FUNCTION, &version).await;
    assert_eq!(
        settled_lifecycle(&settled),
        (Some(ACTIVE.to_string()), None, None),
        "case {CASE:?}: the hook returns now, so version {version} must settle active, got {}",
        settled.text()
    );
    let served = invoke(&router, FUNCTION, Some(&version)).await;
    assert_eq!(
        (served.status, served.json()),
        (200, json!({ "handled": true })),
        "case {CASE:?}: version {version} must serve, got {} {}",
        served.status,
        served.text()
    );
}
