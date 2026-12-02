// SPDX-License-Identifier: CC0-1.0

//! Which members of its request an integration's own API REQUIRES, judged where the
//! definition is SUBMITTED.
//!
//! RULE: a `Task` state's service integration performs ONE API operation and the document
//! its payload template builds IS that operation's request, so a template that does not
//! write a member the invoked operation's model marks `required` describes a request that
//! service can never serve — for any execution's data, since what the template does not
//! write no input writes for it. Such a definition is refused `InvalidDefinition` where it
//! is submitted, under the code every schema defect is reported under and with one subject
//! per member the request owes, located at the template that owes it; no state machine is
//! created, and `ValidateStateMachineDefinition` reports the same thing about the same
//! definition.
//!
//! The rows differ along what the rule generalises over: the INTEGRATION whose request is
//! built (a queue's send, a topic's publish, a function's invocation, an event
//! publication, this service's own nested execution, an item written to a table), HOW MANY
//! of the operation's required members the template leaves out (one of two, both of two,
//! the only one), the integration FAMILY that named the call, the CASE the invoked model
//! spells its own members in — a model spelling them in lowerCamel still owes the field
//! the integration convention writes — the query LANGUAGE the state is written in, and so
//! which member holds the template, and the integration PATTERN written after the action,
//! which says what finishes the task rather than what the call carries.
//!
//! The counterpart table pins what is CREATED: a template carrying every required member,
//! under each spelling its own family writes a member in and written for evaluation as
//! well as literally, a template that leaves an OPTIONAL member out, a `Task` that
//! declares no template at all, and an integration this service states no required set
//! for.
//!
//! The sibling suites hold the other half of the same rule — a field naming no member of
//! the invoked operation (`tests/all/integration_request_members.rs`) and a member written
//! in a spelling its family does not write (`tests/all/task_parameter_schema_validation.rs`)
//! — so nothing of that half is repeated here.
//!
//! Driven end to end over this service's own wire protocol through the production router,
//! so what is asserted is what a signed SDK request observes: the refusal
//! `CreateStateMachine` answers, the same refusal `UpdateStateMachine` answers for the
//! same definition, the `diagnostics[]` `ValidateStateMachineDefinition` reports, and that
//! nothing was left behind for a refused create.
//!
//! The harness is `state_machine_lifecycle`'s and the validation readers are
//! `definition_validation`'s; `tests/all/main.rs` picks this file up, so each is reached
//! through `crate::<suite>`.

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::asl::SCHEMA_VALIDATION_FAILED;
use service_com_amazonaws_sfn_awsstepfunctions::state::{
    INVALID_STATE_MACHINE_DEFINITION, VALIDATION_RESULT_FAIL, VALIDATION_RESULT_OK,
};

use crate::definition_validation::{diagnostics, result_of, validate};
use crate::state_machine_lifecycle::{error_code, string, Emulator, ROLE_ARN};

/// The error such a definition is refused with, and the status it carries
/// (`smithy_query(query="operation",operation="CreateStateMachine")`: `InvalidDefinition`,
/// HTTP 400).
const INVALID_DEFINITION: &str = "InvalidDefinition";
const INVALID_DEFINITION_STATUS: u16 = 400;

/// The one state every definition below carries, so every location is read from it.
const STATE: &str = "Send";

/// Values of the right FORM for the member they are written in, so no row is refused for
/// the value it carries rather than for the member it leaves out.
const QUEUE_URL: &str = "https://sqs.us-west-2.amazonaws.com/000000000000/orders";
const TOPIC_ARN: &str = "arn:aws:sns:us-west-2:000000000000:orders";
const CHILD_ARN: &str = "arn:aws:states:us-west-2:000000000000:stateMachine:child";

/// A one-state definition whose `Task` names `resource`, carries `template` under the
/// member `member`, and declares `language` where a row asks for one.
fn task_with(resource: &str, member: &str, template: Value, language: Option<&str>) -> Value {
    let mut state = json!({ "Type": "Task", "Resource": resource, "End": true });
    state[member] = template;
    if let Some(language) = language {
        state["QueryLanguage"] = json!(language);
    }
    json!({ "StartAt": STATE, "States": { STATE: state } })
}

/// What `CreateStateMachine` answers for `definition`: the status, the error code and the
/// message.
async fn created(emulator: &Emulator, name: &str, definition: &Value) -> (u16, String, String) {
    let (status, answered) = emulator
        .call(
            "CreateStateMachine",
            &json!({
                "name": name,
                "definition": definition.to_string(),
                "roleArn": ROLE_ARN,
            }),
        )
        .await;
    let message = match status {
        200 => String::new(),
        _ => string(&answered, "message"),
    };
    (status, error_code(&answered), message)
}

/// The DETAIL a diagnostic states about one field the request owes.
fn detail(field: &str) -> String {
    format!("The field '{field}' is required but was missing")
}

/// The SUBJECT of such a refusal about one field the request owes, at the template
/// `location`.
fn subject(field: &str, location: &str) -> String {
    format!("{SCHEMA_VALIDATION_FAILED}: {} at {location}", detail(field))
}

/// The whole refusal message for a definition owing exactly `fields`, in the order the
/// invoked model declares them.
fn refusal(fields: &[&str], location: &str) -> String {
    let subjects: Vec<String> = fields
        .iter()
        .map(|field| subject(field, location))
        .collect();
    format!(
        "{INVALID_STATE_MACHINE_DEFINITION}: '{}'",
        subjects.join(", ")
    )
}

/// Whether a state machine called `name` exists, read the way a client reads it back.
async fn exists(emulator: &Emulator, name: &str) -> bool {
    let listed = emulator.call("ListStateMachines", &json!({})).await.1;
    listed
        .get("stateMachines")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .any(|machine| machine.get("name").and_then(Value::as_str) == Some(name))
}

/// One row of the refusal table.
struct Owed {
    case: &'static str,
    resource: &'static str,
    /// The member the template is written in: `Parameters`, or `Arguments` for a state
    /// written in JSONata.
    member: &'static str,
    language: Option<&'static str>,
    template: fn() -> Value,
    /// The fields the refusal names, in the order the invoked model declares the members
    /// they are — the order the subjects appear in the message.
    owed: &'static [&'static str],
}

/// Every row's refusal, read off the invoked models the required-member table cites.
fn rows() -> Vec<Owed> {
    vec![
        Owed {
            // The shape of the recorded call this suite's issue was filed about: a send
            // that addresses a queue and writes no body.
            case: "a queue send with no message body",
            resource: "arn:aws:states:::sqs:sendMessage",
            member: "Parameters",
            language: None,
            template: || json!({ "QueueUrl": QUEUE_URL }),
            owed: &["MessageBody"],
        },
        Owed {
            // BOTH members of the same operation, so the order the subjects are stated
            // in is the order the invoked model declares them in.
            case: "a queue send that names neither the queue nor the body",
            resource: "arn:aws:states:::sqs:sendMessage",
            member: "Parameters",
            language: None,
            template: || json!({ "DelaySeconds": 1 }),
            owed: &["QueueUrl", "MessageBody"],
        },
        Owed {
            // A publish names its destination through one of three members the model
            // leaves optional, so the only member it owes is the message itself.
            case: "a publish with no message",
            resource: "arn:aws:states:::sns:publish",
            member: "Parameters",
            language: None,
            template: || json!({ "TopicArn": TOPIC_ARN }),
            owed: &["Message"],
        },
        Owed {
            case: "a function invocation that names no function",
            resource: "arn:aws:states:::lambda:invoke",
            member: "Parameters",
            language: None,
            template: || json!({ "Payload": { "n": 1 } }),
            owed: &["FunctionName"],
        },
        Owed {
            case: "an event publication with no entries",
            resource: "arn:aws:states:::events:putEvents",
            member: "Parameters",
            language: None,
            template: || json!({ "EndpointId": "abcde.veo" }),
            owed: &["Entries"],
        },
        Owed {
            // A model that spells its OWN members in lowerCamel: the field the request
            // owes is named in the integration's PascalCase convention, which is how a
            // payload template writes it.
            case: "a nested execution that names no child",
            resource: "arn:aws:states:::states:startExecution",
            member: "Parameters",
            language: None,
            template: || json!({ "Input": {} }),
            owed: &["StateMachineArn"],
        },
        Owed {
            // A service whose protocol carries its request as a document rather than a
            // form: what is judged is the invoked operation's input, whatever puts it on
            // the wire.
            case: "an item write with no item",
            resource: "arn:aws:states:::dynamodb:putItem",
            member: "Parameters",
            language: None,
            template: || json!({ "TableName": "orders" }),
            owed: &["Item"],
        },
        Owed {
            // The AWS SDK family calls the same operation, so the same members are
            // required there — and the member it DOES write counts under the SDK's own
            // spelling of it.
            case: "the AWS SDK family's own send with no message body",
            resource: "arn:aws:states:::aws-sdk:sqs:sendMessage",
            member: "Parameters",
            language: None,
            template: || json!({ "queueUrl": QUEUE_URL }),
            owed: &["MessageBody"],
        },
        Owed {
            // A JSONata state builds the same request in `Arguments`, so that is the
            // template judged and the place the refusal names.
            case: "a JSONata send with no message body",
            resource: "arn:aws:states:::sqs:sendMessage",
            member: "Arguments",
            language: Some("JSONata"),
            template: || json!({ "QueueUrl": QUEUE_URL }),
            owed: &["MessageBody"],
        },
        Owed {
            // The PATTERN after the action says what finishes the task rather than what
            // the call carries, so it changes nothing about the members it owes.
            case: "a run-a-job nested execution that names no child",
            resource: "arn:aws:states:::states:startExecution.sync",
            member: "Parameters",
            language: None,
            template: || json!({ "Input": {} }),
            owed: &["StateMachineArn"],
        },
        Owed {
            case: "a callback send with no message body",
            resource: "arn:aws:states:::sqs:sendMessage.waitForTaskToken",
            member: "Parameters",
            language: None,
            template: || json!({ "QueueUrl": QUEUE_URL }),
            owed: &["MessageBody"],
        },
    ]
}

/// A template that does not write a member the invoked operation requires is refused where
/// the definition is submitted — by a create, by an update of a state machine that already
/// exists and by a validation — and no state machine is created for it.
#[tokio::test]
async fn a_template_owing_a_required_member_is_refused_where_it_is_submitted() {
    let emulator = Emulator::new();

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let name = format!("owed-{index}");
        let definition = task_with(row.resource, row.member, (row.template)(), row.language);
        let location = format!("/States/{STATE}/{}", row.member);
        let expected = refusal(row.owed, &location);

        let (status, code, message) = created(&emulator, &name, &definition).await;
        assert_eq!(
            status, INVALID_DEFINITION_STATUS,
            "case {case:?}: expected {INVALID_DEFINITION_STATUS}, got {status} with {message:?}"
        );
        assert_eq!(
            code, INVALID_DEFINITION,
            "case {case:?}: expected {INVALID_DEFINITION}, got {code:?} with {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert!(
            !exists(&emulator, &name).await,
            "case {case:?}: a refused create leaves no state machine called {name:?}"
        );

        // The same walk answers `ValidateStateMachineDefinition`, so the definition fails
        // verification and one diagnostic per owed member states the same detail at the
        // same place.
        let validated = validate(
            &emulator,
            case,
            &json!({ "definition": definition.to_string() }),
        )
        .await;
        assert_eq!(
            result_of(&validated),
            VALIDATION_RESULT_FAIL,
            "case {case:?}: expected the validation to FAIL, got {validated:?}"
        );
        let reported = diagnostics(&validated);
        for field in row.owed {
            let stated = detail(field);
            let found = reported.iter().any(|diagnostic| {
                diagnostic.get("code").and_then(Value::as_str) == Some(SCHEMA_VALIDATION_FAILED)
                    && diagnostic.get("location").and_then(Value::as_str)
                        == Some(location.as_str())
                    && diagnostic.get("message").and_then(Value::as_str) == Some(stated.as_str())
            });
            assert!(
                found,
                "case {case:?}: expected a {SCHEMA_VALIDATION_FAILED} diagnostic {stated:?} at \
                 {location}, got {reported:?}"
            );
        }

        // And so does `UpdateStateMachine`: the same definition is refused the same way
        // when it is submitted as an UPDATE of a state machine that already exists, so the
        // published definition is left as it was.
        let standing = emulator
            .call(
                "CreateStateMachine",
                &json!({
                    "name": format!("standing-{index}"),
                    "definition": task_with(
                        row.resource,
                        "Comment",
                        json!("a template-free task"),
                        row.language,
                    )
                    .to_string(),
                    "roleArn": ROLE_ARN,
                }),
            )
            .await
            .1;
        let machine = string(&standing, "stateMachineArn");
        let (status, answered) = emulator
            .call(
                "UpdateStateMachine",
                &json!({ "stateMachineArn": machine, "definition": definition.to_string() }),
            )
            .await;
        assert_eq!(
            status, INVALID_DEFINITION_STATUS,
            "case {case:?}: expected an update to be refused too, got {status} with {answered:?}"
        );
        assert_eq!(
            error_code(&answered),
            INVALID_DEFINITION,
            "case {case:?}: expected {INVALID_DEFINITION} from the update, got {answered:?}"
        );
        assert_eq!(
            string(&answered, "message"),
            expected,
            "case {case:?}: expected the update's refusal to state {expected:?}, got {answered:?}"
        );
    }
}

/// One row of the accepted table.
struct Accepted {
    case: &'static str,
    resource: &'static str,
    member: &'static str,
    language: Option<&'static str>,
    template: fn() -> Value,
}

/// A template that writes every member the invoked operation requires is created, and so
/// is one no required member is owed from.
#[tokio::test]
async fn a_template_that_writes_every_required_member_is_created() {
    let emulator = Emulator::new();

    let rows: &[Accepted] = &[
        Accepted {
            case: "every required member, as the invoked model spells them",
            resource: "arn:aws:states:::sqs:sendMessage",
            member: "Parameters",
            language: None,
            template: || json!({ "QueueUrl": QUEUE_URL, "MessageBody": "hello" }),
        },
        Accepted {
            // A member written for EVALUATION is carried: what the field builds is still
            // that member of the request, and what it then holds is an execution's data.
            case: "every required member written for evaluation",
            resource: "arn:aws:states:::sqs:sendMessage",
            member: "Parameters",
            language: None,
            template: || json!({ "QueueUrl.$": "$.queue", "MessageBody.$": "$.body" }),
        },
        Accepted {
            case: "a required member a JSONata template evaluates",
            resource: "arn:aws:states:::sqs:sendMessage",
            member: "Arguments",
            language: Some("JSONata"),
            template: || json!({ "QueueUrl": QUEUE_URL, "MessageBody": "{% $states.input.b %}" }),
        },
        Accepted {
            // A model spelling its members in lowerCamel: the integration's own
            // convention writes the required one in PascalCase.
            case: "a lowerCamel model's required member in the integration's convention",
            resource: "arn:aws:states:::states:startExecution",
            member: "Parameters",
            language: None,
            template: || json!({ "StateMachineArn": CHILD_ARN, "Input": {} }),
        },
        Accepted {
            case: "the same member under the invoked model's own spelling",
            resource: "arn:aws:states:::states:startExecution",
            member: "Parameters",
            language: None,
            template: || json!({ "stateMachineArn": CHILD_ARN, "input": {} }),
        },
        Accepted {
            // The AWS SDK family's parameters are an SDK request a client wrote, which an
            // SDK renders in its own spelling, so the member is carried under it too.
            case: "the AWS SDK family's own lowerCamel spelling of them",
            resource: "arn:aws:states:::aws-sdk:sqs:sendMessage",
            member: "Parameters",
            language: None,
            template: || json!({ "queueUrl": QUEUE_URL, "messageBody": "hello" }),
        },
        Accepted {
            // What the model leaves OPTIONAL is owed by nothing: a publish names its
            // destination through a member the model does not require.
            case: "an optional member left out",
            resource: "arn:aws:states:::sns:publish",
            member: "Parameters",
            language: None,
            template: || json!({ "Message": "hello" }),
        },
        Accepted {
            // A `Task` that declares no template at all passes its effective input on as
            // the request, and what that carries is an execution's own data.
            case: "a task that declares no template",
            resource: "arn:aws:states:::sqs:sendMessage",
            member: "Comment",
            language: None,
            template: || json!("no template at all"),
        },
        Accepted {
            // An integration this service states no required set for is judged on
            // nothing, and its request by the service the call is made to.
            case: "an integration no required set is stated for",
            resource: "arn:aws:states:::codebuild:startBuild",
            member: "Parameters",
            language: None,
            template: || json!({ "ProjectName": "nightly" }),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let name = format!("carried-{index}");
        let definition = task_with(row.resource, row.member, (row.template)(), row.language);
        let (status, code, message) = created(&emulator, &name, &definition).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} with {code:?} {message:?}"
        );
        assert!(
            exists(&emulator, &name).await,
            "case {case:?}: the created state machine {name:?} is readable"
        );

        let validated = validate(
            &emulator,
            case,
            &json!({ "definition": definition.to_string() }),
        )
        .await;
        assert_eq!(
            result_of(&validated),
            VALIDATION_RESULT_OK,
            "case {case:?}: expected the validation to pass, got {validated:?}"
        );
    }
}
