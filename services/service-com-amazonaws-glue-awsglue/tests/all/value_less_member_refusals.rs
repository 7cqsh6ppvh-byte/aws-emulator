// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH error a Glue operation refuses a member it was supplied no
//! value for with.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rule under test: two layers refuse a request that supplies NO VALUE for a required
//! member — the member absent from the body, or a string or a collection sent empty — and
//! which one answers is a property of the MEMBER. The member naming the resource the call
//! addresses is the one the operation resolves itself, so a request carrying none for it is
//! refused with that operation's OWN modelled `InvalidInputException` (HTTP 400), the error
//! class its modelled error union carries, and where the API words that check with nothing
//! the refusal carries no message member of either spelling, so the error class is the
//! whole refusal. Every OTHER member of the same operation keeps the cross-service
//! constraint validator's `ValidationException` and its validation envelope — as does a
//! value that merely breaks some other bound of the member the operation does judge.
//!
//! The rows differ along what the rule generalises over: which operation read the member,
//! which member of it carried no value (the identifier the call addresses, another
//! identifier, a batch collection), which of the two ways a request can supply none was
//! used, how many of the operation's members were left without one, and whether the member
//! Glue judges is one it words with a sentence or with nothing at all.

use serde_json::{json, Value};

use crate::wire::{call, constraint_message, emulator, error_code, ok};

/// The widest value these identifier members accept: `NameString`, `HashString` and
/// `IdString` are each modelled `length 1..255`
/// (`smithy_query(query="operation",operation="BatchStopJobRun,CancelMLTaskRun")`). Written
/// here independently of the service, so the suite pins the bound and not the code.
const MAX_ID_CHARS: usize = 255;

/// A run id of the shape a start mints, for a request that has to carry a well-formed one.
const A_RUN_ID: &str = "jr_00000000000000000000000000000000";

/// One request that supplies no value for a member, and the operation that reads it.
struct ValueLessRow {
    case: &'static str,
    operation: &'static str,
    request: Value,
}

/// The member each of these operations addresses its resource by, supplied no value in both
/// of the two ways a request can supply none — and, for one of them, the request that
/// supplies none for that member and for another member at once.
fn addressing_member_rows() -> Vec<ValueLessRow> {
    vec![
        ValueLessRow {
            case: "BatchStopJobRun with an empty JobName",
            operation: "BatchStopJobRun",
            request: json!({ "JobName": "", "JobRunIds": [A_RUN_ID] }),
        },
        ValueLessRow {
            case: "BatchStopJobRun with no JobName at all",
            operation: "BatchStopJobRun",
            request: json!({ "JobRunIds": [A_RUN_ID] }),
        },
        ValueLessRow {
            case: "CancelMLTaskRun with an empty TransformId",
            operation: "CancelMLTaskRun",
            request: json!({ "TransformId": "", "TaskRunId": "tr_00" }),
        },
        ValueLessRow {
            case: "CancelMLTaskRun with no TransformId at all",
            operation: "CancelMLTaskRun",
            request: json!({ "TaskRunId": "tr_00" }),
        },
        ValueLessRow {
            case: "CancelMLTaskRun with neither identifier supplied",
            operation: "CancelMLTaskRun",
            request: json!({}),
        },
        ValueLessRow {
            case: "BatchStopJobRun with neither member supplied",
            operation: "BatchStopJobRun",
            request: json!({}),
        },
    ]
}

/// No value for the member an operation addresses its resource by is that operation's own
/// modelled error, stated with nothing else: the class a client's modelled error union
/// carries, and no message member.
#[tokio::test]
async fn no_value_for_the_addressing_member_is_the_operations_own_modelled_error() {
    let router = emulator();

    for row in addressing_member_rows() {
        let (status, body) = call(&router, row.operation, &row.request).await;
        assert_eq!(
            status, 400,
            "case {:?}: a member supplied no value is refused with 400, got {status} with \
             {body}",
            row.case
        );
        assert!(
            error_code(&body).ends_with("InvalidInputException"),
            "case {:?}: expected the operation's own InvalidInputException, got {} in {body}",
            row.case,
            error_code(&body)
        );
        // Neither spelling of a message member: the modelled `Message` this API states no
        // sentence in, and the lowercase `message` the constraint validator's refusal
        // carries.
        assert!(
            body.get("Message").is_none(),
            "case {:?}: this refusal states no Message, got {body}",
            row.case
        );
        assert!(
            body.get("message").is_none(),
            "case {:?}: this refusal is not the validator's, so it carries no lowercase \
             message, got {body}",
            row.case
        );
    }
}

/// No value for a member the operation does NOT judge itself keeps the constraint
/// validator's refusal: `ValidationException`, whose lowercase `message` carries the
/// validation envelope quoting the value sent, naming the member and the bound it broke.
/// The two layers divide one operation's members, so this is the other side of the suite
/// above.
#[tokio::test]
async fn no_value_for_another_member_keeps_the_constraint_refusal() {
    let router = emulator();

    // (case, operation, request, the value the clause quotes, the member path it names).
    let rows: Vec<(&str, &str, Value, &str, &str)> = vec![
        (
            "CancelMLTaskRun with an empty TaskRunId",
            "CancelMLTaskRun",
            json!({ "TransformId": "tfm_00", "TaskRunId": "" }),
            "",
            "taskRunId",
        ),
        (
            "BatchStopJobRun with an empty JobRunIds",
            "BatchStopJobRun",
            json!({ "JobName": "value-less-job", "JobRunIds": [] }),
            // A collection is quoted as the collection the request carried, which for an
            // empty list is the empty list.
            "[]",
            "jobRunIds",
        ),
    ];

    for (case, operation, request, value, member_path) in &rows {
        let (status, body) = call(&router, operation, request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a member supplied no value is refused, got {status} with {body}"
        );
        assert!(
            error_code(&body).ends_with("ValidationException"),
            "case {case:?}: expected the validator's ValidationException, got {} in {body}",
            error_code(&body)
        );
        assert_eq!(
            constraint_message(&body),
            format!(
                "1 validation error detected: Value '{value}' at '{member_path}' failed to \
                 satisfy constraint: Member must have length greater than or equal to 1"
            ),
            "case {case:?}: unexpected wording"
        );
    }
}

/// The member split holds over an operation whose value-less member Glue judges WITH a
/// sentence too: a batch delete carrying no `DatabaseName` is the catalog's own requirement,
/// in the operation's modelled error with the sentence the catalog words that check with —
/// the sentence belongs to the member a request addresses the database by, whichever
/// operation carries it ([`crate::catalog_input_refusals`] pins it on the database and table
/// surfaces) — while the same request carrying no `TableName` keeps the validator's
/// envelope, because no recording words that member's omission.
#[tokio::test]
async fn the_member_split_holds_over_a_judged_member_with_a_sentence() {
    let router = emulator();

    // The sentence the catalog refuses a `DatabaseName` — the member addressing the database
    // an operation works in — supplied no value with. Written out here so the suite pins the
    // wording rather than restating the service's constant.
    const DATABASE_NAME_REQUIRED: &str = "Database name is required";

    for (case, request) in [
        (
            "BatchDeletePartition with an empty DatabaseName",
            json!({
                "DatabaseName": "",
                "TableName": "events",
                "PartitionsToDelete": [],
            }),
        ),
        (
            "BatchDeletePartition with no DatabaseName at all",
            json!({ "TableName": "events", "PartitionsToDelete": [] }),
        ),
    ] {
        let (status, body) = call(&router, "BatchDeletePartition", &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a member supplied no value is refused, got {status} with {body}"
        );
        assert!(
            error_code(&body).ends_with("InvalidInputException"),
            "case {case:?}: expected the operation's own InvalidInputException, got {} in \
             {body}",
            error_code(&body)
        );
        assert_eq!(
            body.get("Message").and_then(Value::as_str),
            Some(DATABASE_NAME_REQUIRED),
            "case {case:?}: expected the catalog's own sentence, got {body}"
        );
    }

    // The other member of the same request: no sentence of Glue's own, so the validator
    // answers it in its own envelope, quoting the value sent.
    let (status, body) = call(
        &router,
        "BatchDeletePartition",
        &json!({
            "DatabaseName": "value_less_db",
            "TableName": "",
            "PartitionsToDelete": [],
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "an empty TableName is refused, got {status} with {body}"
    );
    assert!(
        error_code(&body).ends_with("ValidationException"),
        "expected the validator's ValidationException, got {} in {body}",
        error_code(&body)
    );
    assert_eq!(
        constraint_message(&body),
        "1 validation error detected: Value '' at 'tableName' failed to satisfy constraint: \
         Member must have length greater than or equal to 1",
        "unexpected wording for an empty TableName"
    );
}

/// A value PAST the modelled maximum of the member an operation DOES judge is the
/// validator's refusal too: only the omission is the operation's own, so the same member
/// answers in two classes depending on what was wrong with it.
#[tokio::test]
async fn a_value_past_the_modelled_maximum_keeps_the_constraint_refusal() {
    let router = emulator();
    let too_long = "x".repeat(MAX_ID_CHARS + 1);

    // (case, operation, request, the member path the clause names).
    let rows: Vec<(&str, &str, Value, &str)> = vec![
        (
            "BatchStopJobRun with a JobName past the maximum",
            "BatchStopJobRun",
            json!({ "JobName": too_long, "JobRunIds": [A_RUN_ID] }),
            "jobName",
        ),
        (
            "CancelMLTaskRun with a TransformId past the maximum",
            "CancelMLTaskRun",
            json!({ "TransformId": too_long, "TaskRunId": "tr_00" }),
            "transformId",
        ),
        (
            "CancelMLTaskRun with a TaskRunId past the maximum",
            "CancelMLTaskRun",
            json!({ "TransformId": "tfm_00", "TaskRunId": too_long }),
            "taskRunId",
        ),
    ];

    for (case, operation, request, member_path) in &rows {
        let (status, body) = call(&router, operation, request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a value past the maximum is refused, got {status} with {body}"
        );
        assert!(
            error_code(&body).ends_with("ValidationException"),
            "case {case:?}: expected the validator's ValidationException, got {} in {body}",
            error_code(&body)
        );
        assert_eq!(
            constraint_message(&body),
            format!(
                "1 validation error detected: Value '{too_long}' at '{member_path}' failed to \
                 satisfy constraint: Member must have length less than or equal to \
                 {MAX_ID_CHARS}"
            ),
            "case {case:?}: unexpected wording"
        );
    }
}

/// A request that supplies a value for every member reaches the operation's own behaviour,
/// so the refusals above are decisions about the input and not a blanket: the batch stop
/// answers per named run, and the cancellation reaches the lookup and misses there.
#[tokio::test]
async fn a_member_that_carries_a_value_reaches_the_operations_own_behaviour() {
    let router = emulator();

    let answer = ok(
        &router,
        "BatchStopJobRun",
        &json!({ "JobName": "no-such-etl-job", "JobRunIds": [A_RUN_ID] }),
    )
    .await;
    assert_eq!(
        answer
            .get("Errors")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or_default(),
        1,
        "a well-formed stop is served and reports its named run, got {answer}"
    );

    let (status, body) = call(
        &router,
        "CancelMLTaskRun",
        &json!({ "TransformId": "tfm_00", "TaskRunId": "tr_00" }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a cancellation naming no transform misses, got {status} with {body}"
    );
    assert!(
        error_code(&body).ends_with("EntityNotFoundException"),
        "a well-formed address must reach the lookup, got {} in {body}",
        error_code(&body)
    );
}
