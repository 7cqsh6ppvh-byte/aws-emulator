// SPDX-License-Identifier: CC0-1.0

//! Whether a repository trigger REACHES a Lambda function destination at all: the
//! function's own resource-based policy decides, and `TestRepositoryTriggers` reports it.
//!
//! THE RULE UNDER TEST: a repository trigger is delivered by CodeCommit itself, as the
//! `codecommit.amazonaws.com` service principal and on behalf of the repository the trigger
//! is on — `RepositoryTrigger` carries no role for the service to assume
//! (`smithy_query(query="shape",shape="RepositoryTrigger")`) — so the destination's own
//! resource-based policy is what permits the delivery: a function reached by a trigger has
//! to grant that principal `lambda:InvokeFunction` on itself for that repository. A function
//! whose policy states no such grant — one granting another principal, another action,
//! another repository, or carrying no policy at all, and a name no function resolves to —
//! admits nothing, so its trigger did not run: `TestRepositoryTriggers` reports it under
//! `failedExecutions` with the one fixed sentence CodeCommit states such a destination in,
//! and leaves it out of `successfulExecutions`. The grant is read on EVERY delivery, so
//! adding it makes the identical test succeed, which is how an operator confirms a repair.
//!
//! The table below spans what that rule generalises over: which of the four things a
//! statement names differs from the delivery being made (the principal, the action, the
//! resource, the repository the grant is scoped to), the form that repository scope takes (an
//! exact ARN, a wildcard that covers it, another repository's), a function carrying no policy
//! at all, and a destination that is not there — rather than the one recorded pair of
//! triggers.
//!
//! Everything is driven over the real wire path: this service and Lambda are mounted on ONE
//! shared engine ([`crate::repository_trigger_test_notifications::emulator`]), every function
//! is created and every grant added through Lambda's own API, and what the trigger test
//! reports is read off the CodeCommit answer.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::time::Instant;

use crate::repository_lifecycle::{ok, REGION};
use crate::repository_trigger_test_notifications::{
    emulator, function_arn, lambda, test_triggers, DELIVERY_DEADLINE, EXECUTION_ROLE,
    POLL_INTERVAL,
};

/// The `failureMessage` CodeCommit reports for a trigger whose destination it could not
/// reach: ONE fixed sentence, naming nothing of the request, because the service does not
/// tell the three conditions it covers apart — a destination it is not permitted to act on,
/// a destination whose encryption key it cannot use, and a destination that is not there.
pub(crate) const DESTINATION_INACCESSIBLE_MESSAGE: &str = "AWS CodeCommit does not have \
     access to the destination, the destination's KMS key or the destination does not exist.";

/// The service principal a repository trigger's delivery is made as, which is what a
/// destination's policy grants for the delivery to be permitted.
const CODECOMMIT_PRINCIPAL: &str = "codecommit.amazonaws.com";

/// The IAM action a delivery to a function destination performs on that function.
const INVOKE_FUNCTION_ACTION: &str = "lambda:InvokeFunction";

/// The ARN of the repository `name` in this account and Region: what a grant to this service
/// is scoped by (`aws:SourceArn`).
pub(crate) fn repository_arn(name: &str) -> String {
    format!(
        "arn:aws:codecommit:{REGION}:{}:{name}",
        engine::emulator_account_id()
    )
}

/// Add one statement to the resource-based policy of the function `function`, through
/// Lambda's own `AddPermission`.
///
/// `statement` carries the members that differ per case; the statement id is derived from the
/// function, so each function's grant is its own.
pub(crate) async fn add_permission(
    router: &MultiServiceRouter,
    function: &str,
    statement: &Value,
) {
    let mut body = statement.clone();
    body["StatementId"] = json!(format!("{function}-grant"));
    let (status, answered) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{function}/policy"),
        &body,
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: AddPermission on {function} must succeed, got {status} with {answered}"
    );
}

/// Grant this service the invocation of `function`, scoped to `source_arn` when one is given:
/// the permission an operator adds before relying on a repository trigger.
pub(crate) async fn grant_invoke(
    router: &MultiServiceRouter,
    function: &str,
    source_arn: Option<&str>,
) {
    let mut statement = json!({
        "Action": INVOKE_FUNCTION_ACTION,
        "Principal": CODECOMMIT_PRINCIPAL,
    });
    if let Some(source_arn) = source_arn {
        statement["SourceArn"] = json!(source_arn);
    }
    add_permission(router, function, &statement).await;
}

/// Create the function `name` through Lambda's own API, without waiting for it.
async fn create_function(router: &MultiServiceRouter, name: &str) {
    let (status, created) = lambda(
        router,
        "POST",
        "/2015-03-31/functions",
        &json!({
            "FunctionName": name,
            "Role": EXECUTION_ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": {"ZipFile": "cGFja2FnZQ=="},
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: CreateFunction({name}) must succeed, got {status} with {created}"
    );
}

/// Look at `name`'s configuration until Lambda reports it ready to be invoked.
///
/// A POLL LOOP, not a wait: it ends as soon as the function is `Active`, and
/// [`DELIVERY_DEADLINE`] is the generous bound that fails a function that never gets there.
async fn await_active(router: &MultiServiceRouter, name: &str) {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    loop {
        let (status, reported) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{name}/configuration"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            status, 200,
            "setup: GetFunctionConfiguration({name}) must succeed, got {status} with {reported}"
        );
        if reported["State"].as_str() == Some("Active") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: Lambda never reported {name} Active, last {reported}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One trigger named `name`, pointing at the function `function`, in scope for every event
/// and every branch.
fn trigger(name: &str, function: &str) -> Value {
    json!({
        "name": name,
        "destinationArn": function_arn(function),
        "events": ["all"],
        "branches": [],
    })
}

/// The `failureMessage` reported for the trigger `name`, or `None` when it was not reported
/// as a failure at all.
fn failure_of(failed: &[(String, String)], name: &str) -> Option<String> {
    failed
        .iter()
        .find(|(trigger, _)| trigger == name)
        .map(|(_, message)| message.clone())
}

/// Only a function whose own policy grants this service the invocation of it FOR THIS
/// REPOSITORY is reached; every other statement, and no statement at all, leaves the trigger
/// in `failedExecutions` with CodeCommit's fixed no-access sentence.
#[tokio::test]
async fn a_function_is_reached_only_when_its_policy_grants_this_service_the_invocation() {
    let router = emulator();
    let repository = "trigger-grants";
    ok(
        &router,
        "CreateRepository",
        &json!({ "repositoryName": repository }),
    )
    .await;
    let arn = repository_arn(repository);
    let elsewhere = repository_arn("another-repository");
    let every_repository = format!(
        "arn:aws:codecommit:{REGION}:{}:*",
        engine::emulator_account_id()
    );

    // (case, the function the trigger points at, the statement its policy carries, whether
    // the delivery is admitted)
    let rows: Vec<(&str, &str, Option<Value>, bool)> = vec![
        (
            "a grant to this service, scoped to this repository",
            "granted-this-repository",
            Some(json!({
                "Action": INVOKE_FUNCTION_ACTION,
                "Principal": CODECOMMIT_PRINCIPAL,
                "SourceArn": arn,
            })),
            true,
        ),
        (
            "a grant to this service, scoped to no resource at all",
            "granted-unscoped",
            Some(json!({
                "Action": INVOKE_FUNCTION_ACTION,
                "Principal": CODECOMMIT_PRINCIPAL,
            })),
            true,
        ),
        (
            "a grant whose scope is a wildcard this repository matches",
            "granted-by-wildcard",
            Some(json!({
                "Action": INVOKE_FUNCTION_ACTION,
                "Principal": CODECOMMIT_PRINCIPAL,
                "SourceArn": every_repository,
            })),
            true,
        ),
        (
            "a grant to this service of every Lambda action",
            "granted-every-action",
            Some(json!({
                "Action": "lambda:*",
                "Principal": CODECOMMIT_PRINCIPAL,
                "SourceArn": arn,
            })),
            true,
        ),
        (
            "a grant scoped to another repository",
            "withheld-other-repository",
            Some(json!({
                "Action": INVOKE_FUNCTION_ACTION,
                "Principal": CODECOMMIT_PRINCIPAL,
                "SourceArn": elsewhere,
            })),
            false,
        ),
        (
            "a grant of another action",
            "withheld-other-action",
            Some(json!({
                "Action": "lambda:GetFunction",
                "Principal": CODECOMMIT_PRINCIPAL,
                "SourceArn": arn,
            })),
            false,
        ),
        (
            "a grant to another service principal",
            "withheld-other-principal",
            Some(json!({
                "Action": INVOKE_FUNCTION_ACTION,
                "Principal": "sns.amazonaws.com",
                "SourceArn": arn,
            })),
            false,
        ),
        (
            "a function carrying no resource policy at all",
            "withheld-no-policy",
            None,
            false,
        ),
    ];

    // Every function is created first and then polled, so the activations run together
    // rather than one after another.
    for (_, function, _, _) in &rows {
        create_function(&router, function).await;
    }
    for (_, function, statement, _) in &rows {
        await_active(&router, function).await;
        if let Some(statement) = statement {
            add_permission(&router, function, statement).await;
        }
    }

    // One call, testing every row's trigger: each trigger is reported on its own, so the
    // two lists are a per-trigger report of the grant each destination holds. A destination
    // this account does not hold at all is tested beside them — the same sentence covers it.
    let mut submitted: Vec<Value> = rows
        .iter()
        .map(|(_, function, _, _)| trigger(function, function))
        .collect();
    submitted.push(json!({
        "name": "withheld-missing-function",
        "destinationArn": function_arn("never-created"),
        "events": ["all"],
        "branches": [],
    }));
    let (successful, failed) = test_triggers(&router, repository, &Value::Array(submitted)).await;

    let expected_successes: Vec<String> = rows
        .iter()
        .filter(|(_, _, _, admitted)| *admitted)
        .map(|(_, function, _, _)| (*function).to_string())
        .collect();
    assert_eq!(
        successful, expected_successes,
        "only the destinations whose policy grants this service the invocation are successful \
         executions, got {successful:?} with failures {failed:?}"
    );

    for (case, function, _, admitted) in &rows {
        let reported = failure_of(&failed, function);
        if *admitted {
            assert_eq!(
                reported, None,
                "case {case:?}: an admitted destination is no failed execution, got {reported:?}"
            );
            continue;
        }
        assert_eq!(
            reported.as_deref(),
            Some(DESTINATION_INACCESSIBLE_MESSAGE),
            "case {case:?}: a destination this service may not reach is reported with \
             CodeCommit's fixed sentence, got {reported:?}"
        );
    }
    let missing = failure_of(&failed, "withheld-missing-function");
    assert_eq!(
        missing.as_deref(),
        Some(DESTINATION_INACCESSIBLE_MESSAGE),
        "case \"a destination no account holds\": the same fixed sentence covers a destination \
         that does not exist, got {missing:?}"
    );
    assert_eq!(
        failed.len(),
        rows.iter().filter(|(_, _, _, admitted)| !*admitted).count() + 1,
        "every trigger that did not run is reported exactly once, got {failed:?}"
    );
}

/// The grant is read on EVERY delivery: two identical triggers differ only in the policy
/// their functions carry, and adding the missing grant makes the identical test succeed.
#[tokio::test]
async fn a_grant_added_after_a_failed_test_makes_the_identical_test_succeed() {
    let router = emulator();
    let repository = "trigger-grant-then-retest";
    ok(
        &router,
        "CreateRepository",
        &json!({ "repositoryName": repository }),
    )
    .await;
    let arn = repository_arn(repository);
    for function in ["granted", "withheld"] {
        create_function(&router, function).await;
    }
    for function in ["granted", "withheld"] {
        await_active(&router, function).await;
    }
    grant_invoke(&router, "granted", Some(&arn)).await;

    // The ungranted function carries no resource-based policy at all, which is what its own
    // service answers for a read of one.
    let (status, answered) = lambda(
        &router,
        "GET",
        "/2015-03-31/functions/withheld/policy",
        &Value::Null,
    )
    .await;
    assert_eq!(
        status, 404,
        "a function carrying no resource policy has none to report, got {status} with {answered}"
    );
    assert_eq!(
        answered["Message"].as_str(),
        Some("The resource you requested does not exist."),
        "the read of a policy that is not there is refused in Lambda's own sentence, got \
         {answered}"
    );

    let submitted = json!([trigger("granted", "granted"), trigger("withheld", "withheld")]);
    let (successful, failed) = test_triggers(&router, repository, &submitted).await;
    assert_eq!(
        successful,
        vec!["granted".to_string()],
        "only the granted twin is a successful execution, got {successful:?} with {failed:?}"
    );
    assert_eq!(
        failed,
        vec![(
            "withheld".to_string(),
            DESTINATION_INACCESSIBLE_MESSAGE.to_string()
        )],
        "the twin whose function grants this service nothing is the one failed execution, got \
         {failed:?}"
    );

    // The repair: the same permission on the second function, and the IDENTICAL call.
    grant_invoke(&router, "withheld", Some(&arn)).await;
    let (successful, failed) = test_triggers(&router, repository, &submitted).await;
    assert_eq!(
        (successful.as_slice(), failed.as_slice()),
        (
            &["granted".to_string(), "withheld".to_string()][..],
            &[][..]
        ),
        "once both functions grant the invocation, both triggers run, got {successful:?} with \
         {failed:?}"
    );
}
