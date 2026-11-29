// SPDX-License-Identifier: CC0-1.0

//! How this plane WORDS and NAMES a request it refuses before anything is stored.
//!
//! Two rules are under test, each over a table of requests rather than over one:
//!
//! 1. A refusal the request-validation layer raises in FRONT of the service — a value
//!    outside a modelled constraint, a required member the request never sent — is answered
//!    400 in the counted envelope that layer words (`N validation error(s) detected: …`),
//!    under the client-input error shape the OPERATION declares rather than the generic one
//!    the framework's boundary renderer names, in the `x-amzn-errortype` header a restJson1
//!    client resolves the shape from AND in the body's own discriminator. A value outside an
//!    ENUMERATED type additionally lists that type's admissible values, in the order the
//!    layer's own table of them is walked (ascending bucket of each value's string hash) and
//!    NOT in the order the model declares them in — so the listing belongs to the enumerated
//!    type and is the same wherever that type is carried.
//!
//! 2. A refusal one of this plane's HANDLERS decides keeps the shape that handler returned.
//!    A `stepTimeoutInMinutes` the member does not admit is one such refusal, and the
//!    sentence it states names the member and the rejected value and no bound — the same
//!    sentence from both operations that accept the member, whatever each of them admits.
//!
//! 3. An `executionNumber` that names no execution ordinal is such a refusal too, and it is
//!    decided from the REQUEST alone: it runs ahead of the thing/job lookup, so the same
//!    400 answers it whether or not the request names an execution that exists, and the
//!    sentence it states is fixed text that carries nothing of the request at all.
//!
//! Every request goes over the wire (restJson1 through the multi-service router), so what is
//! asserted is the status, the body and the header a device agent or an SDK actually reads.

use serde_json::{json, Value};
use service_common::validation_message::hashed_enum_order;
use service_com_amazonaws_iotjobsdataplane_iotlaserthingjobmanagerexternalservice::ops::types::JOB_EXECUTION_STATUS_VALUES;
use service_com_amazonaws_iotjobsdataplane_iotlaserthingjobmanagerexternalservice::state::FIRST_EXECUTION_NUMBER;

use crate::support::{Answered, Emulator, COMMAND_ARN};

/// The client-input error the four device-facing operations declare
/// (`smithy_query(query="digest")`: `UpdateJobExecution`, `DescribeJobExecution`,
/// `GetPendingJobExecutions` and `StartNextPendingJobExecution` each declare
/// `InvalidRequestException`, `@httpError 400`), and therefore the shape a refusal of one of
/// them is resolved by — whether the boundary raised it or the handler decided it.
const INVALID_REQUEST: &str = "InvalidRequestException";

/// The shape `StartCommandExecution` declares for the same class
/// (`smithy_query(query="digest")`: `ValidationException`, `@httpError 400`), which is also
/// the shape the framework's boundary renderer names — so that operation's boundary refusals
/// are already resolved by the shape it models.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The opening of the counted envelope the validation layer words one finding in.
const ONE_FINDING: &str = "1 validation error detected: ";

/// The order a refusal lists `JobExecutionStatus`'s admissible values in.
///
/// The values are the model's (`smithy_query(query="shape", shape="JobExecutionStatus")`:
/// QUEUED, IN_PROGRESS, SUCCEEDED, FAILED, TIMED_OUT, REJECTED, REMOVED, CANCELED) and the
/// ORDER is the one the validation layer's own table of them is walked in, which is neither
/// that declaration order nor a sort of the values. Written out here so the wire text is
/// pinned independently of the code that derives it, and cross-checked against that
/// derivation by [`the_listed_order_is_the_derivation_of_the_declared_values`].
const STATED_STATUS_VALUE_SET: &str =
    "REMOVED, SUCCEEDED, TIMED_OUT, IN_PROGRESS, QUEUED, CANCELED, FAILED, REJECTED";

/// The whole message a refusal of `value` at the `status` member states.
fn enum_refusal_message(value: &str) -> String {
    format!(
        "{ONE_FINDING}Value '{value}' at 'status' failed to satisfy constraint: \
         Member must satisfy enum value set: [{STATED_STATUS_VALUE_SET}]"
    )
}

/// The `__type` a refusal's body names, or `""` when it names none.
fn shape_of(answered: &Answered) -> &str {
    answered.body["__type"].as_str().unwrap_or("")
}

/// The `message` a refusal's body states, or `""` when it states none.
fn message_of(answered: &Answered) -> &str {
    answered.body["message"].as_str().unwrap_or("")
}

/// RULE: the order a refusal lists an enumerated type's values in is derived from the values
/// themselves — the ascending bucket of each value's own string hash — so the text pinned in
/// [`STATED_STATUS_VALUE_SET`] is not a list someone chose and a model revision that
/// reorders the type's declaration does not move it.
#[test]
fn the_listed_order_is_the_derivation_of_the_declared_values() {
    let derived = hashed_enum_order(JOB_EXECUTION_STATUS_VALUES).join(", ");
    assert_eq!(
        derived, STATED_STATUS_VALUE_SET,
        "the listed order must be the derivation over {JOB_EXECUTION_STATUS_VALUES:?}, got {derived:?}"
    );
}

/// RULE: a `status` outside `JobExecutionStatus` is refused 400 by the validation layer, in
/// its counted envelope, quoting the value the request carried and listing the type's
/// admissible values in the order that layer lists them — under the shape
/// `UpdateJobExecution` declares for a refused request, in the body and the header alike.
///
/// The rows span what the rule generalises over: the FORM of the rejected value (an unknown
/// token, a legal value in the wrong case, one with the model's own separator, a single
/// character, the empty string) and whether the named execution exists at all, since the
/// layer answers before any handler looks one up.
#[tokio::test]
async fn a_status_outside_the_enum_is_refused_with_the_listed_value_set() {
    let emulator = Emulator::new();
    let thing = "laser-enum-refusal";
    let job_id = emulator.start_command_on(thing, None).await;

    for (case, rejected) in [
        ("an unknown token", "BOGUS_STATUS"),
        ("a legal value lower-cased", "in_progress"),
        ("a legal value mis-spelled", "SUCCEDED"),
        ("a value carrying the separator", "_"),
        ("a single character", "Q"),
        ("the empty string", ""),
    ] {
        for (where_case, named) in [
            ("an execution that exists", job_id.as_str()),
            ("an execution that does not", "no-such-job"),
        ] {
            let answered = emulator
                .answer(
                    "POST",
                    &format!("/things/{thing}/jobs/{named}"),
                    Some(json!({"status": rejected})),
                )
                .await;
            assert_eq!(
                answered.status, 400,
                "case {case:?} / {where_case:?}: expected 400, got {} {}",
                answered.status, answered.body
            );
            assert_eq!(
                shape_of(&answered), INVALID_REQUEST,
                "case {case:?} / {where_case:?}: expected the body to name {INVALID_REQUEST:?}, got {}",
                answered.body
            );
            assert_eq!(
                message_of(&answered),
                enum_refusal_message(rejected),
                "case {case:?} / {where_case:?}: unexpected refusal text, got {}",
                answered.body
            );
            assert_eq!(
                answered.error_type.as_deref(),
                Some(INVALID_REQUEST),
                "case {case:?} / {where_case:?}: expected the header {INVALID_REQUEST:?}, got {:?}",
                answered.error_type
            );
        }
    }

    // Nothing was written: the execution the rows named is still queued at the version its
    // creation gave it.
    let stored = emulator.stored_execution(thing, &job_id);
    assert_eq!(
        (stored.status.as_str(), stored.version_number),
        ("QUEUED", 1),
        "a refused update must leave the execution exactly as it was, got {stored:?}"
    );
}

/// One request a constraint of this model refuses: the member path the finding names, and
/// the client-input error shape the operation it addresses declares.
struct Refused {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    member: &'static str,
    shape: &'static str,
}

/// RULE: EVERY refusal the validation layer raises — whatever constraint class, whatever
/// operation, and whether the offending value arrived in the body or in the URI — is
/// answered 400 in that layer's counted envelope, under the client-input error shape the
/// operation it addresses declares.
///
/// The rows span the constraint classes this model declares (a required member the request
/// never sent, a string past its `@length` maximum, a map below its `@length` minimum, a
/// value outside its `@pattern`, a number below its `@range` minimum) across four of the
/// five operations, both bindings a value arrives in, and BOTH shapes this model declares
/// for the class — so the rule is the operation's own shape and not one name written once.
#[tokio::test]
async fn every_constraint_class_names_the_shape_its_operation_declares() {
    let emulator = Emulator::new();
    let thing = "laser-constraint-classes";
    let job_id = emulator.start_command_on(thing, None).await;
    // `JobId` is `length 1..64` and `ThingName` `length 1..128`
    // (`smithy_query(query="operation", operation="UpdateJobExecution")`), so one character
    // past each maximum is outside the member.
    let long_job_id = "j".repeat(65);
    let long_thing = "t".repeat(129);

    for refused in [
        Refused {
            case: "a required member the request never sent",
            method: "POST",
            path: format!("/things/{thing}/jobs/{job_id}"),
            body: Some(json!({})),
            member: "status",
            shape: INVALID_REQUEST,
        },
        Refused {
            case: "a URI label past its length maximum",
            method: "POST",
            path: format!("/things/{thing}/jobs/{long_job_id}"),
            body: Some(json!({"status": "IN_PROGRESS"})),
            member: "jobId",
            shape: INVALID_REQUEST,
        },
        Refused {
            case: "a URI label past its length maximum on a read",
            method: "GET",
            path: format!("/things/{long_thing}/jobs"),
            body: None,
            member: "thingName",
            shape: INVALID_REQUEST,
        },
        Refused {
            case: "a URI label past its length maximum on a start",
            method: "PUT",
            path: format!("/things/{long_thing}/jobs/$next"),
            body: Some(json!({})),
            member: "thingName",
            shape: INVALID_REQUEST,
        },
        Refused {
            case: "a map below its length minimum",
            method: "POST",
            path: "/command-executions".to_string(),
            body: Some(json!({
                "targetArn": format!("arn:aws:iot:us-east-1:111122223333:thing/{thing}"),
                "commandArn": COMMAND_ARN,
                "parameters": {},
            })),
            member: "parameters",
            shape: VALIDATION_EXCEPTION,
        },
        Refused {
            case: "a value outside its pattern",
            method: "POST",
            path: "/command-executions".to_string(),
            body: Some(json!({
                "targetArn": format!("arn:aws:iot:us-east-1:111122223333:thing/{thing}"),
                "commandArn": COMMAND_ARN,
                "clientToken": "a token with spaces",
            })),
            member: "clientToken",
            shape: VALIDATION_EXCEPTION,
        },
        Refused {
            case: "a number below its range minimum",
            method: "POST",
            path: "/command-executions".to_string(),
            body: Some(json!({
                "targetArn": format!("arn:aws:iot:us-east-1:111122223333:thing/{thing}"),
                "commandArn": COMMAND_ARN,
                "executionTimeoutSeconds": 0,
            })),
            member: "executionTimeoutSeconds",
            shape: VALIDATION_EXCEPTION,
        },
    ] {
        let case = refused.case;
        let answered = emulator
            .answer(refused.method, &refused.path, refused.body)
            .await;
        assert_eq!(
            answered.status, 400,
            "case {case:?}: expected 400, got {} {}",
            answered.status, answered.body
        );
        assert_eq!(
            shape_of(&answered), refused.shape,
            "case {case:?}: expected the body to name {:?}, got {}",
            refused.shape, answered.body
        );
        let message = message_of(&answered);
        assert!(
            message.starts_with(ONE_FINDING),
            "case {case:?}: expected the counted envelope, got {message:?}"
        );
        assert!(
            message.contains(&format!("at '{}'", refused.member)),
            "case {case:?}: expected the finding to name the member {:?}, got {message:?}",
            refused.member
        );
        assert_eq!(
            answered.error_type.as_deref(),
            Some(refused.shape),
            "case {case:?}: expected the header {:?}, got {:?}",
            refused.shape, answered.error_type
        );
    }
}

/// The sentence both operations state for a `stepTimeoutInMinutes` their member does not
/// admit, written out so the wire text is pinned independently of the code that builds it.
fn step_timeout_refusal(minutes: i64) -> String {
    format!("Provide valid timeout value, stepTimeoutInMinutes cannot be {minutes}.")
}

/// RULE: a refusal one of this plane's HANDLERS decides is answered under the shape that
/// handler returned — the same `InvalidRequestException` a boundary refusal of the operation
/// is resolved by, so a client sees one shape for a refused request however the refusal was
/// reached. For a `stepTimeoutInMinutes` outside what the member admits, the sentence names
/// the member and the rejected value and no bound, so both operations that accept the member
/// state a refused value alike.
///
/// The rows span the magnitudes the rule generalises over — below the range, past it, the
/// extremes a `long` admits — and the cancelling value, which only `UpdateJobExecution`'s
/// member documents and which `StartNextPendingJobExecution` therefore refuses with the same
/// sentence.
#[tokio::test]
async fn a_handler_refusal_states_the_rejected_value_under_the_modelled_shape() {
    let emulator = Emulator::new();

    for (index, (case, minutes, refused_by_the_update)) in [
        ("below the range", 0_i64, true),
        ("two below the range", -2, true),
        ("one past the range", 10_081, true),
        ("the smallest long", i64::MIN, true),
        ("the largest long", i64::MAX, true),
        ("the cancelling value", -1, false),
    ]
    .into_iter()
    .enumerate()
    {
        let thing = format!("laser-timeout-wire-{index}");
        let job_id = emulator.start_command_on(&thing, None).await;

        // `StartNextPendingJobExecution`, whose member documents the range alone.
        let answered = emulator
            .answer(
                "PUT",
                &format!("/things/{thing}/jobs/$next"),
                Some(json!({"stepTimeoutInMinutes": minutes})),
            )
            .await;
        assert_eq!(
            answered.status, 400,
            "case {case:?} ({minutes}): expected 400 from $next, got {} {}",
            answered.status, answered.body
        );
        assert_eq!(
            shape_of(&answered), INVALID_REQUEST,
            "case {case:?} ({minutes}): expected the body to name {INVALID_REQUEST:?}, got {}",
            answered.body
        );
        assert_eq!(
            message_of(&answered),
            step_timeout_refusal(minutes),
            "case {case:?} ({minutes}): unexpected refusal text from $next, got {}",
            answered.body
        );
        assert_eq!(
            answered.error_type.as_deref(),
            Some(INVALID_REQUEST),
            "case {case:?} ({minutes}): expected {INVALID_REQUEST:?} in the header, got {:?}",
            answered.error_type
        );

        // `UpdateJobExecution`, whose member additionally documents the cancelling value.
        let answered = emulator
            .answer(
                "POST",
                &format!("/things/{thing}/jobs/{job_id}"),
                Some(json!({"status": "IN_PROGRESS", "stepTimeoutInMinutes": minutes})),
            )
            .await;
        if !refused_by_the_update {
            assert_eq!(
                answered.status, 200,
                "case {case:?} ({minutes}): the update's member admits this value, got {} {}",
                answered.status, answered.body
            );
            continue;
        }
        assert_eq!(
            answered.status, 400,
            "case {case:?} ({minutes}): expected 400 from the update, got {} {}",
            answered.status, answered.body
        );
        assert_eq!(
            message_of(&answered),
            step_timeout_refusal(minutes),
            "case {case:?} ({minutes}): unexpected refusal text from the update, got {}",
            answered.body
        );
        assert_eq!(
            answered.error_type.as_deref(),
            Some(INVALID_REQUEST),
            "case {case:?} ({minutes}): expected {INVALID_REQUEST:?} in the header, got {:?}",
            answered.error_type
        );
    }
}

/// RULE (the other side of the one above): a failure a handler decides from the STORE keeps
/// the shape that handler returned, whatever status it is answered under — so the
/// restatement above touches the boundary's generic shape and nothing else.
///
/// The rows span the refusals a handler decides from the store rather than from the request:
/// an execution that does not exist (404) and one a device already finished (409).
#[tokio::test]
async fn a_modelled_shape_this_plane_answers_from_the_store_is_left_alone() {
    let emulator = Emulator::new();
    let thing = "laser-bare-shapes";
    let job_id = emulator.start_command_on(thing, None).await;
    emulator.with_stored_execution(thing, &job_id, |record| {
        record.status = "SUCCEEDED".to_string();
    });

    for (case, path, expected_status, expected_shape) in [
        (
            "an execution that does not exist",
            format!("/things/{thing}/jobs/no-such-job"),
            404,
            "ResourceNotFoundException",
        ),
        (
            "an execution a device already finished",
            format!("/things/{thing}/jobs/{job_id}"),
            409,
            "InvalidStateTransitionException",
        ),
    ] {
        let answered = emulator
            .answer("POST", &path, Some(json!({"status": "IN_PROGRESS"})))
            .await;
        assert_eq!(
            answered.status, expected_status,
            "case {case:?}: expected {expected_status}, got {} {}",
            answered.status, answered.body
        );
        assert_eq!(
            shape_of(&answered), expected_shape,
            "case {case:?}: expected the body to name {expected_shape:?}, got {}",
            answered.body
        );
        assert_eq!(
            answered.error_type.as_deref(),
            Some(expected_shape),
            "case {case:?}: expected {expected_shape:?} in the header, got {:?}",
            answered.error_type
        );
    }
}

/// The sentence a request-level refusal of `executionNumber` states, written out here so
/// the wire text is pinned independently of the code that answers it. It is entirely fixed:
/// it names the member that is out of range and carries no value of the request and nothing
/// of the store, so one string covers every rejected value.
const EXECUTION_NUMBER_OUT_OF_RANGE: &str = "executionNumber is out of range";

/// `DescribeJobExecution` for `job_id` on `thing` with `executionNumber`, answered as the
/// wire carried it.
async fn described_with_number(
    emulator: &Emulator,
    thing: &str,
    job_id: &str,
    number: i64,
) -> Answered {
    emulator
        .answer(
            "GET",
            &format!("/things/{thing}/jobs/{job_id}?executionNumber={number}"),
            None,
        )
        .await
}

/// `UpdateJobExecution` of `job_id` on `thing` carrying `executionNumber` beside the
/// required `status`, answered as the wire carried it.
async fn updated_with_number(
    emulator: &Emulator,
    thing: &str,
    job_id: &str,
    number: i64,
) -> Answered {
    emulator
        .answer(
            "POST",
            &format!("/things/{thing}/jobs/{job_id}"),
            Some(json!({"status": "IN_PROGRESS", "executionNumber": number})),
        )
        .await
}

/// RULE: an `executionNumber` below the first ordinal an execution can carry names no
/// execution at all, so it is refused from the REQUEST alone — 400 under the
/// `InvalidRequestException` the operation declares, in the body and the header alike, with
/// the fixed sentence above — ahead of any thing/job lookup, by every operation of this
/// plane that accepts the member.
///
/// The rows span what the rule generalises over: the MAGNITUDE of the rejected value (the
/// ordinal one below the first, further below it, the extreme a `long` admits), WHICH
/// operation carries the member (a read taking it in the query string, an update taking it
/// in the body), and WHETHER the request names anything the store holds — a thing with the
/// execution, a job id it holds no execution for, and a thing with no executions at all —
/// since the refusal is decided before the lookup and must not depend on it.
#[tokio::test]
async fn an_execution_number_below_the_first_ordinal_is_refused_before_any_lookup() {
    let emulator = Emulator::new();
    let thing = "laser-execution-number";
    let job_id = emulator.start_command_on(thing, None).await;

    // Below the first ordinal: one below it, zero, further below, and the smallest value
    // the `long` the member is modelled as can carry.
    let rejected = [
        ("one below the first ordinal", FIRST_EXECUTION_NUMBER - 1),
        ("two below the first ordinal", FIRST_EXECUTION_NUMBER - 2),
        ("far below the first ordinal", -4_294_967_296),
        ("the smallest long", i64::MIN),
    ];
    // (case, thing, job id) — what the request names, from an execution that exists down
    // to a thing the store has never heard of.
    let named = [
        ("an execution that exists", thing, job_id.as_str()),
        ("a job the thing holds no execution for", thing, "no-such-job"),
        ("a thing that holds nothing", "laser-no-executions", "no-such-job"),
    ];

    for (value_case, number) in rejected {
        for (where_case, named_thing, named_job) in named {
            for (operation, answered) in [
                (
                    "DescribeJobExecution",
                    described_with_number(&emulator, named_thing, named_job, number).await,
                ),
                (
                    "UpdateJobExecution",
                    updated_with_number(&emulator, named_thing, named_job, number).await,
                ),
            ] {
                let case = format!("{operation} / {value_case} ({number}) / {where_case}");
                assert_eq!(
                    answered.status, 400,
                    "case {case:?}: expected 400, got {} {}",
                    answered.status, answered.body
                );
                assert_eq!(
                    shape_of(&answered), INVALID_REQUEST,
                    "case {case:?}: expected the body to name {INVALID_REQUEST:?}, got {}",
                    answered.body
                );
                assert_eq!(
                    message_of(&answered), EXECUTION_NUMBER_OUT_OF_RANGE,
                    "case {case:?}: unexpected refusal text, got {}",
                    answered.body
                );
                assert_eq!(
                    answered.error_type.as_deref(),
                    Some(INVALID_REQUEST),
                    "case {case:?}: expected {INVALID_REQUEST:?} in the header, got {:?}",
                    answered.error_type
                );
            }
        }

        // The `$next` label resolves to an execution of the device, and the refusal runs
        // ahead of that resolution too, so it answers the same way through it.
        let answered = described_with_number(&emulator, thing, "$next", number).await;
        assert_eq!(
            (answered.status, message_of(&answered)),
            (400, EXECUTION_NUMBER_OUT_OF_RANGE),
            "case {value_case:?} ({number}) / the $next label: expected the same refusal, got {} {}",
            answered.status,
            answered.body
        );
    }

    // None of those requests read or wrote anything: the execution the rows named is still
    // queued at the version its creation gave it.
    let stored = emulator.stored_execution(thing, &job_id);
    assert_eq!(
        (stored.status.as_str(), stored.version_number),
        ("QUEUED", 1),
        "a refused request must leave the execution exactly as it was, got {stored:?}"
    );
}

/// RULE (the other side of the one above): an `executionNumber` AT or above the first
/// ordinal is a selector the store resolves, so the refusal is the request-level one alone
/// and not a blanket one — the first ordinal reads and updates the execution carrying it,
/// and a higher number no execution carries is the store's own 404 and not a 400.
#[tokio::test]
async fn an_execution_number_from_the_first_ordinal_up_is_resolved_from_the_store() {
    let emulator = Emulator::new();
    let thing = "laser-execution-number-ok";
    let job_id = emulator.start_command_on(thing, None).await;

    let answered = described_with_number(&emulator, thing, &job_id, FIRST_EXECUTION_NUMBER).await;
    assert_eq!(
        (
            answered.status,
            answered.body["execution"]["executionNumber"].as_i64()
        ),
        (200, Some(FIRST_EXECUTION_NUMBER)),
        "case the first ordinal: expected the execution carrying it reported, got {} {}",
        answered.status,
        answered.body
    );

    // A number the store holds no execution for is a lookup that misses, at every
    // magnitude up to the largest the modelled long can carry.
    for (case, number) in [
        ("one past the first ordinal", FIRST_EXECUTION_NUMBER + 1),
        ("far past the first ordinal", 4_294_967_296),
        ("the largest long", i64::MAX),
    ] {
        for (operation, answered) in [
            (
                "DescribeJobExecution",
                described_with_number(&emulator, thing, &job_id, number).await,
            ),
            (
                "UpdateJobExecution",
                updated_with_number(&emulator, thing, &job_id, number).await,
            ),
        ] {
            assert_eq!(
                (answered.status, shape_of(&answered)),
                (404, "ResourceNotFoundException"),
                "case {operation} / {case:?} ({number}): expected the store's 404, got {} {}",
                answered.status,
                answered.body
            );
        }
    }

    // The first ordinal is accepted by the WRITE path as well: the update it selects is
    // applied, so the stored execution moved and nothing above refused it.
    let answered = updated_with_number(&emulator, thing, &job_id, FIRST_EXECUTION_NUMBER).await;
    assert_eq!(
        answered.status, 200,
        "case the first ordinal on the update: expected 200, got {} {}",
        answered.status, answered.body
    );
    let stored = emulator.stored_execution(thing, &job_id);
    assert_eq!(
        (stored.status.as_str(), stored.version_number),
        ("IN_PROGRESS", 2),
        "the accepted update must have been applied, got {stored:?}"
    );
}

/// The expression a `jobId` refusal quotes, as the recorded service states it: the same
/// expression the model writes as `^[a-zA-Z0-9_-]+|^\$next$`, grouped and anchored at both
/// ends. Written out here so the wire text is pinned independently of the code that answers
/// it.
const DESCRIBE_JOB_ID_PATTERN: &str = r"^([a-zA-Z0-9_-]+|\$next)$";

/// The whole message a refusal of `value` at the `jobId` member states: the
/// request-validation layer's counted envelope and clause, quoting the member, the value the
/// request carried and the expression it had to satisfy.
fn job_id_refusal_message(value: &str) -> String {
    format!(
        "{ONE_FINDING}Value '{value}' at 'jobId' failed to satisfy constraint: \
         Member must satisfy regular expression pattern: {DESCRIBE_JOB_ID_PATTERN}"
    )
}

/// RULE: the `jobId` label of a read is admitted only as a WHOLE value its member's pattern
/// matches — a job id of alphanumerics, `_` and `-`, or the `$next` label exactly — so a
/// value outside it is refused 400 in the request-validation layer's counted envelope, from
/// the request alone, and is never looked up and reported as a missing resource. The model
/// writes that pattern with each alternative anchored only at its start, which does not make
/// a value carrying an admissible PREFIX admissible.
///
/// The rows span what the rule generalises over: WHERE the inadmissible character sits (in
/// the middle, at the end, at the start), WHICH character it is (one of the separators the
/// sibling IoT name shapes do admit, punctuation no name shape admits, the `$` that only the
/// label carries), and whether the request names a thing the store holds executions for —
/// since the refusal precedes the lookup. The admissible rows beside them are the same
/// member's values the pattern DOES match, which reach the lookup and are answered from the
/// store.
#[tokio::test]
async fn a_job_id_outside_its_pattern_is_refused_before_any_lookup() {
    let emulator = Emulator::new();
    let thing = "laser-job-id-pattern";
    emulator.start_command_on(thing, None).await;

    for (case, rejected) in [
        ("a dot in the middle", "not.a.job"),
        ("several dots", "job.id.with.dots"),
        ("a trailing dot", "job-id."),
        ("a colon, which only a thing name admits", "job:id"),
        ("a plus", "job+id"),
        ("the label with a suffix", "$nextra"),
        ("the label's sigil alone", "$"),
    ] {
        for (where_case, named_thing) in [
            ("a thing that holds executions", thing),
            ("a thing that holds nothing", "laser-no-job-id"),
        ] {
            let answered = emulator
                .answer(
                    "GET",
                    &format!("/things/{named_thing}/jobs/{rejected}"),
                    None,
                )
                .await;
            assert_eq!(
                answered.status, 400,
                "case {case:?} / {where_case:?}: expected 400, got {} {}",
                answered.status, answered.body
            );
            assert_eq!(
                shape_of(&answered), INVALID_REQUEST,
                "case {case:?} / {where_case:?}: expected the body to name {INVALID_REQUEST:?}, got {}",
                answered.body
            );
            assert_eq!(
                message_of(&answered),
                job_id_refusal_message(rejected),
                "case {case:?} / {where_case:?}: unexpected refusal text, got {}",
                answered.body
            );
            assert_eq!(
                answered.error_type.as_deref(),
                Some(INVALID_REQUEST),
                "case {case:?} / {where_case:?}: expected the header {INVALID_REQUEST:?}, got {:?}",
                answered.error_type
            );
        }
    }

    // The values the pattern DOES match are left to the lookup: each reaches the store and
    // is answered 404 for the thing that holds no such execution, not refused as malformed.
    for (case, admitted) in [
        ("the label itself", "$next"),
        ("alphanumerics alone", "job9"),
        ("the separators the member admits", "a_job-id-9"),
    ] {
        let answered = emulator
            .answer(
                "GET",
                &format!("/things/laser-no-job-id/jobs/{admitted}"),
                None,
            )
            .await;
        assert_eq!(
            (answered.status, shape_of(&answered)),
            (404, "ResourceNotFoundException"),
            "case {case:?}: the member admits this value, so expected the store's 404, got {} {}",
            answered.status,
            answered.body
        );
    }
}

/// One pattern refusal and the expression its clause must quote.
struct Quoted {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    member: &'static str,
    value: &'static str,
    expression: &'static str,
}

/// RULE: a `@pattern` clause quotes the expression this plane PUBLISHES for the violated
/// shape, which is not always the text the model writes — the thing name as the unanchored
/// run the model wrapped, the read's `jobId` with its alternatives grouped inside one pair of
/// anchors — and the clause, the value it echoes and the counted envelope around it stay the
/// request-validation layer's.
///
/// The rows span what the rule generalises over: WHICH shape was violated (the two whose
/// published expression differs from the model's text, and one whose does not), which
/// OPERATION was addressed, and which BINDING carried the value (a URI label, a body member)
/// — the expression belongs to the shape, so every member targeting it is quoted alike.
#[tokio::test]
async fn a_pattern_refusal_quotes_the_expression_this_plane_publishes() {
    let emulator = Emulator::new();
    let thing = "laser-published-patterns";
    emulator.start_command_on(thing, None).await;

    // The expressions this plane publishes, as the recorded refusals of this plane state
    // them. `ThingName` and `DetailsKey` declare one text; the read's `jobId` the other.
    const THING_NAME_EXPRESSION: &str = "[a-zA-Z0-9:_-]+";
    // `ClientRequestTokenV2`'s declared text, which this plane publishes as the model writes
    // it (`smithy_query(query="shape", shape="ClientRequestTokenV2")`).
    const CLIENT_TOKEN_EXPRESSION: &str = r"^[\x21-\x7E]+$";

    for quoted in [
        Quoted {
            case: "a thing name on the read, in a URI label",
            method: "GET",
            path: "/things/not.a.thing/jobs/job9".to_string(),
            body: None,
            member: "thingName",
            value: "not.a.thing",
            expression: THING_NAME_EXPRESSION,
        },
        Quoted {
            case: "a thing name on the pending listing",
            method: "GET",
            path: "/things/not.a.thing/jobs".to_string(),
            body: None,
            member: "thingName",
            value: "not.a.thing",
            expression: THING_NAME_EXPRESSION,
        },
        Quoted {
            case: "a thing name on the start of the next execution",
            method: "PUT",
            path: "/things/not.a.thing/jobs/$next".to_string(),
            body: Some(json!({})),
            member: "thingName",
            value: "not.a.thing",
            expression: THING_NAME_EXPRESSION,
        },
        Quoted {
            case: "a job id the label's own alternative does not admit",
            method: "GET",
            path: format!("/things/{thing}/jobs/$nextra"),
            body: None,
            member: "jobId",
            value: "$nextra",
            expression: DESCRIBE_JOB_ID_PATTERN,
        },
        Quoted {
            case: "a client token, whose expression is published as declared",
            method: "POST",
            path: "/command-executions".to_string(),
            body: Some(json!({
                "targetArn": format!("arn:aws:iot:us-east-1:111122223333:thing/{thing}"),
                "commandArn": COMMAND_ARN,
                "clientToken": "a token with spaces",
            })),
            member: "clientToken",
            value: "a token with spaces",
            expression: CLIENT_TOKEN_EXPRESSION,
        },
    ] {
        let case = quoted.case;
        let answered = emulator
            .answer(quoted.method, &quoted.path, quoted.body)
            .await;
        assert_eq!(
            answered.status, 400,
            "case {case:?}: expected 400, got {} {}",
            answered.status, answered.body
        );
        let expected = format!(
            "{ONE_FINDING}Value '{}' at '{}' failed to satisfy constraint: \
             Member must satisfy regular expression pattern: {}",
            quoted.value, quoted.member, quoted.expression
        );
        assert_eq!(
            message_of(&answered),
            expected,
            "case {case:?}: unexpected refusal text, got {}",
            answered.body
        );
    }
}
