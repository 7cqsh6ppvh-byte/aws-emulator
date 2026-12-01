// SPDX-License-Identifier: CC0-1.0

//! WHO an Automation step's own Amazon Web Services calls are made by: the session Systems
//! Manager Automation opens on the execution's `AutomationAssumeRole`, and the caller itself
//! where the execution has no such role.
//!
//! RULE under test: **a runbook step that runs under `AutomationAssumeRole` acts as an
//! assumed-role session of that role whose SESSION NAME is the fixed prefix `Automation-`
//! followed by the execution's own `AutomationExecutionId`, so a parameter the step writes
//! records `arn:aws:sts::<account>:assumed-role/<role name>/Automation-<AutomationExecutionId>`
//! as its `LastModifiedUser`; a step whose execution declares no assume role acts as the
//! CALLER, and the write records the caller's own principal.**
//!
//! Why it matters beyond the ARN itself: the session name is how a client attributes a write to
//! an automation rather than to a human, and it is what `aws:PrincipalArn` conditions and audit
//! correlation are written against. A policy or query matching `*/Automation-*` matches nothing
//! when the prefix is missing, so automation-performed writes become indistinguishable from
//! direct ones.
//!
//! Every case goes through the front door: the runbook is registered with `CreateDocument`, the
//! role and its policy are made through IAM's own `awsQuery` operations, the execution is
//! started with `StartAutomationExecution`, and the writer is read back through
//! `DescribeParameters` — the metadata read a client checks a write's author with. The step's
//! write is decided against the ROLE's own identity-based policies, so the role carries the
//! grant for it; a role holding none would have its step fail rather than write.
//!
//! An automation is `Pending` until the service picks it up, so each case moves the clock to
//! that instant through this service's own state (`automation_step_actions::pick_up`) rather
//! than sleeping for it, and then reads the execution until it has come to rest.
//!
//! The rows differ along what the rule generalises over: whether the execution declares an
//! assume role at all, and WHICH execution runs under it — two runs of the same runbook and the
//! same role, whose sessions must therefore be named differently.

use std::sync::Arc;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_step_actions::{at_rest, one_step_runbook, pick_up, runbook, started, step, text};
use crate::just_in_time_node_access::{assumed_role, emulator_on};
use crate::parameter_store::{call, ACCOUNT};

/// The role the role-run rows act as. It carries the grant for the write its step makes,
/// because a write is decided against the identity-based policies in force on the principal
/// that makes it.
const ROLE: &str = "automation-session-writer";

/// The runbook every row starts: ONE `aws:executeAwsApi` step writing the parameter the start
/// names, under the execution's `AutomationAssumeRole` when it carries one.
const RUNBOOK: &str = "Automation-Session-Writer";

/// The policy the role carries: the write its step makes, on the parameters these rows write.
const ALLOW_THE_WRITE: &str = r#"{"Version":"2012-10-17","Statement":[
    {"Effect":"Allow","Action":"ssm:PutParameter","Resource":"*"}]}"#;

/// Register the runbook: one step calling `ssm:PutParameter` with the name the start supplies,
/// and `assumeRole` resolved from the runbook's own `AutomationAssumeRole` parameter — the
/// member every AWS-published Automation runbook declares. Its default is empty, which is a
/// runbook run that declares no role at all.
async fn register(router: &MultiServiceRouter) {
    let declared = json!({
        "name": "write",
        "action": "aws:executeAwsApi",
        "inputs": {
            "Service": "ssm",
            "Api": "PutParameter",
            "Name": "{{ Target }}",
            "Value": "written by the step",
            "Type": "String",
        },
    });
    let mut content = one_step_runbook(
        declared,
        Vec::new(),
        json!({
            "AutomationAssumeRole": { "type": "String", "default": "" },
            "Target": { "type": "String" },
        }),
    );
    content["assumeRole"] = json!("{{ AutomationAssumeRole }}");
    runbook(router, RUNBOOK, &content).await;
}

/// The `LastModifiedUser` `DescribeParameters` reports for `name`, read with the account's own
/// credential.
async fn writer(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, response) = call(
        router,
        "DescribeParameters",
        &json!({ "ParameterFilters": [{ "Key": "Name", "Values": [name] }] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeParameters to succeed, got {status} {response}"
    );
    let reported = response["Parameters"]
        .as_array()
        .and_then(|parameters| parameters.first())
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the step's write to be reported, got {response}")
        });
    text(&reported, "LastModifiedUser")
}

/// Start the runbook for `target`, under `assume_role` when one is given, let the clock reach
/// the pickup, and answer the execution's id once it has come to rest having written.
async fn run(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    target: &str,
    assume_role: Option<&str>,
) -> String {
    let mut parameters = json!({ "Target": [target] });
    if let Some(role_arn) = assume_role {
        parameters["AutomationAssumeRole"] = json!([role_arn]);
    }
    let id = started(
        router,
        case,
        &json!({ "DocumentName": RUNBOOK, "Parameters": parameters }),
    )
    .await;
    pick_up(engine);
    let execution = at_rest(router, case, &id).await;
    assert_eq!(
        text(&execution, "AutomationExecutionStatus"),
        "Success",
        "case {case:?}: expected the automation to reach Success, got {execution}"
    );
    let performed = step(&execution, "write");
    assert_eq!(
        text(&performed, "StepStatus"),
        "Success",
        "case {case:?}: expected the step's write to succeed, got {performed}"
    );
    id
}

/// RULE: the writer a role-run step records is a session of the execution's assume role named
/// `Automation-<AutomationExecutionId>`, and a run with no assume role records the caller.
#[tokio::test]
async fn an_automation_step_writes_as_a_session_named_for_its_execution() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(Arc::clone(&engine));
    register(&router).await;
    // The role the role-run rows act as. `assumed_role` creates it with its inline policy (and
    // assumes it once, which these rows do not use): the record the automation's own session is
    // minted from.
    assumed_role(&router, ROLE, Some(ALLOW_THE_WRITE)).await;
    let role_arn = format!("arn:aws:iam::{ACCOUNT}:role/{ROLE}");

    // The control: what a write made by the CALLER itself records, through this service's own
    // wire and with the same credential the rows' starts are signed with.
    let caller_target = "/automation-session/by-the-caller";
    let (status, body) = call(
        &router,
        "PutParameter",
        &json!({ "Name": caller_target, "Value": "written directly", "Type": "String" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the control write must succeed, got {status} {body}"
    );
    let caller = writer(&router, "the caller's own write", caller_target).await;

    // (case, the parameter this run writes, the assume role it runs under)
    let rows: Vec<(&str, &str, Option<&str>)> = vec![
        (
            "a step running under the assume role",
            "/automation-session/first-role-run",
            Some(role_arn.as_str()),
        ),
        (
            "a second run of the same runbook and role",
            "/automation-session/second-role-run",
            Some(role_arn.as_str()),
        ),
        (
            "a step whose execution declares no assume role",
            "/automation-session/no-role-run",
            None,
        ),
    ];

    let mut role_run_writers: Vec<String> = Vec::new();
    for (case, target, assume_role) in &rows {
        let id = run(&router, &engine, case, target, *assume_role).await;
        let recorded = writer(&router, case, target).await;
        match assume_role {
            Some(_) => {
                let expected =
                    format!("arn:aws:sts::{ACCOUNT}:assumed-role/{ROLE}/Automation-{id}");
                assert_eq!(
                    recorded, expected,
                    "case {case:?}: expected the write to record {expected:?}, got {recorded:?}"
                );
                role_run_writers.push(recorded);
            }
            // The step acted as the caller, so the write records exactly what the caller's own
            // write records — and nothing that looks like a session of the role.
            None => {
                assert_eq!(
                    recorded, caller,
                    "case {case:?}: expected the write to record the caller {caller:?}, got \
                     {recorded:?}"
                );
                assert!(
                    !recorded.contains(ROLE),
                    "case {case:?}: expected no session of the role, got {recorded:?}"
                );
            }
        }
    }

    // The session is named for the EXECUTION, so two runs of the same role are two writers: a
    // fixed name would have passed each row above while recording one identity.
    assert_eq!(
        role_run_writers.len(),
        2,
        "expected the two role runs to record a writer each, got {role_run_writers:?}"
    );
    assert_ne!(
        role_run_writers[0], role_run_writers[1],
        "expected each execution's own session name, got {role_run_writers:?}"
    );
}
