// SPDX-License-Identifier: CC0-1.0

//! The NAME a plan another execution SUPERSEDED was created under, end to end over the
//! awsQuery wire.
//!
//! RULE under test: **once a change set of a stack is executed, the stack's other outstanding
//! plans are no longer change sets associated with it, so the `ChangeSetName` each was created
//! under names nothing of that stack any more** — "when you execute a change set,
//! CloudFormation deletes all other change sets associated with the stack because they aren't
//! valid for the updated stack" (`ExecuteChangeSet`'s own documentation). A request naming such
//! a plan by that name is answered the modelled `ChangeSetNotFound` carrying the value it
//! passed, a NEW plan may be created under that name, and the superseded RECORD itself stays
//! addressable by the ARN CloudFormation minted for it — where it reads back in the `OBSOLETE`
//! the model publishes for exactly this state and an execution of it is refused
//! `InvalidChangeSetStatus` on that status.
//!
//! The rows differ along what the rule generalises over: HOW MANY plans one execution
//! supersedes (one, two), WHICH operation names the superseded plan (`DescribeChangeSet` and
//! `ExecuteChangeSet`) and WHICH of the two values `StackName` accepts the name is given beside
//! (the stack's name, the stack's id).
//!
//! `executed_change_set_obsoletes_siblings.rs` asserts what becomes of the RECORD, and
//! `obsolete_change_set_plan_is_never_applied.rs` that its plan is never applied; this suite is
//! about the name.
//!
//! Nothing here waits out a span: the transitions this store owes are made due and materialised
//! by a read ([`crate::change_set_lifecycle::settle_the_store`]).

use service_com_amazonaws_cloudformation_cloudformation::state::{execution_status, status};
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_lifecycle::{
    create_change_set, describe_change_set, execute_change_set, settle_the_store,
};
use crate::harness::{call, create_stack, member, refusal, router_with_engine, xml_text};
use crate::stack_lifecycle::describe_stack;

/// The template the stack is created with, and so the one in force when the plans below are
/// computed.
const IN_FORCE: &str = r#"{"Resources":{"A":{"Type":"AWS::SNS::Topic"}}}"#;

/// A template that declares the stack's topic and one more under `logical_id`, which is a
/// change against [`IN_FORCE`].
fn adding(logical_id: &str) -> String {
    format!(
        r#"{{"Resources":{{"A":{{"Type":"AWS::SNS::Topic"}},"{logical_id}":{{"Type":"AWS::SNS::Topic"}}}}}}"#
    )
}

/// One row: the stack, the plans outstanding on it, and which of them is executed.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The `(change set name, the logical id its plan adds)` pairs, in creation order.
    plans: &'static [(&'static str, &'static str)],
    /// The index in `plans` of the one this row EXECUTES; every other plan is superseded.
    executes: usize,
}

const ROWS: &[Row] = &[
    Row {
        case: "one plan superseded by the execution of another",
        stack: "superseded-name-one",
        plans: &[("stale-note", "B"), ("applied-note", "C")],
        executes: 1,
    },
    Row {
        case: "two plans superseded by the execution of a third",
        stack: "superseded-name-two",
        plans: &[("first-note", "D"), ("applied-note", "E"), ("last-note", "F")],
        executes: 1,
    },
];

/// Create one UPDATE plan and answer the ARN `CreateChangeSet` reports for it.
async fn plan(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    change_set: &str,
    template: &str,
) -> String {
    let (code, body) = create_change_set(
        router,
        stack,
        change_set,
        &[
            member("ChangeSetType", "UPDATE"),
            member("TemplateBody", template),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected the plan {change_set} to be created, got {code} {body}"
    );
    xml_text(&body, "Id").unwrap_or_default()
}

/// The stack's id, which is the other value `StackName` accepts beside its name.
async fn stack_id(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let (code, body) = describe_stack(router, stack).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected the stack to be describable, got {code} {body}"
    );
    xml_text(&body, "StackId").unwrap_or_default()
}

/// The `StackStatus` the stack reports now.
async fn reported_status(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let (code, body) = describe_stack(router, stack).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected the stack to be describable, got {code} {body}"
    );
    xml_text(&body, "StackStatus").unwrap_or_default()
}

/// Assert that `named` addresses no change set of the stack: the modelled `ChangeSetNotFound`,
/// carrying the value the request passed.
fn assert_names_nothing(case: &str, what: &str, answered: (u16, String), named: &str) {
    let expected = format!("ChangeSet [{named}] does not exist");
    assert_eq!(
        (answered.0, refusal(&answered.1)),
        (404, ("ChangeSetNotFound".to_string(), expected.clone())),
        "case {case:?}: expected {what} naming {named:?} to be answered {expected:?}, got {} {}",
        answered.0,
        answered.1
    );
}

#[tokio::test]
async fn the_name_of_a_superseded_plan_names_nothing_while_its_arn_still_does() {
    let (router, engine) = router_with_engine();
    for row in ROWS {
        let case = row.case;
        let (code, body) = create_stack(&router, row.stack, IN_FORCE, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected the stack to be created, got {code} {body}"
        );
        settle_the_store(&router, &engine).await;
        let id = stack_id(&router, case, row.stack).await;

        // Every plan is outstanding, computed against the revision in force.
        let mut arns = Vec::new();
        for (change_set, adds) in row.plans {
            arns.push(plan(&router, case, row.stack, change_set, &adding(adds)).await);
        }
        settle_the_store(&router, &engine).await;

        // ONE of them is executed.
        let (executed_name, _) = row.plans[row.executes];
        let (code, body) = execute_change_set(&router, executed_name, Some(row.stack)).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected the plan {executed_name} to execute, got {code} {body}"
        );
        settle_the_store(&router, &engine).await;
        let settled = reported_status(&router, case, row.stack).await;
        assert_eq!(
            settled,
            status::UPDATE_COMPLETE,
            "case {case:?}: expected the executed plan to update the stack, got {settled:?}"
        );

        for (index, (superseded, _)) in row.plans.iter().enumerate() {
            if index == row.executes {
                continue;
            }
            // The NAME names nothing of the stack any more, whichever value `StackName`
            // carries and whichever operation asks.
            for (what, stack_named) in [
                ("DescribeChangeSet beside the stack name", row.stack),
                ("DescribeChangeSet beside the stack id", id.as_str()),
            ] {
                let answered = describe_change_set(&router, superseded, Some(stack_named)).await;
                assert_names_nothing(case, what, answered, superseded);
            }
            for (what, stack_named) in [
                ("ExecuteChangeSet beside the stack name", row.stack),
                ("ExecuteChangeSet beside the stack id", id.as_str()),
            ] {
                let answered = execute_change_set(&router, superseded, Some(stack_named)).await;
                assert_names_nothing(case, what, answered, superseded);
            }

            // ...while the record itself stays addressable by its own ARN, in the status that
            // says nothing can execute it.
            let arn = &arns[index];
            let (code, body) = describe_change_set(&router, arn, None).await;
            assert_eq!(
                (code, xml_text(&body, "ExecutionStatus").unwrap_or_default()),
                (200, execution_status::OBSOLETE.to_string()),
                "case {case:?}: expected the superseded record to read back {:?} by its ARN, got \
                 {code} {body}",
                execution_status::OBSOLETE
            );
            let expected = format!(
                "ChangeSet [{arn}] cannot be executed in its current execution status of [{}]",
                execution_status::OBSOLETE
            );
            let (code, body) = execute_change_set(&router, arn, None).await;
            assert_eq!(
                (code, refusal(&body)),
                (
                    400,
                    ("InvalidChangeSetStatus".to_string(), expected.clone())
                ),
                "case {case:?}: expected the execution of the superseded record to be refused \
                 {expected:?}, got {code} {body}"
            );
        }

        // Nothing those refused calls named was applied: the stack still carries the revision
        // the executed plan left.
        let settled = reported_status(&router, case, row.stack).await;
        assert_eq!(
            settled,
            status::UPDATE_COMPLETE,
            "case {case:?}: expected the refused calls to leave the stack alone, got {settled:?}"
        );

        // ...and the freed name takes a NEW plan, which is a plan of its own — another ARN —
        // and executes like any other.
        let (superseded_name, _) = row.plans[(row.executes + 1) % row.plans.len()];
        let reused = plan(
            &router,
            case,
            row.stack,
            superseded_name,
            &adding("Reused"),
        )
        .await;
        assert!(
            !reused.is_empty() && !arns.contains(&reused),
            "case {case:?}: expected the plan created under the freed name {superseded_name:?} to \
             be a record of its own, got {reused:?} among {arns:?}"
        );
        settle_the_store(&router, &engine).await;
        let (code, body) = execute_change_set(&router, superseded_name, Some(row.stack)).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected the plan created under the freed name to execute, got \
             {code} {body}"
        );
        settle_the_store(&router, &engine).await;
        let settled = reported_status(&router, case, row.stack).await;
        assert_eq!(
            settled,
            status::UPDATE_COMPLETE,
            "case {case:?}: expected the re-used name's plan to update the stack, got \
             {settled:?}"
        );
        let (code, body) = call(
            &router,
            "DescribeStackResource",
            &[
                member("StackName", row.stack),
                member("LogicalResourceId", "Reused"),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected the re-used name's plan to have added its resource, got \
             {code} {body}"
        );
    }
}
