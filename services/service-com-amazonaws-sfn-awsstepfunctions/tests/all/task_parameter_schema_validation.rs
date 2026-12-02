// SPDX-License-Identifier: CC0-1.0

//! WHICH SPELLING of a member a field of an integration's request may use, judged where
//! the definition is SUBMITTED.
//!
//! RULE: a `Task` state's service integration performs one API operation and the document
//! its payload template builds IS that operation's request, so a field of that template
//! names a member of the invoked operation's input — spelled as the invoked model spells
//! it or in the integration's own PascalCase convention, which is how an OPTIMIZED
//! integration's parameters are written. A field that differs from a member in CASE alone
//! therefore names no member of the request: it is refused `InvalidDefinition` where the
//! definition is submitted, located at the template, with the member it was meant to be
//! suggested, and no state machine is created. The AWS SDK family's parameters are an SDK
//! request a client wrote, which an SDK renders in its own spelling, so that spelling is
//! admitted there.
//!
//! The rows differ along what the rule generalises over: the integration whose request is
//! built and the CASE its own model spells that member in, which member is written in the
//! other case, whether the field is written as a literal or for evaluation (`"<name>.$"`),
//! which query language the state is written in — so which member holds the template — and
//! the integration FAMILY that named the service.
//!
//! The sibling suite `tests/all/integration_request_members.rs` holds the other half of
//! the same rule — a field naming no member at all, misspelled or of another operation —
//! so nothing of that half is repeated here.
//!
//! Driven end to end over this service's own wire protocol through the production router,
//! so what is asserted is what a signed SDK request observes: the refusal
//! `CreateStateMachine` answers, the same refusal `UpdateStateMachine` answers for the
//! same definition, the `diagnostics[]` `ValidateStateMachineDefinition` reports — one
//! walk answers all three — and that nothing was left behind for a refused create.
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

/// The error `CreateStateMachine` refuses such a definition with, and the status it
/// carries (`smithy_query(query="operation",operation="CreateStateMachine")`:
/// `InvalidDefinition`, HTTP 400).
const INVALID_DEFINITION: &str = "InvalidDefinition";
const INVALID_DEFINITION_STATUS: u16 = 400;

/// A topic a publish may name, a queue url a send may address and a state machine a
/// nested execution may start: values of the right FORM for the member they are written
/// in, so no row is refused for the value it carries rather than for the field it wrote.
const TOPIC_ARN: &str = "arn:aws:sns:us-west-2:000000000000:orders";
const QUEUE_URL: &str = "https://sqs.us-west-2.amazonaws.com/000000000000/orders";
const CHILD_ARN: &str = "arn:aws:states:us-west-2:000000000000:stateMachine:child";

/// A one-state definition whose `Task` names `resource`, carries `template` under the
/// member `member`, and declares `language` where a row asks for one.
fn task_with(resource: &str, member: &str, template: Value, language: Option<&str>) -> Value {
    let mut state = json!({ "Type": "Task", "Resource": resource, "End": true });
    state[member] = template;
    if let Some(language) = language {
        state["QueryLanguage"] = json!(language);
    }
    json!({ "StartAt": "Notify", "States": { "Notify": state } })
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

/// The subject of such a refusal about the field `field` of the template at `location`,
/// with the member the definition probably meant where the field is a near miss of one.
fn subject(field: &str, meant: Option<&str>, location: &str) -> String {
    let stated =
        format!("The field \"{field}\" is not supported by Step Functions");
    let hint = match meant {
        Some(meant) => format!(". Did you mean '{meant}'?"),
        None => String::new(),
    };
    format!("{SCHEMA_VALIDATION_FAILED}: {stated}{hint} at {location}")
}

/// The whole refusal message for a definition carrying the one problem `subject` states.
fn refusal(subject: &str) -> String {
    format!("{INVALID_STATE_MACHINE_DEFINITION}: '{subject}'")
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
struct Refused {
    case: &'static str,
    resource: &'static str,
    /// The member the template is written in: `Parameters`, or `Arguments` for a state
    /// written in JSONata.
    member: &'static str,
    language: Option<&'static str>,
    template: fn() -> Value,
    /// The field the refusal names — as the template WROTE it — and the member it was
    /// meant to be where the written name is a near miss of one.
    field: &'static str,
    meant: Option<&'static str>,
    /// Whether that field is the ONLY defect the definition carries, so the refusal
    /// states its subject alone. `false` where the member written in the other case is
    /// one the invoked operation REQUIRES, which the request then does not carry — a
    /// second subject of the same refusal, from the other half of the same rule
    /// (`state::integration::REQUIRED_PARAMETERS`).
    sole: bool,
}

/// A field that differs from a member of the invoked operation in CASE alone names no
/// member of an optimized integration's request: it is refused where the definition is
/// submitted, naming the member it was meant to be and the template that carries it, and
/// no state machine is created.
#[tokio::test]
async fn a_member_written_in_another_case_is_refused_for_an_optimized_integration() {
    let emulator = Emulator::new();

    let rows: &[Refused] = &[
        Refused {
            // A member of a model that spells its members in PascalCase, written in the
            // AWS SDK's own case instead.
            case: "a publish naming its topic in camelCase",
            resource: "arn:aws:states:::sns:publish",
            member: "Parameters",
            language: None,
            template: || json!({ "topicArn": TOPIC_ARN, "Message": "hello" }),
            field: "topicArn",
            meant: Some("TopicArn"),
            sole: true,
        },
        Refused {
            // The same over another awsQuery service's send.
            case: "a send naming its queue in camelCase",
            resource: "arn:aws:states:::sqs:sendMessage",
            member: "Parameters",
            language: None,
            template: || json!({ "queueUrl": QUEUE_URL, "MessageBody": "hello" }),
            field: "queueUrl",
            meant: Some("QueueUrl"),
            sole: false,
        },
        Refused {
            // A service whose protocol carries its request as a document rather than a
            // form: what is judged is the invoked operation's input, whatever puts it on
            // the wire.
            case: "an item read naming its table in camelCase",
            resource: "arn:aws:states:::dynamodb:getItem",
            member: "Parameters",
            language: None,
            template: || json!({ "tableName": "orders", "Key": { "pk": { "S": "o-1" } } }),
            field: "tableName",
            meant: Some("TableName"),
            sole: false,
        },
        Refused {
            // A member of a model that spells its members in lowerCamel, written in
            // neither that spelling nor the integration's: the inner case is what differs.
            case: "a nested execution naming its input in neither spelling",
            resource: "arn:aws:states:::states:startExecution",
            member: "Parameters",
            language: None,
            template: || json!({ "StateMachineArn": CHILD_ARN, "INput": {} }),
            field: "INput",
            meant: Some("input"),
            sole: true,
        },
        Refused {
            // The field is written for EVALUATION: the refusal quotes the field as the
            // template wrote it, suffix and all, which is no near miss of any member.
            case: "a camelCase field written for evaluation",
            resource: "arn:aws:states:::sns:publish",
            member: "Parameters",
            language: None,
            template: || json!({ "topicArn.$": "$.topic", "Message": "hello" }),
            field: "topicArn.$",
            meant: None,
            sole: true,
        },
        Refused {
            // A JSONata state builds the same request in `Arguments`, so that is the
            // template judged and the place the refusal names.
            case: "a JSONata publish naming its topic in camelCase",
            resource: "arn:aws:states:::sns:publish",
            member: "Arguments",
            language: Some("JSONata"),
            template: || json!({ "topicArn": TOPIC_ARN, "Message": "hello" }),
            field: "topicArn",
            meant: Some("TopicArn"),
            sole: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let name = format!("mis-cased-{index}");
        let definition = task_with(row.resource, row.member, (row.template)(), row.language);
        let location = format!("/States/Notify/{}", row.member);
        let stated = subject(row.field, row.meant, &location);

        let (status, code, message) = created(&emulator, &name, &definition).await;
        assert_eq!(
            status, INVALID_DEFINITION_STATUS,
            "case {case:?}: expected {INVALID_DEFINITION_STATUS}, got {status} with {message:?}"
        );
        assert_eq!(
            code, INVALID_DEFINITION,
            "case {case:?}: expected {INVALID_DEFINITION}, got {code:?} with {message:?}"
        );
        // A refusal states one subject per problem the definition carries, so the whole
        // message is the envelope over this subject for a row that carries only it.
        if row.sole {
            let expected = refusal(&stated);
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        } else {
            assert!(
                message.contains(&stated),
                "case {case:?}: expected a subject {stated:?}, got {message:?}"
            );
        }
        assert!(
            !exists(&emulator, &name).await,
            "case {case:?}: a refused create leaves no state machine called {name:?}"
        );

        // The same walk answers `ValidateStateMachineDefinition`, so the definition fails
        // verification and the diagnostic states the same detail at the same place.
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
        let found = reported.iter().any(|diagnostic| {
            diagnostic.get("code").and_then(Value::as_str) == Some(SCHEMA_VALIDATION_FAILED)
                && diagnostic.get("location").and_then(Value::as_str) == Some(location.as_str())
                && diagnostic
                    .get("message")
                    .and_then(Value::as_str)
                    .is_some_and(|message| message.contains(row.field))
        });
        assert!(
            found,
            "case {case:?}: expected a {SCHEMA_VALIDATION_FAILED} diagnostic about \
             {:?} at {location}, got {reported:?}",
            row.field
        );

        // And so does `UpdateStateMachine`: the same definition is refused the same way
        // when it is submitted as an UPDATE of a state machine that already exists, so
        // the published definition is left as it was.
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
            "case {case:?}: expected an update to be refused too, got {status} with \
             {answered:?}"
        );
        assert_eq!(
            error_code(&answered),
            INVALID_DEFINITION,
            "case {case:?}: expected {INVALID_DEFINITION} from the update, got {answered:?}"
        );
        assert!(
            string(&answered, "message").contains(&stated),
            "case {case:?}: expected the update's refusal to state {stated:?}, got \
             {answered:?}"
        );
    }
}

/// One row of the accepted table: a template whose every field names a member under a
/// spelling the family that named the call writes it in.
struct Accepted {
    case: &'static str,
    resource: &'static str,
    member: &'static str,
    language: Option<&'static str>,
    template: fn() -> Value,
}

/// A template whose fields name members under a spelling their own family writes is
/// created: the integration's own convention and the invoked model's own spelling for an
/// optimized `Resource`, and the SDK's spelling besides for the AWS SDK family.
#[tokio::test]
async fn a_member_under_a_spelling_its_own_family_writes_is_created() {
    let emulator = Emulator::new();

    let rows: &[Accepted] = &[
        Accepted {
            case: "a publish in the integration's own convention",
            resource: "arn:aws:states:::sns:publish",
            member: "Parameters",
            language: None,
            template: || json!({ "TopicArn": TOPIC_ARN, "Message": "hello" }),
        },
        Accepted {
            // The optimized integration's documented convention for a model that spells
            // its own members in lowerCamel.
            case: "a nested execution in the integration's own convention",
            resource: "arn:aws:states:::states:startExecution",
            member: "Parameters",
            language: None,
            template: || json!({ "StateMachineArn": CHILD_ARN, "Input": {}, "Name": "only" }),
        },
        Accepted {
            // And the same members under the spelling the invoked model itself gives
            // them, which the request builder reaches just as well.
            case: "a nested execution under the invoked model's own spelling",
            resource: "arn:aws:states:::states:startExecution",
            member: "Parameters",
            language: None,
            template: || json!({ "stateMachineArn": CHILD_ARN, "input": {}, "name": "only" }),
        },
        Accepted {
            case: "a declared member written for evaluation",
            resource: "arn:aws:states:::sns:publish",
            member: "Parameters",
            language: None,
            template: || json!({ "TopicArn": TOPIC_ARN, "Message.$": "$.message" }),
        },
        Accepted {
            case: "a JSONata publish in the integration's own convention",
            resource: "arn:aws:states:::sns:publish",
            member: "Arguments",
            language: Some("JSONata"),
            template: || json!({ "TopicArn": TOPIC_ARN, "Message": "hello" }),
        },
        Accepted {
            // The AWS SDK family's parameters are the SDK request a client wrote, which
            // an SDK renders in its own spelling, so either case reaches the member.
            case: "the AWS SDK family naming the same members in camelCase",
            resource: "arn:aws:states:::aws-sdk:sns:publish",
            member: "Parameters",
            language: None,
            template: || json!({ "topicArn": TOPIC_ARN, "message": "hello" }),
        },
        Accepted {
            case: "the AWS SDK family naming the same members in PascalCase",
            resource: "arn:aws:states:::aws-sdk:sqs:sendMessage",
            member: "Parameters",
            language: None,
            template: || json!({ "QueueUrl": QUEUE_URL, "MessageBody": "hello" }),
        },
        Accepted {
            // A `Task` that declares no template at all passes its own input on as the
            // request, so there is no field to judge.
            case: "a task that declares no template",
            resource: "arn:aws:states:::sns:publish",
            member: "Comment",
            language: None,
            template: || json!("no template at all"),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let name = format!("spelled-{index}");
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
