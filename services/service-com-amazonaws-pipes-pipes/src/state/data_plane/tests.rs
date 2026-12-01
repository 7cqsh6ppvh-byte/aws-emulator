// SPDX-License-Identifier: CC0-1.0

//! The unit tests of [`super`]: the readings of one record, one template and one target
//! parameter that are decided inside this module rather than over the wire.

use super::{
    checkpointed_through, dead_letter_refusal, enrichment_events, leaves_source_alone,
    path_view, render_template, resolved_parameter, target_body, Duration, Instant,
    PipeSourceParameters, PipeVariables, MAX_TEMPLATE_BYTES, MESSAGE_GROUP_ID,
    RELEASED_RECORD_GRACE, TRIM_HORIZON_POSITION,
};
use ::serde_json::{json, Value};
use ::std::collections::BTreeSet;

/// Source parameters carrying `arn` as the `DeadLetterConfig.Arn` of the stream-source
/// member `member` names, which is how a pipe configures a destination.
fn configured(member: &str, arn: Option<&str>) -> PipeSourceParameters {
    use crate::ops::types::{
        DeadLetterConfig, PipeSourceDynamoDBStreamParameters,
        PipeSourceKinesisStreamParameters,
    };

    let config = arn.map(|arn| DeadLetterConfig {
        arn: Some(arn.to_string()),
    });
    let mut parameters = PipeSourceParameters::default();
    match member {
        "KinesisStreamParameters" => {
            parameters.kinesis_stream_parameters = Some(PipeSourceKinesisStreamParameters {
                starting_position: TRIM_HORIZON_POSITION.to_string(),
                dead_letter_config: config,
                ..PipeSourceKinesisStreamParameters::default()
            });
        }
        "DynamoDBStreamParameters" => {
            parameters.dynamo_db_stream_parameters = Some(PipeSourceDynamoDBStreamParameters {
                starting_position: TRIM_HORIZON_POSITION.to_string(),
                dead_letter_config: config,
                ..PipeSourceDynamoDBStreamParameters::default()
            });
        }
        other => panic!("no stream-source parameters member named {other:?}"),
    }
    parameters
}

/// The `Source` of a pipe polling the kind of resource `member` configures: which
/// parameters member a pipe's destination is read from follows from the resource its
/// `Source` names.
fn source_of(member: &str) -> &'static str {
    match member {
        "KinesisStreamParameters" => "arn:aws:kinesis:us-east-1:000000000000:stream/orders",
        "DynamoDBStreamParameters" => {
            "arn:aws:dynamodb:us-east-1:000000000000:table/orders/stream/2026-01-01T00:00:00.000"
        }
        other => panic!("no stream-source parameters member named {other:?}"),
    }
}

/// RULE: a configured dead-letter destination is read from the source-parameters member
/// of the kind of resource the pipe's `Source` names — both stream sources declare
/// `DeadLetterConfig` under the same shape — and one naming neither an Amazon SQS queue
/// nor an Amazon SNS topic is refused, while a configuration naming no destination
/// refuses nothing.
///
/// The rows differ along which member carries the configuration and along what its ARN
/// names, which is what the rule generalises over.
#[test]
fn a_dead_letter_destination_is_read_from_either_stream_sources_parameters() {
    // (case, the member, the configured ARN, whether it is refused)
    let rows: [(&str, &str, Option<&str>, bool); 8] = [
        (
            "a kinesis source naming a queue",
            "KinesisStreamParameters",
            Some("arn:aws:sqs:us-east-1:000000000000:dead-letters"),
            false,
        ),
        (
            "a kinesis source naming a topic",
            "KinesisStreamParameters",
            Some("arn:aws:sns:us-east-1:000000000000:dead-letters"),
            false,
        ),
        (
            "a kinesis source naming a stream",
            "KinesisStreamParameters",
            Some("arn:aws:kinesis:us-east-1:000000000000:stream/dead-letters"),
            true,
        ),
        (
            "a kinesis source naming nothing",
            "KinesisStreamParameters",
            None,
            false,
        ),
        (
            "a kinesis source naming the empty string",
            "KinesisStreamParameters",
            Some(""),
            false,
        ),
        (
            "a dynamodb-stream source naming a queue",
            "DynamoDBStreamParameters",
            Some("arn:aws:sqs:us-east-1:000000000000:dead-letters"),
            false,
        ),
        (
            "a dynamodb-stream source naming a function",
            "DynamoDBStreamParameters",
            Some("arn:aws:lambda:us-east-1:000000000000:function:dead-letters"),
            true,
        ),
        (
            "a dynamodb-stream source naming nothing",
            "DynamoDBStreamParameters",
            None,
            false,
        ),
    ];
    for (case, member, arn, refused) in rows {
        let parameters = configured(member, arn);
        let source = source_of(member);
        let answered = dead_letter_refusal(source, Some(&parameters));
        assert_eq!(
            answered.is_some(),
            refused,
            "case {case:?}: expected refused={refused}, got {answered:?}"
        );
        if let (Some(reason), Some(arn)) = (&answered, arn) {
            // One fixed sentence for the class, naming no part of the configuration.
            assert_eq!(
                reason,
                "Input parameter is invalid from the request due to : The service \
                     specified by the TargetArn isn't supported as a destination.",
                "case {case:?}: expected the unsupported-destination sentence, got \
                     {reason:?}"
            );
            assert!(
                !reason.contains(arn),
                "case {case:?}: the refusal names no part of the configuration, it names \
                     {arn}: {reason:?}"
            );
        }
        // A QUEUE source's parameters carry no such member at all, so the same
        // configuration read for one is no destination.
        let unread = dead_letter_refusal(
            "arn:aws:sqs:us-east-1:000000000000:orders",
            Some(&parameters),
        );
        assert!(
            unread.is_none(),
            "case {case:?}: a queue source configures no dead-letter destination, got \
                 {unread:?}"
        );
    }
    assert!(
        dead_letter_refusal(source_of("KinesisStreamParameters"), None).is_none(),
        "a configuration with no source parameters at all configures no destination"
    );
}

/// RULE: a shard has ONE position, so an attempt that processed part of the batch read
/// from it leaves that shard read on from the FIRST record it did not process: the
/// position moves through the run of processed records at the HEAD of the batch and no
/// further, and not at all when the batch's own first record was not processed.
///
/// The rows differ along which records of the batch the attempt processed, which is what
/// the rule generalises over: all of them, none, a prefix, a suffix, and a prefix with a
/// gap after it.
#[test]
fn a_shard_is_read_on_from_the_first_record_the_attempt_did_not_process() {
    let batch: Vec<String> = ["s-1", "s-2", "s-3", "s-4"]
        .iter()
        .map(|id| (*id).to_string())
        .collect();
    // (case, the records the attempt processed, the position the shard reads on from)
    let rows: [(&str, &[&str], Option<&str>); 6] = [
        ("every record", &["s-1", "s-2", "s-3", "s-4"], Some("s-4")),
        ("no record", &[], None),
        ("the first two", &["s-1", "s-2"], Some("s-2")),
        ("the last two", &["s-3", "s-4"], None),
        ("the first and the third", &["s-1", "s-3"], Some("s-1")),
        ("all but the first", &["s-2", "s-3", "s-4"], None),
    ];
    for (case, processed, expected) in rows {
        let processed: BTreeSet<&str> = processed.iter().copied().collect();
        let through = checkpointed_through(&batch, &processed);
        assert_eq!(
            through, expected,
            "case {case:?}: expected the shard read on from {expected:?}, got {through:?}"
        );
    }
}

/// RULE: a poller that failed a batch leaves its source alone only for
/// [`RELEASED_RECORD_GRACE`] from the instant the records it failed come BACK to that
/// source — the span another consumer has to see the release and take them — and reads
/// that source as usual before and after it, because while the checkout lasts the source
/// is hiding those records from every consumer anyway.
///
/// The rows differ along where `now` falls relative to that instant, which is what the
/// rule generalises over: no failed batch at all, before the records come back, the
/// instant they do, inside the grace, its last moment and past it.
#[test]
fn a_failed_batch_leaves_its_source_alone_only_while_its_records_are_back_on_it() {
    let back = Instant::now();
    // (case, when a failed batch's records come back, now, whether the source is left
    // alone)
    let rows: [(&str, Option<Instant>, Instant, bool); 6] = [
        ("no batch has failed", None, back, false),
        (
            "the records are still checked out",
            Some(back),
            back - Duration::from_millis(1),
            false,
        ),
        ("the records have just come back", Some(back), back, true),
        (
            "inside the grace",
            Some(back),
            back + RELEASED_RECORD_GRACE / 2,
            true,
        ),
        (
            "the last moment of the grace",
            Some(back),
            back + RELEASED_RECORD_GRACE - Duration::from_millis(1),
            true,
        ),
        (
            "the grace has run",
            Some(back),
            back + RELEASED_RECORD_GRACE,
            false,
        ),
    ];
    for (case, records_come_back, now, expected) in rows {
        let answered = leaves_source_alone(records_come_back, now);
        assert_eq!(
            answered, expected,
            "case {case:?}: expected the source left alone: {expected}, got {answered}"
        );
    }
}

/// The record envelope the template rows below are rendered against: an Amazon SQS
/// record as the source stage builds one.
fn record() -> Value {
    json!({
        "messageId": "4fd2-1",
        "body": "order-7",
        "attributes": { "MessageGroupId": "orders", "SequenceNumber": 7 },
        "eventSource": "aws:sqs",
    })
}

/// The pipe the renders below belong to: what the reserved variables of a template
/// render to. No row here names one — those are `input_template`'s own tests — so
/// only its presence matters.
fn pipe() -> PipeVariables<'static> {
    PipeVariables {
        pipe_arn: "arn:aws:pipes:us-west-2:000000000000:pipe/orders",
        pipe_name: "orders",
        source_arn: "arn:aws:sqs:us-west-2:000000000000:orders",
        enrichment_arn: "",
        target_arn: "arn:aws:sqs:us-west-2:000000000000:results",
    }
}

/// RULE: an `InputTemplate` is what the stage it belongs to is handed INSTEAD of the
/// event: each `<$.…>` placeholder contributes the value that path selects in the
/// event, a template that renders JSON text is handed over as that JSON, and one that
/// does not is handed over as the text it spells out.
///
/// The rows differ along the form of the template, which is what the rule generalises
/// over: one bare placeholder, a quoted one, placeholders inside a JSON object, a
/// template with no placeholder at all, and text around a placeholder.
#[test]
fn an_input_template_is_what_the_stage_is_handed() {
    let event = record();
    // (case, the template, what the stage is handed)
    let rows: Vec<(&str, &str, Value)> = vec![
        ("the-body-alone", "<$.body>", json!("order-7")),
        ("the-body-quoted", "\"<$.body>\"", json!("order-7")),
        ("the-whole-event", "<$>", record()),
        (
            "an-object-of-two-values",
            r#"{"order": "<$.body>", "from": "<$.attributes.MessageGroupId>"}"#,
            json!({"order": "order-7", "from": "orders"}),
        ),
        (
            "an-unquoted-number",
            r#"{"seq": <$.attributes.SequenceNumber>}"#,
            json!({"seq": 7}),
        ),
        (
            "a-nested-value",
            r#"{"group": <$.attributes.MessageGroupId>}"#,
            json!({"group": "orders"}),
        ),
        ("a-constant-object", r#"{"fixed": true}"#, json!({"fixed": true})),
        ("a-constant-text", "nothing to read", json!("nothing to read")),
        (
            "text-around-a-placeholder",
            "order <$.body> received",
            json!("order order-7 received"),
        ),
        // Inside a JSON string with text around it: the template's own quotes quote
        // the value, so the render is that string.
        (
            "a-quoted-placeholder-with-text",
            "\"order <$.body> received\"",
            json!("order order-7 received"),
        ),
        (
            "a-quoted-placeholder-with-text-in-an-object",
            r#"{"text": "order <$.body> from <$.attributes.MessageGroupId>"}"#,
            json!({"text": "order order-7 from orders"}),
        ),
    ];
    for (case, template, expected) in rows {
        let rendered = render_template(template, &event, &pipe())
            .unwrap_or_else(|error| panic!("case {case:?}: {error}"));
        assert_eq!(
            rendered.value(),
            &expected,
            "case {case:?}: expected {expected}, got {:?}",
            rendered.body()
        );
    }
}

/// RULE: a template whose placeholder selects no one value of the event renders the
/// EMPTY STRING for it — never the path itself — and the render succeeds, so the event
/// is delivered with that placeholder filled by nothing.
///
/// The rows differ along where the unresolved placeholder stands (as a JSON value,
/// inside a string literal, in a template that is not JSON text) and what else the
/// template carries beside it.
#[test]
fn a_template_placeholder_that_selects_nothing_renders_the_empty_string() {
    let event = record();
    // (case, the template, the bytes the stage is handed)
    let rows: Vec<(&str, &str, &str)> = vec![
        ("absent-as-the-whole-template", "<$.detail>", ""),
        (
            "absent-as-a-json-value",
            r#"{"x": <$.attributes.Absent>}"#,
            r#"{"x": ""}"#,
        ),
        (
            "absent-inside-a-string-literal",
            r#"{"x": "<$.attributes.Absent>"}"#,
            r#"{"x": ""}"#,
        ),
        (
            "absent-beside-a-path-that-resolves",
            r#"{"x": "<$.detail>", "id": "<$.messageId>"}"#,
            r#"{"x": "", "id": "4fd2-1"}"#,
        ),
        (
            "absent-in-a-text-template",
            "detail=<$.detail>;",
            "detail=;",
        ),
    ];
    for (case, template, expected) in rows {
        let rendered = render_template(template, &event, &pipe())
            .unwrap_or_else(|error| panic!("case {case:?}: {error}"));
        assert_eq!(
            rendered.body(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            rendered.body()
        );
    }
}

/// RULE: what a template renders for ONE event is bounded, however many times it
/// names a value of that event, and a template longer than one may carry is refused
/// rather than walked.
#[test]
fn a_template_that_renders_too_much_fails_the_render() {
    // A big event, named by as many placeholders as a bounded template holds: each
    // one is three bytes of template and a whole event of payload.
    let event = json!({ "body": "x".repeat(8 * 1024) });
    let template = "<$>".repeat(2 * 1024);
    let outcome = render_template(&template, &event, &pipe());
    assert!(
        outcome.is_err(),
        "case amplified: expected the render to be refused, got {} byte(s)",
        outcome.map(|rendered| rendered.body().len()).unwrap_or(0)
    );
    // And the template's own length is a bound of its own.
    let too_long = "a".repeat(MAX_TEMPLATE_BYTES + 1);
    let outcome = render_template(&too_long, &event, &pipe());
    assert!(
        outcome.is_err(),
        "case past-the-template-bound: expected the render to be refused, got {outcome:?}"
    );
    let at_the_bound = "a".repeat(MAX_TEMPLATE_BYTES);
    let outcome = render_template(&at_the_bound, &event, &pipe());
    assert!(
        outcome.is_ok(),
        "case at-the-template-bound: expected a template of {MAX_TEMPLATE_BYTES} bytes to \
             render, got {outcome:?}"
    );
}

/// RULE: a `<…>` span that is not a JSON path is not a placeholder, so a template may
/// carry the characters for any other reason and is handed over as written — and a
/// stray `<` does not swallow the placeholder behind it.
#[test]
fn a_span_that_is_not_a_path_is_left_as_written() {
    let event = record();
    // (case, the template, what the stage is handed)
    let rows: Vec<(&str, &str, Value)> = vec![
        ("not-a-path", "a < b and c > d", json!("a < b and c > d")),
        (
            "a-stray-open-before-a-placeholder",
            "a < b <$.body>",
            json!("a < b order-7"),
        ),
        (
            "a-stray-open-inside-an-object",
            r#"{"text": "a < b <$.body>"}"#,
            json!({"text": "a < b order-7"}),
        ),
        // A placeholder nothing closes is not one either: the template is text.
        (
            "an-unterminated-placeholder",
            "<$.body",
            json!("<$.body"),
        ),
    ];
    for (case, template, expected) in rows {
        let rendered = render_template(template, &event, &pipe())
            .unwrap_or_else(|error| panic!("case {case:?}: {error}"));
        assert_eq!(
            rendered.value(),
            &expected,
            "case {case:?}: expected {expected}, got {:?}",
            rendered.body()
        );
    }
}

/// RULE: a target parameter's value is used AS CONFIGURED unless it is a JSON path
/// into the event, in which case the value the path selects in the event is what the
/// delivery carries.
///
/// The rows differ along the form of the configured value and the type of the node a
/// path selects, which is what the rule generalises over.
#[test]
fn a_target_parameter_is_the_literal_or_what_its_path_selects() {
    let event = json!({
        "messageId": "4fd2-1",
        "body": "{\"n\":1}",
        "attributes": { "MessageGroupId": "orders", "SequenceNumber": 7 },
        "deep": { "flag": true },
    });
    // (case, configured value, the value one delivery carries)
    let rows: Vec<(&str, Option<&str>, Option<&str>)> = vec![
        ("configures-none", None, None),
        ("a-literal", Some("orders"), Some("orders")),
        // A literal is never read as a path, even when it looks like one in part.
        ("a-literal-with-a-dollar", Some("group$1"), Some("group$1")),
        ("a-path-to-a-string", Some("$.messageId"), Some("4fd2-1")),
        (
            "a-path-into-an-object",
            Some("$.attributes.MessageGroupId"),
            Some("orders"),
        ),
        (
            "a-path-to-a-number",
            Some("$.attributes.SequenceNumber"),
            Some("7"),
        ),
        ("a-path-to-a-boolean", Some("$.deep.flag"), Some("true")),
    ];
    for (case, configured, expected) in rows {
        let resolved = resolved_parameter(MESSAGE_GROUP_ID, configured, &event)
            .unwrap_or_else(|error| panic!("case {case:?}: {error}"));
        assert_eq!(
            resolved.as_deref(),
            expected,
            "case {case:?}: expected {expected:?}, got {resolved:?}"
        );
    }
}

/// RULE: a path that does not select ONE value of the event is a failed delivery —
/// the record stays on the source — and never a message carrying the path itself.
#[test]
fn a_path_that_selects_no_one_value_fails_the_delivery() {
    let event = json!({ "a": [1, 2], "b": { "c": "x" } });
    // (case, the configured path)
    let rows: Vec<(&str, &str)> = vec![
        ("absent", "$.missing"),
        ("several", "$.a[*]"),
        ("an-array", "$.a"),
        ("an-object", "$.b"),
    ];
    for (case, configured) in rows {
        let outcome = resolved_parameter(MESSAGE_GROUP_ID, Some(configured), &event);
        assert!(
            outcome.is_err(),
            "case {case:?}: expected the delivery to fail, got {outcome:?}"
        );
    }
}

/// RULE: what an enrichment RETURNS is what the target stage delivers — the
/// elements of a returned array (however many), the one value a returned object or
/// scalar is, and nothing at all for an answer that carries no value.
///
/// The rows differ along the shape of the answer, which is what the rule
/// generalises over: the empty answer, an empty array, one object, several objects,
/// a scalar, and `null`.
#[test]
fn an_enrichment_answer_is_read_as_the_events_it_returned() {
    let rows: Vec<(&str, &str, usize)> = vec![
        ("no-answer", "", 0),
        ("blank-answer", "   ", 0),
        ("null", "null", 0),
        ("empty-array", "[]", 0),
        ("one-aggregate", r#"[{"batch_len":3}]"#, 1),
        ("three-events", r#"[{"a":1},{"a":2},{"a":3}]"#, 3),
        ("bare-object", r#"{"a":1}"#, 1),
        ("bare-string", r#""text""#, 1),
    ];
    for (case, answer, expected) in rows {
        let events = enrichment_events(answer.as_bytes(), "arn:aws:lambda:us-west-2::function:e")
            .unwrap_or_else(|error| panic!("case {case:?}: {}", error.detail));
        assert_eq!(
            events.len(),
            expected,
            "case {case:?}: expected {expected} event(s), got {events:?}"
        );
    }
}

/// RULE: an answer that is not JSON at all is a failed enrichment, not zero events —
/// the batch must not be reported as delivered.
#[test]
fn an_enrichment_answer_that_is_not_json_is_a_failure() {
    let outcome = enrichment_events(b"not json", "arn:aws:lambda:us-west-2::function:e");
    assert!(
        outcome.is_err(),
        "case not-json: expected a failure, got {outcome:?}"
    );
}

/// RULE: a target message carries ONE event: the text of a string event, the JSON of
/// any other — never a wrapper this emulator invented.
#[test]
fn a_target_body_is_the_one_event_it_delivers() {
    let rows: Vec<(&str, Value, &str)> = vec![
        ("string", json!("hello"), "hello"),
        ("object", json!({"a":1}), r#"{"a":1}"#),
        ("number", json!(7), "7"),
    ];
    for (case, event, expected) in rows {
        let body = target_body(&event);
        assert_eq!(
            body, expected,
            "case {case:?}: expected {expected:?}, got {body:?}"
        );
    }
}

/// RULE: a JSON path reads a record's message body in the format its producer sent it
/// in — a body spelling a JSON document is the document it parses to, so a path names
/// what is inside it, and a body spelling none is the text it carries — while every
/// other member of the envelope is read exactly as it was built.
///
/// The rows differ along what the rule generalises over: the format of the body
/// (object, list, bare scalar, quoted string, plain text, not-quite-JSON), how deep
/// the path reaches into it, the type of the value it selects, an envelope with no
/// body member at all, and a path that reaches outside the body.
#[test]
fn a_path_reads_a_record_body_in_the_format_it_was_sent_in() {
    // (case, the envelope, the path, what it selects — `None` for a path that selects
    // no one value)
    let rows: Vec<(&str, Value, &str, Option<Value>)> = vec![
        (
            "a-member-of-a-json-object-body",
            json!({ "body": r#"{"id": "a-7", "type": "order"}"# }),
            "$.body.id",
            Some(json!("a-7")),
        ),
        (
            "a-number-member-of-a-json-object-body",
            json!({ "body": r#"{"count": 3}"# }),
            "$.body.count",
            Some(json!(3)),
        ),
        (
            "a-nested-member-of-a-json-object-body",
            json!({ "body": r#"{"order": {"id": "deep-1"}}"# }),
            "$.body.order.id",
            Some(json!("deep-1")),
        ),
        (
            "the-whole-json-body",
            json!({ "body": r#"{"id": "a-7"}"# }),
            "$.body",
            Some(json!({ "id": "a-7" })),
        ),
        (
            "an-element-of-a-json-list-body",
            json!({ "body": r#"[{"id": "first"}, {"id": "second"}]"# }),
            "$.body[1].id",
            Some(json!("second")),
        ),
        (
            // A body spelling no document is the text it is, so a path INTO it selects
            // nothing and the body itself is that text.
            "a-plain-text-body",
            json!({ "body": "not json at all" }),
            "$.body",
            Some(json!("not json at all")),
        ),
        (
            "a-member-of-a-plain-text-body",
            json!({ "body": "not json at all" }),
            "$.body.id",
            None,
        ),
        (
            // A bare scalar names nothing to descend into: the body is its text.
            "a-bare-number-body",
            json!({ "body": "17" }),
            "$.body",
            Some(json!("17")),
        ),
        (
            "a-quoted-json-string-body",
            json!({ "body": "\"quoted\"" }),
            "$.body",
            Some(json!("\"quoted\"")),
        ),
        (
            "a-body-that-is-almost-json",
            json!({ "body": "{not-valid-json" }),
            "$.body",
            Some(json!("{not-valid-json")),
        ),
        (
            // Every other member is read as it was built, body or no body.
            "a-member-beside-the-body",
            json!({ "body": r#"{"id": "a-7"}"#, "messageId": "m-1" }),
            "$.messageId",
            Some(json!("m-1")),
        ),
        (
            "an-envelope-with-no-body-member",
            json!({ "dynamodb": { "Keys": { "pk": { "S": "k" } } } }),
            "$.dynamodb.Keys.pk.S",
            Some(json!("k")),
        ),
    ];
    for (case, event, path, expected) in rows {
        let view = path_view(&event);
        let selected = ::service_common::json_reference_path::select(path, view.as_ref());
        assert_eq!(
            selected, expected.as_ref(),
            "case {case:?}: expected {path} to select {expected:?}, got {selected:?}"
        );
    }
}

/// RULE: reading a record for its paths changes nothing a stage handed the event
/// itself receives — the envelope keeps the message body as the producer sent it.
#[test]
fn reading_a_record_for_its_paths_leaves_the_envelope_as_sent() {
    // (case, the body as sent)
    let rows: Vec<(&str, &str)> = vec![
        ("a-json-object", r#"{"id": "a-7"}"#),
        ("a-json-list", "[1, 2, 3]"),
        ("plain-text", "a plain body"),
    ];
    for (case, body) in rows {
        let event = json!({ "body": body, "eventSource": "aws:sqs" });
        let view = path_view(&event);
        assert_eq!(
            event["body"],
            json!(body),
            "case {case:?}: expected the envelope to keep the body as sent, got {event}"
        );
        assert_eq!(
            view["eventSource"],
            json!("aws:sqs"),
            "case {case:?}: expected every other member read as built, got {}",
            view.as_ref()
        );
    }
}

/// RULE: a template placeholder and a target parameter read the SAME record, so a
/// path into a valid-JSON message body renders the member it names through either —
/// and the render is the value itself, unquoted where the template does not quote it.
///
/// The render is handed the envelope AS SENT, which is what [`render_template`] takes
/// (it reads the record both ways itself); the target parameter is resolved against the
/// path view, which is what its own reader takes.
#[test]
fn a_path_into_a_json_body_renders_the_member_it_names() {
    let event = json!({
        "messageId": "4fd2-1",
        "body": r#"{"id": "a-7", "count": 3, "group": "orders"}"#,
        "eventSource": "aws:sqs",
    });
    let view = path_view(&event);
    // (case, the template, what the stage is handed)
    let rows: Vec<(&str, &str, Value)> = vec![
        ("a-scalar-member", "<$.body.id>", json!("a-7")),
        ("a-number-member", "<$.body.count>", json!(3)),
        (
            "a-member-inside-an-object",
            r#"{"order": "<$.body.id>", "n": <$.body.count>}"#,
            json!({"order": "a-7", "n": 3}),
        ),
        (
            "the-body-itself",
            "<$.body>",
            json!({"id": "a-7", "count": 3, "group": "orders"}),
        ),
    ];
    for (case, template, expected) in rows {
        let rendered = render_template(template, &event, &pipe())
            .unwrap_or_else(|error| panic!("case {case:?}: {error}"));
        assert_eq!(
            rendered.value(),
            &expected,
            "case {case:?}: expected {expected}, got {:?}",
            rendered.body()
        );
    }
    let resolved = resolved_parameter(MESSAGE_GROUP_ID, Some("$.body.group"), view.as_ref())
        .unwrap_or_else(|error| panic!("case a-parameter-into-the-body: {error}"));
    assert_eq!(
        resolved.as_deref(),
        Some("orders"),
        "case a-parameter-into-the-body: expected the body's group, got {resolved:?}"
    );
}
