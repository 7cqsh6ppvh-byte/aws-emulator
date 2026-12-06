// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the EXTERNAL ID the assume of a `Task` state's own
//! `Credentials` role presents, driven over all three services' own wire protocols
//! through the production `MultiServiceRouter` with Step Functions, IAM and DynamoDB
//! mounted on ONE engine — the shape `core/router/src/lib.rs` mounts them in — so the
//! trust documents the assume is judged against are the ones IAM's own handlers wrote and
//! the far-end effect is read back through DynamoDB's own API.
//!
//! RULE: a `Task` state's `Credentials` carry an `ExternalId` beside the `RoleArn`, in
//! every form the state's query language writes a field in, and the assume of that role
//! presents one whether the state declares it or not: the value the state declared, or
//! the state machine's OWN ARN where it declared none. So the external id is a condition
//! key of that assume — a target role whose trust narrows `sts:ExternalId` to the value
//! presented is assumable and one narrowed to another value is not, and a declared value
//! REPLACES the default rather than adding to it — and a resolved value outside the bound
//! the token service's own `AssumeRole$ExternalId` carries (`@length 2..1224`,
//! `@pattern ^[\w+=,.@:\/-]*$`) is one no assume could be made with, so the task fails
//! before the assume is attempted.
//!
//! The rows differ along what the rule generalises over: the FORM the member is written in
//! (absent, a literal, an `ExternalId.$` reference path, a JSONata expression), what the
//! target role's trust narrows the key to (the state machine's ARN, another value,
//! nothing), and — for the bound — the length and the characters of the resolved value,
//! at each published bound and one past it.
//!
//! The harness (`Chain` and its helpers) is `tests/all/task_credentials_role.rs`'s, which
//! holds what the ROLE half of the same member decides, and the create-time harness
//! (`Emulator`) is `state_machine_lifecycle`'s: `tests/all/main.rs` picks every file up as
//! one crate root.

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::{
    state_machine_arn, INVALID_STATE_MACHINE_DEFINITION,
};

use crate::state_machine_lifecycle::{error_code, string, Emulator, ROLE_ARN};
use crate::task_credentials_role::{
    grants, trusts_the_role, trusts_the_service, unassumable_cause, Chain, ASSUME_ACTION, TABLE,
    TASK_FAILED_ERROR,
};

/// The Region every row's ARNs are minted in, which is the one `Chain` signs its requests
/// in.
const REGION: &str = crate::state_machine_lifecycle::REGION;

/// The one state every definition below carries, so the event its failures name as the
/// state's entry is this execution's second ([`ENTERED_EVENT_ID`]).
const STATE: &str = "Work";

/// The id of the event a one-state execution ENTERS that state at: the start of the
/// execution is the first event of its history, and the entry of its only state the
/// second.
const ENTERED_EVENT_ID: i64 = 2;

/// The ASL error this service fails a state with when something of the state itself could
/// not be run — which is what a `Credentials` no assume could be made with is.
const RUNTIME_ERROR: &str = "States.Runtime";

/// An external id a definition declares of its own: inside the bound, and not a value any
/// default could be.
const CUSTOM_ID: &str = "shared-secret-7";

/// What the token service states about an `ExternalId` outside its own bound, which the
/// task's failure quotes.
///
/// RECORDED text, every word of it fixed: it names the member, the length it admits and
/// the characters it admits, and echoes no value.
const EXTERNAL_ID_CONSTRAINT: &str =
    "'ExternalId' must be between 2 and 1224 characters, containing only letters, numbers, \
     plus (+), equals (=), comma (,), period (.), at (@), colon (:), forward slash (/), and \
     hyphen (-)";

/// A trust document that lets the role `principal` take the role on only where the assume
/// presents `external_id`, which is the confused-deputy guard AWS documents for a
/// cross-account task role.
fn trusts_the_role_with_external_id(principal: &str, external_id: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": principal },
            "Action": ASSUME_ACTION,
            "Condition": { "StringEquals": { "sts:ExternalId": external_id } }
        }]
    })
}

/// A one-state definition whose `Task` writes `pk` into the table under the role its
/// `Credentials` names.
///
/// One state, so the event the state is entered at is [`ENTERED_EVENT_ID`] whichever row
/// runs it; `jsonata` writes the state in the other query language, whose fields are that
/// language's own expressions.
fn one_task(credentials: Value, pk: &str, jsonata: bool) -> Value {
    let mut task = match jsonata {
        true => json!({
            "Type": "Task",
            "QueryLanguage": "JSONata",
            "Resource": "arn:aws:states:::dynamodb:putItem",
            "Arguments": { "TableName": TABLE, "Item": { "pk": { "S": pk } } },
            "End": true,
        }),
        false => json!({
            "Type": "Task",
            "Resource": "arn:aws:states:::dynamodb:putItem",
            "Parameters": { "TableName": TABLE, "Item": { "pk": { "S": pk } } },
            "End": true,
        }),
    };
    task["Credentials"] = credentials;
    json!({ "StartAt": STATE, "States": { STATE: task } })
}

/// What the TARGET role's trust narrows `sts:ExternalId` to.
#[derive(Clone, Copy)]
enum Narrowed {
    /// To the state machine's own ARN, which is the value the assume presents by default.
    ToTheStateMachine,
    /// To the id the definition declares of its own ([`CUSTOM_ID`]).
    ToTheCustomId,
    /// To nothing at all: the trust states no `Condition`.
    Nothing,
}

/// One row: the case, what the target role's trust narrows the key to, the `Credentials`
/// the state carries (built from the target role's ARN), the query language the state is
/// written in, and whether the assume is expected to happen.
struct Row {
    case: &'static str,
    narrowed: Narrowed,
    credentials: fn(&str) -> Value,
    jsonata: bool,
    assumed: bool,
}

/// The forms the member is written in, crossed with what the target role's trust admits.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "no ExternalId at all, against a trust narrowed to the state machine's ARN",
            narrowed: Narrowed::ToTheStateMachine,
            credentials: |role| json!({ "RoleArn": role }),
            jsonata: false,
            assumed: true,
        },
        Row {
            case: "no ExternalId at all, against a trust narrowed to another id",
            narrowed: Narrowed::ToTheCustomId,
            credentials: |role| json!({ "RoleArn": role }),
            jsonata: false,
            assumed: false,
        },
        Row {
            case: "a literal ExternalId the trust is narrowed to",
            narrowed: Narrowed::ToTheCustomId,
            credentials: |role| json!({ "RoleArn": role, "ExternalId": CUSTOM_ID }),
            jsonata: false,
            assumed: true,
        },
        Row {
            case: "an ExternalId.$ read from the input, which the trust is narrowed to",
            narrowed: Narrowed::ToTheCustomId,
            credentials: |role| json!({ "RoleArn": role, "ExternalId.$": "$.extid" }),
            jsonata: false,
            assumed: true,
        },
        Row {
            case: "an ExternalId.$ replacing the default, against a trust narrowed to the \
                   state machine's ARN",
            narrowed: Narrowed::ToTheStateMachine,
            credentials: |role| json!({ "RoleArn": role, "ExternalId.$": "$.extid" }),
            jsonata: false,
            assumed: false,
        },
        Row {
            case: "a JSONata ExternalId expression the trust is narrowed to",
            narrowed: Narrowed::ToTheCustomId,
            credentials: |role| {
                json!({ "RoleArn": role, "ExternalId": "{% $states.input.extid %}" })
            },
            jsonata: true,
            assumed: true,
        },
        Row {
            case: "no condition at all, and no ExternalId",
            narrowed: Narrowed::Nothing,
            credentials: |role| json!({ "RoleArn": role }),
            jsonata: false,
            assumed: true,
        },
        Row {
            case: "no condition at all, and an ExternalId of the state's own",
            narrowed: Narrowed::Nothing,
            credentials: |role| json!({ "RoleArn": role, "ExternalId": CUSTOM_ID }),
            jsonata: false,
            assumed: true,
        },
    ]
}

/// The external id of a `Task` state's assume is the state machine's own ARN by default,
/// a declared value replaces it, and the target role's `sts:ExternalId` trust condition
/// decides the assume against whichever of them is presented.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_external_id_a_task_assume_presents_decides_the_trust_condition() {
    let chain = Chain::new();
    let table = chain.create_table().await;
    // The execution role may assume ANY role and carries no grant over the table, so each
    // row differs only in what the target role's own trust admits.
    let execution_role = chain
        .role(
            "ExtIdExecRole",
            &trusts_the_service(),
            Some(&grants(&[ASSUME_ACTION], "*")),
        )
        .await;

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let name = format!("extid-{index}");
        // The ARN the state machine of THIS row will carry, which is the value its
        // assume presents when the state declares no external id of its own. Asserted
        // below against the ARN the execution reports, so the row rests on the real one.
        let machine = state_machine_arn(REGION, &name);
        let trust = match row.narrowed {
            Narrowed::ToTheStateMachine => {
                trusts_the_role_with_external_id(&execution_role, &machine)
            }
            Narrowed::ToTheCustomId => {
                trusts_the_role_with_external_id(&execution_role, CUSTOM_ID)
            }
            Narrowed::Nothing => trusts_the_role(&execution_role),
        };
        let target = chain
            .role(
                &format!("ExtIdTarget{index}"),
                &trust,
                // Whichever row it is, the target role may write the table: what differs
                // is whether this service may act as it at all.
                Some(&grants(&["dynamodb:PutItem"], &table)),
            )
            .await;
        let pk = format!("extid-{index}");
        let (_execution, described) = chain
            .ran(
                &name,
                &one_task((row.credentials)(&target), &pk, row.jsonata),
                &execution_role,
                &json!({ "extid": CUSTOM_ID }),
            )
            .await;
        assert_eq!(
            described.get("stateMachineArn").and_then(Value::as_str),
            Some(machine.as_str()),
            "case {case:?}: expected the execution to report the state machine ARN this row \
             narrowed the trust to, got {described:?}"
        );
        let status = described.get("status").and_then(Value::as_str);
        let written = chain.item(&pk).await;
        match row.assumed {
            true => {
                assert_eq!(
                    status,
                    Some("SUCCEEDED"),
                    "case {case:?}: expected the assume the trust admits to let the task run, \
                     got {described:?}"
                );
                assert!(
                    written.is_some(),
                    "case {case:?}: expected the call made under the target role to have \
                     written {pk} into {TABLE}, got {written:?}"
                );
            }
            false => {
                assert_eq!(
                    status,
                    Some("FAILED"),
                    "case {case:?}: expected the task to fail on the refused assume, got \
                     {described:?}"
                );
                assert_eq!(
                    described.get("error").and_then(Value::as_str),
                    Some(TASK_FAILED_ERROR),
                    "case {case:?}: expected {TASK_FAILED_ERROR}, got {described:?}"
                );
                let cause = described
                    .get("cause")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                assert_eq!(
                    cause,
                    unassumable_cause(&execution_role, &target),
                    "case {case:?}: expected the sentence naming both roles, got {cause:?}"
                );
                assert!(
                    described.get("output").is_none_or(Value::is_null),
                    "case {case:?}: a failed execution carries no output, got {described:?}"
                );
                assert_eq!(
                    written, None,
                    "case {case:?}: a call that was not made must have written nothing"
                );
            }
        }
    }
}

/// One row of the bound: the case, the external id the definition declares, and whether it
/// is inside the bound the token service's own member carries.
struct Bound {
    case: &'static str,
    external_id: String,
    inside: bool,
}

/// The values the bound brackets: each published bound, one past it, and the characters
/// the pattern admits and does not.
fn bounds() -> Vec<Bound> {
    vec![
        Bound {
            case: "the shortest value the member admits",
            external_id: "ab".to_string(),
            inside: true,
        },
        Bound {
            case: "the longest value the member admits",
            external_id: "a".repeat(1224),
            inside: true,
        },
        Bound {
            case: "every punctuation mark the pattern admits",
            external_id: "id+=,.@:/-_".to_string(),
            inside: true,
        },
        Bound {
            case: "one character, under the minimum",
            external_id: "a".to_string(),
            inside: false,
        },
        Bound {
            case: "one character past the maximum",
            external_id: "a".repeat(1225),
            inside: false,
        },
        Bound {
            case: "a space, which the pattern does not admit",
            external_id: "an id".to_string(),
            inside: false,
        },
        Bound {
            case: "a star, which the pattern does not admit",
            external_id: "a*b".to_string(),
            inside: false,
        },
    ]
}

/// The cause this service fails a state with when the `Credentials` it resolved could not
/// be used to start the task: the state and the event it was entered at, then the resolved
/// members in NAME order and, in brackets, the constraint they broke.
fn unusable_cause(role_arn: &str, external_id: &str) -> String {
    let credentials = json!({ "ExternalId": external_id, "RoleArn": role_arn }).to_string();
    format!(
        "An error occurred while executing the state '{STATE}' (entered at the event id \
         #{ENTERED_EVENT_ID}). The Credentials '{credentials}' could not be used to start the \
         Task: [{EXTERNAL_ID_CONSTRAINT}]"
    )
}

/// A resolved `ExternalId` outside the bound the token service's own member carries fails
/// the task BEFORE the assume: no call is made, and the failure is this service's own
/// run-time one naming the resolved `Credentials`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_external_id_outside_its_bound_fails_the_task_before_the_assume() {
    let chain = Chain::new();
    let table = chain.create_table().await;
    let execution_role = chain
        .role(
            "BoundExecRole",
            &trusts_the_service(),
            Some(&grants(&[ASSUME_ACTION], "*")),
        )
        .await;
    // A target role that admits the assume whatever external id it presents, and may write
    // the table: so every row below turns on the VALUE alone.
    let target = chain
        .role(
            "BoundTarget",
            &trusts_the_role(&execution_role),
            Some(&grants(&["dynamodb:PutItem"], &table)),
        )
        .await;

    for (index, row) in bounds().into_iter().enumerate() {
        let case = row.case;
        let pk = format!("bounded-{index}");
        let (_execution, described) = chain
            .ran(
                &format!("bounded-{index}"),
                &one_task(
                    json!({ "RoleArn": target, "ExternalId.$": "$.extid" }),
                    &pk,
                    false,
                ),
                &execution_role,
                &json!({ "extid": row.external_id }),
            )
            .await;
        let status = described.get("status").and_then(Value::as_str);
        let written = chain.item(&pk).await;
        match row.inside {
            true => {
                assert_eq!(
                    status,
                    Some("SUCCEEDED"),
                    "case {case:?}: expected a value inside the bound to be assumed with, got \
                     {described:?}"
                );
                assert!(
                    written.is_some(),
                    "case {case:?}: expected the call to have written {pk} into {TABLE}"
                );
            }
            false => {
                assert_eq!(
                    status,
                    Some("FAILED"),
                    "case {case:?}: expected a value outside the bound to fail the task, got \
                     {described:?}"
                );
                assert_eq!(
                    described.get("error").and_then(Value::as_str),
                    Some(RUNTIME_ERROR),
                    "case {case:?}: expected {RUNTIME_ERROR}, got {described:?}"
                );
                let cause = described
                    .get("cause")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                assert_eq!(
                    cause,
                    unusable_cause(&target, &row.external_id),
                    "case {case:?}: expected the sentence naming the resolved Credentials and \
                     the constraint, got {cause:?}"
                );
                assert!(
                    described.get("output").is_none_or(Value::is_null),
                    "case {case:?}: a failed execution carries no output, got {described:?}"
                );
                assert_eq!(
                    written, None,
                    "case {case:?}: a call that was not made must have written nothing"
                );
            }
        }
    }
}

/// A `Task` state carrying `credentials`, under a `Resource` that needs no parameters of
/// its own: what the create-time rows below submit.
fn credentialed_task(credentials: Value) -> Value {
    json!({
        "StartAt": STATE,
        "States": {
            STATE: {
                "Type": "Task",
                "Resource": "arn:aws:states:::aws-sdk:sts:getCallerIdentity",
                "Credentials": credentials,
                "End": true,
            },
        },
    })
}

/// `CreateStateMachine` ACCEPTS an `ExternalId` in every form the member admits, and the
/// definition it stored is the one submitted: the field is one the language declares, so
/// no definition carrying it is a schema violation.
#[tokio::test]
async fn create_state_machine_accepts_an_external_id_in_every_form_the_member_admits() {
    // (case, the `Credentials` object)
    let rows: Vec<(&str, Value)> = vec![
        (
            "a literal ExternalId beside a literal RoleArn",
            json!({ "RoleArn": ROLE_ARN, "ExternalId": CUSTOM_ID }),
        ),
        (
            "an ExternalId.$ reference beside a RoleArn.$ reference",
            json!({ "RoleArn.$": "$.roleArn", "ExternalId.$": "$.extid" }),
        ),
        (
            "an ExternalId.$ intrinsic beside a literal RoleArn",
            json!({
                "RoleArn": ROLE_ARN,
                "ExternalId.$": "States.Format('{}', $.extid)",
            }),
        ),
        (
            "an ExternalId alone, with the role read from the input",
            json!({ "RoleArn.$": "$.roleArn", "ExternalId": CUSTOM_ID }),
        ),
        (
            "an ExternalId written before the RoleArn",
            json!({ "ExternalId": CUSTOM_ID, "RoleArn": ROLE_ARN }),
        ),
    ];

    let emulator = Emulator::new();
    for (index, (case, credentials)) in rows.iter().enumerate() {
        let definition = credentialed_task(credentials.clone());
        let name = format!("accepted-{index}");
        let created = emulator
            .ok(
                "CreateStateMachine",
                &json!({
                    "name": name,
                    "definition": definition.to_string(),
                    "roleArn": ROLE_ARN,
                }),
            )
            .await;
        let arn = string(&created, "stateMachineArn");
        assert_eq!(
            arn,
            state_machine_arn(REGION, &name),
            "case {case:?}: expected the created state machine's own ARN, got {created:?}"
        );
        // The ROUND TRIP: what the service stored is the definition submitted, carrying
        // the member it was refused for before.
        let described = emulator
            .ok("DescribeStateMachine", &json!({ "stateMachineArn": arn }))
            .await;
        assert_eq!(
            string(&described, "definition"),
            definition.to_string(),
            "case {case:?}: expected the stored definition to be the one submitted, got \
             {described:?}"
        );
    }
}

/// The control for the rule above: the field set of `Credentials` is still CLOSED, so a
/// near miss of the field now declared is refused at the object that carries it, naming
/// the field it is one edit from.
#[tokio::test]
async fn a_near_miss_of_the_external_id_field_is_still_refused() {
    let emulator = Emulator::new();
    let definition = credentialed_task(json!({ "RoleArn": ROLE_ARN, "ExternalIdd": CUSTOM_ID }));
    let (status, answered) = emulator
        .call(
            "CreateStateMachine",
            &json!({
                "name": "near-miss",
                "definition": definition.to_string(),
                "roleArn": ROLE_ARN,
            }),
        )
        .await;
    let expected = format!(
        "{INVALID_STATE_MACHINE_DEFINITION}: 'SCHEMA_VALIDATION_FAILED: Field 'ExternalIdd' is \
         not supported. Did you mean 'ExternalId'? at /States/{STATE}/Credentials'"
    );
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "InvalidDefinition"),
        "expected 400 InvalidDefinition for a field outside the set, got {status} {answered:?}"
    );
    assert_eq!(
        string(&answered, "message"),
        expected,
        "expected the refusal to name the field and the one it is a near miss of, got \
         {answered:?}"
    );
}
