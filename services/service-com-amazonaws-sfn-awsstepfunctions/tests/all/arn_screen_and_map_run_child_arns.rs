// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHEN this service judges an ARN, WHICH ARNs it reports, and
//! which `Task` state `Resource` values it will create a state machine for — driven over
//! this service's own wire protocol (`awsJson1_0`, `POST /` with `X-Amz-Target:
//! AWSStepFunctions.<Operation>`) through the production `MultiServiceRouter`, so what is
//! asserted is what a signed AWS SDK request observes.
//!
//! The rules under test:
//!
//! 1. the member an operation addresses an EXECUTION by is read as an ARN BEFORE the
//!    modelled constraints of the request it sits in — so long as the value IS an ARN: a
//!    value carrying the ARN prefix whose SHAPE is not that of an ARN of this service is
//!    the modelled `InvalidArn` whatever bound the same value also falls outside of, and
//!    the diagnosis is the one the ARN reading states — `Resource path not valid: <the
//!    submitted ARN>` for a resource path the type it names does not write. A value that IS
//!    well shaped and only breaks a bound keeps the constraint refusal, the REGION it names
//!    included: which region an ARN belongs to is asked once the request has reached the
//!    handler — and so does a value carrying no ARN prefix at all, which is no ARN to
//!    screen. Every OTHER ARN member of this service is subject to the constraint walk
//!    first, so a value of it outside a modelled bound is reported by that bound even where
//!    it is a malformed ARN, and its ARN is read by the handler once the walk lets the
//!    request through;
//! 2. a `Task` state's `Resource` of the AWS SDK integration family must name an API that
//!    family publishes — a service AWS publishes an SDK under that name, an action spelled
//!    as an SDK operation, and (for a service whose APIs the tree states) an action that
//!    service's model declares — or the definition is refused at create time with the
//!    modelled `InvalidDefinition`; a service this emulator carries no model for is still
//!    a service, so a definition naming one is created;
//! 3. a refusal that reports a state machine MISSING names that state machine's own ARN:
//!    a listing scoped by a version or alias ARN resolves to the state machine the
//!    reference belongs to, so the ARN it quotes is the UNQUALIFIED one;
//! 4. a Map Run's CHILD workflow execution is named by the ARN of the workflow type it
//!    ran as, carrying the `Map` state's label beside the state machine's name: an
//!    `express` ARN with the run's own id after the execution's name for an EXPRESS child
//!    and an `execution` ARN for a STANDARD one — and the state machine the listing names
//!    for one is the child state machine the Map Run executed, which is the labeled ARN.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `string`, `error_code`)
//! is the one `state_machine_lifecycle` builds and the Map Run reader is
//! `map_run_child_state_machine`'s; `tests/all/main.rs` picks this file up, so both are
//! reached through `crate::<suite>`.

use serde_json::{json, Value};

use crate::map_run_child_state_machine::map_runs_once_settled;
use crate::state_machine_lifecycle::{
    create_machine, error_code, string, Emulator, ACCOUNT, HELLO_DEFINITION, REGION, ROLE_ARN,
};

/// The modelled maximum of the `Arn` shape every ARN member of this service targets
/// (`smithy_query(query="operation",operation="DescribeStateMachineForExecution")`
/// reports `executionArn` as `Arn`, `@length` 1..256), which is the bound a value has to
/// pass to be refused for its length.
const MAX_ARN_CHARS: usize = 256;

/// The error code the ARN reading refuses with, and the one the modelled constraint walk
/// refuses with: a client branches on these, so each row says which it expects.
const INVALID_ARN: &str = "InvalidArn";
/// See [`INVALID_ARN`].
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The `message` member of a response body.
fn message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// `text` repeated until the whole value is longer than the modelled maximum: what makes
/// a row's ARN break the `@length` bound as well as the ARN rule.
fn past_the_bound(prefix: &str, text: &str) -> String {
    let mut padded = text.to_string();
    while prefix.len() + padded.len() <= MAX_ARN_CHARS {
        padded.push_str(text);
    }
    padded
}

// ---------------------------------------------------------------------------
// Rule 1: the ARN is read before the bound
// ---------------------------------------------------------------------------

/// A value in the EXECUTION member that is an ARN and is both outside the modelled
/// `@length` bound and malformed as an ARN of this service is the ARN refusal, with the
/// diagnosis the ARN reading states; a value that is a well-formed ARN and only too long,
/// and one that is no ARN at all, keep the constraint refusal — and so does a malformed,
/// over-long ARN in a member that addresses anything else.
///
/// The rows differ along WHICH component of the ARN is wrong (the resource path, the
/// prefix, the service, the region), along the operation and the member the value sits
/// in, and along whether the value is over the bound at all — the same malformed ARN
/// under the bound reaches the handler's own reading, which must state the same sentence.
#[tokio::test]
async fn an_arn_is_read_before_the_modelled_bound() {
    let emulator = Emulator::new();
    create_machine(&emulator, "screened", HELLO_DEFINITION).await;
    let prefix = format!("arn:aws:states:{REGION}:{ACCOUNT}");
    let long_name = past_the_bound(&format!("{prefix}:execution:"), "execution-arn-probe-");

    // (case, the value, the expected code, the expected message) for an `executionArn`.
    let rows: Vec<(&str, String, &str, String)> = vec![
        (
            "an over-long execution ARN whose resource path names no execution",
            format!("{prefix}:execution:{long_name}"),
            INVALID_ARN,
            format!("Invalid Arn: 'Resource path not valid: {prefix}:execution:{long_name}'"),
        ),
        (
            // The recorded shape: the region field is empty AND the resource path names
            // no execution, and what the service reports is the PATH.
            "an over-long execution ARN with no region and no execution name",
            format!("arn:aws:states::{ACCOUNT}:execution:{long_name}"),
            INVALID_ARN,
            format!(
                "Invalid Arn: 'Resource path not valid: arn:aws:states::{ACCOUNT}:execution:\
                 {long_name}'"
            ),
        ),
        (
            "the same malformed execution ARN inside the bound",
            format!("{prefix}:execution:screened"),
            INVALID_ARN,
            format!("Invalid Arn: 'Resource path not valid: {prefix}:execution:screened'"),
        ),
        (
            // No ARN prefix at all: there is no ARN to diagnose, so the bound the value
            // breaks is the whole answer — the reading the recorded over-long `mapRunArn`
            // and `stateMachineArn` values show.
            "an over-long value that is not an ARN at all",
            past_the_bound("", "not-an-arn-"),
            VALIDATION_EXCEPTION,
            String::new(),
        ),
        (
            // The same value INSIDE the bound breaks no constraint, so it reaches the
            // handler's own reader, which states the prefix diagnosis.
            "a value that is not an ARN at all, inside the bound",
            "not-an-arn".to_string(),
            INVALID_ARN,
            "Invalid Arn: 'Invalid ARN prefix: not-an-arn'".to_string(),
        ),
        (
            "an over-long ARN of another service",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{long_name}"),
            INVALID_ARN,
            "Invalid Arn: 'Invalid ARN service: lambda, expected states'".to_string(),
        ),
        (
            // The region is NOT part of the screen: an ARN that is well SHAPED and names
            // another region is over the bound first, which is what the service reports.
            "an over-long, well-shaped execution ARN of another region",
            format!("arn:aws:states:eu-west-1:{ACCOUNT}:execution:screened:{long_name}"),
            VALIDATION_EXCEPTION,
            String::new(),
        ),
        (
            "a well-shaped execution ARN of another region inside the bound",
            format!("arn:aws:states:eu-west-1:{ACCOUNT}:execution:screened:run-1"),
            INVALID_ARN,
            format!(
                "Invalid Arn: 'Expected the ARN arn:aws:states:eu-west-1:{ACCOUNT}:execution:\
                 screened:run-1 to be within region ({REGION}).'"
            ),
        ),
        (
            // The control: the ARN is well formed, so the bound it breaks is what the
            // refusal is about.
            "an over-long execution ARN that is well formed",
            format!("{prefix}:execution:screened:{long_name}"),
            VALIDATION_EXCEPTION,
            String::new(),
        ),
    ];

    // Every operation that reads an `executionArn` and reports on it.
    let operations = [
        "DescribeStateMachineForExecution",
        "DescribeExecution",
        "StopExecution",
        "ListMapRuns",
    ];

    for (case, value, code, expected) in &rows {
        for operation in operations {
            let (status, body) = emulator
                .call(operation, &json!({ "executionArn": value }))
                .await;
            let answered = error_code(&body);
            assert_eq!(
                (status, answered.as_str()),
                (400, *code),
                "case {case:?} on {operation}: expected 400 {code}, got {status} {answered} \
                 with body {body:?}"
            );
            let stated = message(&body);
            match expected.is_empty() {
                // The constraint refusal's own envelope is `error_messages`' suite; what
                // this row pins is that the refusal is about the BOUND and names the
                // member it was measured on.
                true => assert!(
                    stated.contains("failed to satisfy constraint")
                        && stated.contains("executionArn"),
                    "case {case:?} on {operation}: expected the constraint clause for the \
                     member, got {stated:?}"
                ),
                false => assert_eq!(
                    &stated, expected,
                    "case {case:?} on {operation}: expected {expected:?}, got {stated:?}"
                ),
            }
        }
    }

    // And the counterpart on a `stateMachineArn`, which is no execution member: the
    // constraint walk is what runs first there, so the same malformed-and-over-long ARN is
    // reported by the bound it broke, while INSIDE the bound it reaches the handler's own
    // reader and earns the ARN diagnosis.
    let empty_name = format!("{prefix}:stateMachine:");
    for operation in ["DescribeStateMachine", "ListExecutions", "StartExecution"] {
        let value = format!("{empty_name}{}", past_the_bound(&empty_name, ":"));
        let (status, body) = emulator
            .call(operation, &json!({ "stateMachineArn": &value }))
            .await;
        let answered = error_code(&body);
        let stated = message(&body);
        let clause = format!(
            "1 validation error detected: Value '{value}' at 'stateMachineArn' failed to satisfy \
             constraint: Member must have length less than or equal to {MAX_ARN_CHARS}"
        );
        assert_eq!(
            (status, answered.as_str(), stated.as_str()),
            (400, VALIDATION_EXCEPTION, clause.as_str()),
            "case {value:?} on {operation}: expected the constraint refusal {clause:?}, got \
             {status} {answered} with body {body:?}"
        );

        let inside = format!("{empty_name}:");
        let (status, body) = emulator
            .call(operation, &json!({ "stateMachineArn": &inside }))
            .await;
        let answered = error_code(&body);
        let stated = message(&body);
        assert_eq!(
            (status, answered.as_str(), stated.as_str()),
            (
                400,
                INVALID_ARN,
                format!("Invalid Arn: 'Resource path not valid: {inside}'").as_str()
            ),
            "case {inside:?} on {operation}: expected the ARN refusal, got {status} {answered} \
             with body {body:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 2: an AWS SDK integration names an API that family publishes
// ---------------------------------------------------------------------------

/// A definition whose single `Task` state names `resource`.
fn calling(resource: &str) -> String {
    json!({
        "StartAt": "StateName",
        "States": {
            "StateName": { "Type": "Task", "Resource": resource, "End": true },
        },
    })
    .to_string()
}

/// The sentence a create states for a `Resource` whose AWS SDK pair names no API.
fn not_recognized(resource: &str, state: &str) -> String {
    format!(
        "Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: The resource provided \
         {resource} is not recognized. The value is not a valid resource ARN, or the resource is \
         not available in this region. at /States/{state}/Resource'"
    )
}

/// A `Task` state whose `Resource` names no API of the AWS SDK integration family is
/// refused at create time, and one that names an API of it is created.
///
/// The rows differ along WHAT is not an API: an action a listed service's model does not
/// declare, an action spelled as no SDK spells one, a service no AWS SDK publishes under
/// that name, and a service named by its ARN namespace instead of by the name the SDKs
/// give it. The accepted rows differ along what makes a pair an API: an action of a
/// service whose APIs the tree states, an action of a service it states none for, an
/// action of a service this emulator carries no model for at all (nothing is claimed
/// about either), an action this emulator makes no call for (the catalogue is not the
/// language), and an integration PATTERN written after the action.
#[tokio::test]
async fn a_task_resource_of_the_aws_sdk_family_must_name_an_api_of_it() {
    let emulator = Emulator::new();

    // (case, the Resource the definition names)
    let refused: Vec<(&str, &str)> = vec![
        (
            "an action the named service's model does not declare",
            "arn:aws:states:::aws-sdk:sqs:noSuchOperation",
        ),
        (
            "another listed service's action",
            "arn:aws:states:::aws-sdk:sqs:putItem",
        ),
        (
            "an action in the model's own upper camel case",
            "arn:aws:states:::aws-sdk:dynamodb:PutItem",
        ),
        (
            "a service no AWS SDK names that way",
            "arn:aws:states:::aws-sdk:noSuchService:listThings",
        ),
        (
            "a service named by its ARN namespace instead of its SDK id",
            "arn:aws:states:::aws-sdk:states:listStateMachines",
        ),
    ];

    for (index, (case, resource)) in refused.iter().enumerate() {
        let (status, body) = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": format!("sdk-refused-{index}"),
                    "definition": calling(resource),
                    "roleArn": ROLE_ARN,
                }),
            )
            .await;
        let code = error_code(&body);
        let stated = message(&body);
        assert_eq!(
            (status, code.as_str(), stated.as_str()),
            (
                400,
                "InvalidDefinition",
                not_recognized(resource, "StateName").as_str()
            ),
            "case {case:?}: expected the definition to be refused, got {status} {code} with \
             body {body:?}"
        );
        // And nothing was created for it: the refusal is the whole answer.
        let (status, body) = emulator
            .call(
                "DescribeStateMachine",
                &json!({
                    "stateMachineArn":
                        format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:sdk-refused-{index}"),
                }),
            )
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "StateMachineDoesNotExist"),
            "case {case:?}: a refused create leaves no state machine, got {status} with {body:?}"
        );
    }

    // (case, a Resource the family does publish)
    let accepted: Vec<(&str, &str)> = vec![
        (
            "an action of a service whose APIs the tree states",
            "arn:aws:states:::aws-sdk:sqs:sendMessage",
        ),
        (
            "an action no request of this emulator's is bound for",
            "arn:aws:states:::aws-sdk:s3:getObjectTorrent",
        ),
        (
            "an action of a service the tree states no APIs for",
            "arn:aws:states:::aws-sdk:ecr:describeImages",
        ),
        (
            "an action of a service this emulator carries no model for",
            "arn:aws:states:::aws-sdk:qldb:listLedgers",
        ),
        (
            "an action with an integration pattern after it",
            "arn:aws:states:::aws-sdk:lambda:invoke.waitForTaskToken",
        ),
        (
            "the optimized family, which names no AWS SDK service",
            "arn:aws:states:::dynamodb:putItem",
        ),
    ];

    for (index, (case, resource)) in accepted.iter().enumerate() {
        let name = format!("sdk-accepted-{index}");
        let created = emulator
            .ok(
                "CreateStateMachine",
                &json!({
                    "name": &name,
                    "definition": calling(resource),
                    "roleArn": ROLE_ARN,
                }),
            )
            .await;
        assert_eq!(
            string(&created, "stateMachineArn"),
            format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:{name}"),
            "case {case:?}: expected the state machine to be created, got {created:?}"
        );
        // Read back through the implemented describe: the definition the create took is
        // the one the record holds.
        let described = emulator
            .ok(
                "DescribeStateMachine",
                &json!({ "stateMachineArn": string(&created, "stateMachineArn") }),
            )
            .await;
        assert_eq!(
            string(&described, "definition"),
            calling(resource),
            "case {case:?}: the created definition reads back, got {described:?}"
        );
    }

    // The same rule on an UPDATE, which validates the definition it is given exactly as
    // a create does.
    let (status, body) = emulator
        .call(
            "UpdateStateMachine",
            &json!({
                "stateMachineArn":
                    format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:sdk-accepted-0"),
                "definition": calling("arn:aws:states:::aws-sdk:sqs:noSuchOperation"),
                "roleArn": ROLE_ARN,
            }),
        )
        .await;
    assert_eq!(
        (status, error_code(&body).as_str(), message(&body).as_str()),
        (
            400,
            "InvalidDefinition",
            not_recognized("arn:aws:states:::aws-sdk:sqs:noSuchOperation", "StateName").as_str()
        ),
        "an update is judged by the same rule, got {status} with {body:?}"
    );
}

// ---------------------------------------------------------------------------
// Rule 3: a refusal names the resource it reports missing
// ---------------------------------------------------------------------------

/// `ListExecutions` for a state machine that does not exist names that state machine's
/// own ARN, whatever qualifier the caller appended.
///
/// The rows differ along the qualifier's FORM — an alias name, a version number, none at
/// all — because what the refusal reports is the state machine the reference belongs to
/// and not the reference.
#[tokio::test]
async fn a_listing_of_an_absent_state_machine_names_the_state_machine() {
    let emulator = Emulator::new();
    // One state machine that DOES exist, so the refusals below are the absent one.
    let present = create_machine(&emulator, "listed-present", HELLO_DEFINITION).await;
    let absent = format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:listed-absent");

    for (case, arn) in [
        ("an unqualified ARN", absent.clone()),
        ("an alias name", format!("{absent}:live")),
        ("another alias name", format!("{absent}:PROD")),
        ("a version number", format!("{absent}:1")),
        ("a version number nothing could have published", format!("{absent}:4242")),
    ] {
        let (status, body) = emulator
            .call("ListExecutions", &json!({ "stateMachineArn": &arn }))
            .await;
        let code = error_code(&body);
        let stated = message(&body);
        assert_eq!(
            (status, code.as_str(), stated.as_str()),
            (
                400,
                "StateMachineDoesNotExist",
                format!("State Machine Does Not Exist: '{absent}'").as_str()
            ),
            "case {case:?}: expected the state machine's own ARN in the refusal, got {status} \
             {code} with body {body:?}"
        );
    }

    // The control: a qualifier of a state machine that DOES exist is a SCOPE of its
    // listing, which is an empty page rather than a refusal.
    for case in ["live", "1"] {
        let listed = emulator
            .ok(
                "ListExecutions",
                &json!({ "stateMachineArn": format!("{present}:{case}") }),
            )
            .await;
        assert_eq!(
            listed
                .get("executions")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(0),
            "case {case:?}: expected an empty page for a reference nothing started, got \
             {listed:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 4: a Map Run's children are named by the type they ran as
// ---------------------------------------------------------------------------

/// A Distributed Map over two items whose processor runs its children as
/// `execution_type` (`None` for a processor that names none).
fn distributed(execution_type: Option<&str>) -> String {
    let config = match execution_type {
        Some(execution_type) => {
            json!({ "Mode": "DISTRIBUTED", "ExecutionType": execution_type })
        }
        None => json!({ "Mode": "DISTRIBUTED" }),
    };
    json!({
        "StartAt": "M",
        "States": {
            "M": {
                "Type": "Map",
                "Items": [1, 2],
                "ItemProcessor": {
                    "ProcessorConfig": config,
                    "StartAt": "P",
                    "States": { "P": { "Type": "Pass", "End": true } },
                },
                "End": true,
            },
        },
    })
    .to_string()
}

/// The child workflow executions of a Map Run are named by the ARN of the workflow type
/// they ran as, and the state machine the listing names for one is the child state
/// machine that Map Run executed.
///
/// The rows differ along the `ExecutionType` the processor names — EXPRESS, STANDARD, and
/// none at all (which is the parent state machine's own type) — because that is what the
/// resource type and the field count of a child's ARN are read from.
#[tokio::test]
async fn a_map_run_child_is_named_by_the_workflow_type_it_ran_as() {
    let emulator = Emulator::new();

    // (case, the ExecutionType the processor names, the resource type its children's
    // ARNs carry, how many fields follow the labeled state machine name)
    let rows: Vec<(&str, Option<&str>, &str, usize)> = vec![
        ("EXPRESS children", Some("EXPRESS"), "express", 2),
        ("STANDARD children", Some("STANDARD"), "execution", 1),
        ("a processor naming no ExecutionType", None, "execution", 1),
    ];

    // Every row is started first and read afterwards, so each row's own wait finds the
    // outcomes the clock owed all of them.
    let mut started = Vec::with_capacity(rows.len());
    for (index, (_case, execution_type, _resource, _fields)) in rows.iter().enumerate() {
        let name = format!("child-arns-{index}");
        let machine = create_machine(&emulator, &name, &distributed(*execution_type)).await;
        let execution = crate::state_machine_lifecycle::start_execution(
            &emulator, &machine, "only", "{}",
        )
        .await;
        started.push((name, machine, execution));
    }

    for ((case, _execution_type, resource, fields), (name, machine, execution)) in
        rows.iter().zip(&started)
    {
        let runs = map_runs_once_settled(&emulator, case, execution, 1).await;
        let map_run_arn = string(&runs[0], "mapRunArn");
        // The label the Map Run's own ARN carries is the label every ARN of its children
        // carries: it identifies the `Map` state they ran on.
        let label = crate::state_machine_lifecycle::map_run_label(case, &map_run_arn);
        let listed = emulator
            .ok("ListExecutions", &json!({ "mapRunArn": &map_run_arn }))
            .await;
        let children = listed
            .get("executions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected executions in {listed:?}"));
        assert_eq!(
            children.len(),
            2,
            "case {case:?}: one child per item, got {listed:?}"
        );
        for child in &children {
            // The state machine the child RAN is the one the Map Run executed, which is
            // the state machine's ARN with the Map state's label after it.
            assert_eq!(
                string(child, "stateMachineArn"),
                format!("{machine}/{label}"),
                "case {case:?}: expected the labeled state machine, got {child:?}"
            );
            let arn = string(child, "executionArn");
            let opening = format!("arn:aws:states:{REGION}:{ACCOUNT}:{resource}:{name}/{label}:");
            let written = arn.strip_prefix(&opening).unwrap_or_else(|| {
                panic!("case {case:?}: expected a child ARN under {opening:?}, got {arn:?}")
            });
            let names: Vec<&str> = written.split(':').collect();
            assert_eq!(
                names.len(),
                *fields,
                "case {case:?}: expected {fields} field(s) after {opening:?}, got {arn:?}"
            );
            assert!(
                names.iter().all(|field| !field.is_empty()),
                "case {case:?}: every field of a child's ARN names something, got {arn:?}"
            );
            // The first of them is the execution's own name, which the listing reports
            // beside the ARN.
            assert_eq!(
                names[0],
                string(child, "name"),
                "case {case:?}: a child's ARN carries its own name, got {child:?}"
            );
            // The ARN reads back: "executions of an EXPRESS state machine aren't
            // supported by DescribeExecution unless a Map Run dispatched them", and these
            // were, so every child answers for itself under the ARN it was listed as.
            let described = emulator
                .ok("DescribeExecution", &json!({ "executionArn": &arn }))
                .await;
            assert_eq!(
                (
                    string(&described, "executionArn"),
                    described.get("mapRunArn").and_then(Value::as_str),
                ),
                (arn.clone(), Some(map_run_arn.as_str())),
                "case {case:?}: the child reads back under its own ARN, got {described:?}"
            );
        }
    }
}
