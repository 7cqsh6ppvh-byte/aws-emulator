// SPDX-License-Identifier: CC0-1.0

//! WHICH `InputTransformer` templates `PutTargets` stores, end to end over the
//! wire (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`)
//! through the real `MultiServiceRouter` with Amazon SQS and Amazon Kinesis on the
//! same engine — so a refusal is read as a client reads it and what survived one is
//! read back through `ListTargetsByRule`.
//!
//! The RULE asserted here: an `InputTemplate` "can also be valid JSON with varibles
//! in quotes or out" (`InputTransformer$InputTemplate`), so the template has to
//! state a JSON DOCUMENT once each of its placeholders stands for what it will be
//! filled with — a JSON value where a value stands, characters of a string where it
//! stands inside one. An object or array carrying placeholders states one, a QUOTED
//! string states the string it is, and a template that is nothing but a placeholder
//! states the value that placeholder carries; bare unquoted text, a structure never
//! closed, a placeholder standing where an object's key does, a raw line break
//! inside a string literal and a quote the template does not escape state none, and
//! such a call is refused WHOLE with HTTP 400 `ValidationException` naming the
//! target and carrying the parser's own account of the text it read and where the
//! reading stopped. Nothing of a refused call is stored.
//!
//! `ValidationException` is NOT a modelled error of `PutTargets` (its errors are
//! `ConcurrentModificationException`, `InternalException`, `LimitExceededException`,
//! `ManagedRuleException` and `ResourceNotFoundException`), so the code and the
//! wording are the recorded refusal's: clients discriminate this one by message.
//!
//! The tables span the class rather than the one recorded case: the rows differ along the
//! FORM of the template (an object, an array, a quoted string, quoted lines one after
//! another, a bare placeholder, bare text, a structure never closed, a placeholder as an
//! object key), along WHERE its placeholders stand, along how many LINES it is written
//! over and how the break between them is written, along whether the placeholder is
//! the caller's own or one of the reserved namespace, and along the KIND of target
//! the template is written for (an Amazon SQS queue, an Amazon Kinesis stream).
//!
//! The harness (the router with EventBridge, Amazon SQS, Amazon Kinesis and the
//! other services a target lives in on one engine, and the queue, stream and rule
//! fixtures) is `tests/all/target_dispatch.rs`'s.

use serde_json::{json, Value};

use crate::target_dispatch::{
    emulator, events, given_queue, given_stream, target_role, Emulator,
};

/// The rule every row below writes its target on.
const RULE: &str = "template-form";

/// The paths every template below fills from: the members the published event
/// carries in its detail (`target_dispatch`'s `DETAIL`).
fn paths() -> Value {
    json!({ "who": "$.detail.orderId", "amount": "$.detail.amount" })
}

/// The wire error code (`__type`), without its namespace; the empty string on a
/// success.
fn error_code(body: &Value) -> &str {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
}

/// The `message` member of a failure body.
fn message(body: &Value) -> &str {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// A rule matching the published event, carrying no target yet.
async fn given_rule_without_targets(emulator: &Emulator, case: &str) {
    let pattern = json!({ "source": [crate::target_dispatch::SOURCE] }).to_string();
    let (status, body) = events(
        emulator,
        "PutRule",
        &json!({ "Name": RULE, "EventPattern": pattern, "State": "ENABLED" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRule answered {status} {body}"
    );
}

/// Write one target called `id` on the rule, naming `arn` and rendering its input
/// through `template`, and answer what `PutTargets` said. `role` is the role the
/// target's own class needs, where it needs one.
async fn put_target(
    emulator: &Emulator,
    id: &str,
    arn: &str,
    role: Option<String>,
    template: &str,
) -> (u16, Value) {
    let mut target = json!({
        "Id": id,
        "Arn": arn,
        "InputTransformer": { "InputPathsMap": paths(), "InputTemplate": template },
    });
    if let Some(role) = role {
        target["RoleArn"] = json!(role);
    }
    events(
        emulator,
        "PutTargets",
        &json!({ "Rule": RULE, "Targets": [target] }),
    )
    .await
}

/// The targets the rule carries, as `ListTargetsByRule` pages through them.
async fn stored_targets(emulator: &Emulator, case: &str) -> Vec<Value> {
    let (status, listed) = events(emulator, "ListTargetsByRule", &json!({ "Rule": RULE })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTargetsByRule answered {status} {listed}"
    );
    listed["Targets"].as_array().cloned().unwrap_or_default()
}

/// One row: the template, and whether it states a JSON document.
struct Row {
    case: &'static str,
    template: &'static str,
    states_a_document: bool,
}

/// The templates the table below spans: every FORM a caller writes one in.
fn rows() -> Vec<Row> {
    vec![
        Row {
            // "Valid JSON with varibles in quotes or out"
            // (`InputTransformer$InputTemplate`): both stand for a JSON value.
            case: "an object with a placeholder out of quotes",
            template: "{\"who\": <who>, \"n\": <amount>}",
            states_a_document: true,
        },
        Row {
            case: "an object with a placeholder in quotes",
            template: "{\"who\": \"<who>\"}",
            states_a_document: true,
        },
        Row {
            case: "an object with a placeholder inside a longer string",
            template: "{\"line\": \"signed in as <who> today\"}",
            states_a_document: true,
        },
        Row {
            case: "an array",
            template: "[<who>, \"<amount>\"]",
            states_a_document: true,
        },
        Row {
            case: "an object written over three lines",
            template: "{\n  \"who\": <who>\n}",
            states_a_document: true,
        },
        Row {
            // A message is a template as the JSON STRING it is.
            case: "a quoted message",
            template: "\"signed in as <who> today\"",
            states_a_document: true,
        },
        Row {
            // "To have the InputTemplate include quote marks within a JSON string,
            // escape each quote marks with a slash"
            // (`InputTransformer$InputTemplate`).
            case: "a quoted message escaping the quotes inside it",
            template: "\"signed in as \\\"<who>\\\" today\"",
            states_a_document: true,
        },
        Row {
            // The break between the lines of a message is a character the string
            // it stands in has to carry as JSON writes it.
            case: "a quoted message whose line break is escaped",
            template: "\"line one <who>\\nline two\"",
            states_a_document: true,
        },
        Row {
            // A template that is nothing but a placeholder states the value that
            // placeholder will carry.
            case: "nothing but the caller's own placeholder",
            template: "<who>",
            states_a_document: true,
        },
        Row {
            case: "nothing but a placeholder of the reserved namespace",
            template: "<aws.events.event.json>",
            states_a_document: true,
        },
        Row {
            case: "a document carrying no placeholder at all",
            template: "{\"fixed\": true}",
            states_a_document: true,
        },
        Row {
            // Several quoted strings one after another are the LINES of text the
            // template delivers: JSON text is a sequence of values, so a message
            // written over two lines states one line per value.
            case: "two quoted lines, each carrying a placeholder",
            template: "\"Order <who> is <amount>\"\n\"Matched by <aws.events.rule-name>\"",
            states_a_document: true,
        },
        Row {
            case: "three quoted lines carrying no placeholder",
            template: "\"first\"\n\"second\"\n\"third\"",
            states_a_document: true,
        },
        Row {
            // Whatever WHITESPACE separates the values of a JSON text separates
            // the lines of a message written as them: a carriage return and a
            // newline as much as a newline.
            case: "two quoted lines broken by a carriage return and a newline",
            template: "\"first <who>\"\r\n\"second\"",
            states_a_document: true,
        },
        Row {
            case: "two quoted lines broken by a blank line",
            template: "\"first\"\n\n\"second <amount>\"",
            states_a_document: true,
        },
        // Each of these states no document, so no target is written for it.
        Row {
            case: "bare text carrying a placeholder",
            template: "signed in as <who> today",
            states_a_document: false,
        },
        Row {
            case: "bare text carrying no placeholder",
            template: "nothing from the event",
            states_a_document: false,
        },
        Row {
            case: "bare text quoting a placeholder inside it",
            template: "signed in as \"<who>\" today",
            states_a_document: false,
        },
        Row {
            case: "bare text written over two lines",
            template: "line one <who>\nline two",
            states_a_document: false,
        },
        Row {
            // A raw line break is not a character JSON's grammar admits inside a
            // string literal, so the same message over two lines states none.
            case: "a quoted message written over two lines",
            template: "\"line one <who>\nline two\"",
            states_a_document: false,
        },
        Row {
            case: "a string that is never closed",
            template: "\"signed in as <who>",
            states_a_document: false,
        },
        Row {
            case: "an object that is never closed",
            template: "{\"who\": <who>",
            states_a_document: false,
        },
        Row {
            case: "an array that is never closed",
            template: "[<who>",
            states_a_document: false,
        },
        Row {
            // "The placeholder cannot be used as an object key"
            // (`InputTransformer$InputTemplate`).
            case: "a placeholder standing where an object's key does",
            template: "{<who>: 1}",
            states_a_document: false,
        },
        Row {
            case: "a document with text after it",
            template: "{\"who\": <who>} and more",
            states_a_document: false,
        },
    ]
}

/// RULE: a target is stored when its `InputTemplate` states a JSON document and the
/// call is refused whole when it does not — read back through `ListTargetsByRule`,
/// so a refusal is shown to store nothing and an acceptance to keep the template
/// the request wrote.
#[tokio::test]
async fn a_target_is_stored_only_when_its_input_template_states_a_json_document() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        // A target id of this row's own, so a refusal that names one is shown to
        // name the id the REQUEST gave rather than any fixed text.
        let target_id = format!("template-{index}");
        let emulator = emulator();
        let (_, arn) = given_queue(&emulator, &format!("template-target-{index}")).await;
        given_rule_without_targets(&emulator, case).await;

        let (status, body) = put_target(&emulator, &target_id, &arn, None, row.template).await;

        if row.states_a_document {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the template {:?} to be stored, got {status} {body}",
                row.template
            );
            assert_eq!(
                body["FailedEntryCount"],
                json!(0),
                "case {case:?}: expected no failed entry, got {body}"
            );
            let targets = stored_targets(&emulator, case).await;
            let templates: Vec<&str> = targets
                .iter()
                .map(|target| {
                    target["InputTransformer"]["InputTemplate"]
                        .as_str()
                        .unwrap_or_default()
                })
                .collect();
            assert_eq!(
                templates,
                vec![row.template],
                "case {case:?}: expected the rule to carry the template the request wrote, got \
                 {targets:?}"
            );
            continue;
        }

        assert_eq!(
            status, 400,
            "case {case:?}: expected the template {:?} to be refused, got {status} {body}",
            row.template
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        let head = format!("Invalid InputTemplate for target {target_id} : [Source: (String)\"");
        assert!(
            message(&body).starts_with(&head),
            "case {case:?}: expected a message beginning {head:?}, got {body}"
        );
        let targets = stored_targets(&emulator, case).await;
        assert!(
            targets.is_empty(),
            "case {case:?}: a refused call stores nothing, got {targets:?}"
        );
    }
}

/// RULE: the refusal carries the parser's own account of what it read — the
/// template with each placeholder standing for what it will be filled with — and
/// where in that text the reading stopped, so a caller reads WHERE its template
/// stopped being a document.
///
/// The rows differ along WHAT is wrong with the template and along how many LINES
/// it is written over, so the account is shown to be read off the template rather
/// than written for one of them.
#[tokio::test]
async fn the_refusal_carries_the_parsers_account_of_the_template() {
    // (case, the template, the text a parser reads it as)
    let rows = [
        (
            "bare text carrying a placeholder",
            "signed in as <who> today",
            "signed in as null today",
        ),
        (
            "bare text written over two lines",
            "line one <who>\nline two",
            "line one null\nline two",
        ),
        (
            "an object that is never closed",
            "{\"who\": <who>",
            "{\"who\": null",
        ),
        (
            "a placeholder standing where an object's key does",
            "{<who>: 1}",
            "{null: 1}",
        ),
        (
            // A placeholder standing inside a string literal stands for
            // CHARACTERS of that string, so the account shows the string without
            // it.
            "an object whose string value spans two lines",
            "{\"line\": \"one <who>\ntwo\"}",
            "{\"line\": \"one \ntwo\"}",
        ),
    ];

    for (index, (case, template, read)) in rows.into_iter().enumerate() {
        let target_id = format!("account-{index}");
        let emulator = emulator();
        let (_, arn) = given_queue(&emulator, &format!("account-target-{index}")).await;
        given_rule_without_targets(&emulator, case).await;

        let (status, body) = put_target(&emulator, &target_id, &arn, None, template).await;

        assert_eq!(
            status, 400,
            "case {case:?}: expected the template {template:?} to be refused, got {status} {body}"
        );
        let reported = message(&body);
        let head =
            format!("Invalid InputTemplate for target {target_id} : [Source: (String)\"{read}\"; ");
        assert!(
            reported.starts_with(&head),
            "case {case:?}: expected a message beginning {head:?}, got {reported:?}"
        );
        let detail = reported.strip_prefix(&head).unwrap_or(reported);
        assert!(
            detail.starts_with("line: ")
                && detail.contains(", column: ")
                && detail.ends_with("]."),
            "case {case:?}: expected the account to name the line and column, got {reported:?}"
        );
    }
}

/// RULE: the same reading of a template decides a target of ANY kind, so a stream
/// target carrying bare text is refused and the same text between its own quote
/// characters is stored — the kind of resource the rule delivers to is no part of
/// the question.
#[tokio::test]
async fn a_stream_targets_template_is_read_the_same_way() {
    let case = "a kinesis stream target";
    let emulator = emulator();
    let stream_arn = given_stream(&emulator, case, "template-stream", 1).await;
    given_rule_without_targets(&emulator, case).await;
    let role = Some(target_role());

    // (what is written, the template, whether it states a JSON document)
    let rows = [
        ("bare text", "signed in as <who> today", false),
        ("the same text quoted", "\"signed in as <who> today\"", true),
    ];
    for (written, template, states_a_document) in rows {
        let (status, body) =
            put_target(&emulator, "text-line", &stream_arn, role.clone(), template).await;
        let expected = if states_a_document { 200 } else { 400 };
        assert_eq!(
            status, expected,
            "case {written:?}: expected {expected} for the template {template:?}, got {status} \
             {body}"
        );
        if !states_a_document {
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {written:?}: expected ValidationException, got {body}"
            );
            let head = "Invalid InputTemplate for target text-line : [Source: (String)\"";
            assert!(
                message(&body).starts_with(head),
                "case {written:?}: expected a message beginning {head:?}, got {body}"
            );
        }
        let targets = stored_targets(&emulator, written).await;
        let templates: Vec<&str> = targets
            .iter()
            .map(|target| {
                target["InputTransformer"]["InputTemplate"]
                    .as_str()
                    .unwrap_or_default()
            })
            .collect();
        let kept: Vec<&str> = if states_a_document {
            vec![template]
        } else {
            Vec::new()
        };
        assert_eq!(
            templates, kept,
            "case {written:?}: expected the rule to carry {kept:?}, got {targets:?}"
        );
    }
}
