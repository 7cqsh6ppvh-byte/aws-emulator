// SPDX-License-Identifier: CC0-1.0

//! What a BULK job call answers for each entry of its `jobs` list, end to end over the
//! wire.
//!
//! The rule under test: **a bulk job operation holds every entry of its `jobs` list to the
//! identifier shape its singular counterpart applies before any lookup, and reports an
//! entry outside that shape on its PER-JOB `errors` list — `{job, code:
//! "ValidationException", message: the pattern sentence}` — instead of in `successful`,
//! while every well-formed entry of the same request, including one no job answers to,
//! stays in `successful` and is processed exactly as one call per job would process it.**
//!
//! The call itself still answers 200: "Batch reports the result for each job individually
//! in the response … The response returns an HTTP status code of 200 even when some jobs
//! encountered errors, so check the errors list" (`CancelJobs`, `TerminateJobs`), so a
//! malformed entry is never a whole-request failure, and "Jobs that can't be found are
//! treated as successfully processed", so a well-formed id naming nothing is NOT an error.
//!
//! Every case drives a real restJson1 request through the router the emulator mounts, and
//! the rule is asserted over a TABLE whose rows differ in the operation called, in WHICH
//! character class or length puts an entry outside the pattern, in WHERE in the list it
//! sits, in how many such entries the request carries, and in whether the request repeats
//! one.

use serde_json::{json, Value};

use service_com_amazonaws_batch_awsbatchv20160810::state;

use crate::job_lifecycle::{
    arn, compute_environment, container_properties, describe_job, job_definition, job_queue,
    until_status, Batch,
};

/// The routes under test (`smithy_query(query="digest")`: each operation's `http.uri`).
const CANCEL_JOBS: &str = "/v1/canceljobs";
const TERMINATE_JOBS: &str = "/v1/terminatejobs";

/// The `code` AWS reports a malformed job identifier under on the per-job `errors` list,
/// written out here as the model documents it
/// (`smithy_query(query="doc", shape="CancelJobsErrorDetail", member="code")`:
/// "ValidationException - A job identifier in the request is malformed or isn't valid"),
/// so what the cases below compare against is AWS's code and not the handler's statement
/// of it.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// AWS's sentence for an identifier outside Batch's resource-name pattern, written out
/// here as the recordings show it: the fixed text with the identifier echoed from the
/// request as its only variable part.
fn unsupported_name_sentence(identifier: &str) -> String {
    format!("Provided name {identifier} is not supported pattern[a-zA-Z_0-9-]{{1,128}}")
}

/// What one entry of a row's `jobs` list is.
#[derive(Debug, Clone, Copy)]
enum Slot {
    /// The row's own live job, resting in `RUNNABLE`: the entry the call must process.
    Live,
    /// A well-formed id of the form this service mints that no job was created under:
    /// "treated as successfully processed".
    Unknown(&'static str),
    /// A well-formed reference in the ARN form, which the name pattern does not govern.
    Arn(&'static str),
    /// An identifier outside the pattern: the entry the call must refuse per entry.
    Malformed(&'static str),
    /// An identifier outside the pattern because it is LONGER than the pattern admits
    /// ([`state::MAX_IDENTIFIER_NAME_LEN`]), built from that bound rather than written out.
    TooLong,
}

/// One row: a bulk route, the `jobs` list to send it, and the reason to send with it.
#[derive(Debug, Clone)]
struct Row {
    label: &'static str,
    uri: &'static str,
    slots: Vec<Slot>,
    reason: &'static str,
}

/// An identifier one character past the longest the pattern admits, derived from the bound
/// itself so the case and the rule cannot drift apart.
fn over_long_identifier() -> String {
    "z".repeat(state::MAX_IDENTIFIER_NAME_LEN + 1)
}

/// The value a slot puts on the wire, given the row's live job id.
fn slot_value(slot: Slot, live: &str) -> String {
    match slot {
        Slot::Live => live.to_string(),
        Slot::Unknown(id) => id.to_string(),
        // The ARN form this service mints for a job, built by the shared helper so the
        // case carries the partition, region and account the emulator answers with.
        Slot::Arn(resource) => arn(resource),
        Slot::Malformed(id) => id.to_string(),
        Slot::TooLong => over_long_identifier(),
    }
}

/// Whether a slot's value is one the pattern admits, and so belongs in `successful`.
fn slot_is_well_formed(slot: Slot) -> bool {
    matches!(slot, Slot::Live | Slot::Unknown(_) | Slot::Arn(_))
}

/// The table: rows differ in the operation, in the character class or length that puts an
/// entry outside the pattern, in where that entry sits in the list, in how many of them
/// there are, and in whether the request repeats one.
fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "CancelJobs, a spaced id first and an over-long id last",
            uri: CANCEL_JOBS,
            slots: vec![Slot::Malformed("cancel probe id"), Slot::Live, Slot::TooLong],
            reason: "cancel the listed work",
        },
        Row {
            label: "CancelJobs, a dotted id after an id naming nothing",
            uri: CANCEL_JOBS,
            slots: vec![
                Slot::Live,
                Slot::Unknown("7ac7a43e-0000-4000-8000-000000000001"),
                Slot::Malformed("dots.in.the.id"),
            ],
            reason: "bulk cancel of queued work",
        },
        Row {
            label: "CancelJobs, a slashed id the request repeats",
            uri: CANCEL_JOBS,
            slots: vec![
                Slot::Malformed("has/a/slash"),
                Slot::Live,
                Slot::Malformed("has/a/slash"),
                Slot::Live,
            ],
            reason: "cancel the repeated list",
        },
        Row {
            label: "CancelJobs, only well-formed entries",
            uri: CANCEL_JOBS,
            slots: vec![
                Slot::Live,
                Slot::Unknown("7ac7a43e-0000-4000-8000-000000000002"),
            ],
            reason: "cancel only well-formed ids",
        },
        Row {
            label: "TerminateJobs, a dotted id beside an accepted pair",
            uri: TERMINATE_JOBS,
            slots: vec![
                Slot::Malformed("terminate.probe.id"),
                Slot::Live,
                Slot::Unknown("00faa413-0000-4000-8000-000000000003"),
            ],
            reason: "terminate the listed work",
        },
        Row {
            label: "TerminateJobs, an empty entry and a non-ASCII one",
            uri: TERMINATE_JOBS,
            slots: vec![
                Slot::Live,
                Slot::Malformed(""),
                Slot::Malformed("identifiant-incorrect-é"),
            ],
            reason: "terminate past the empty entry",
        },
        Row {
            label: "TerminateJobs, an array-child reference whose NAME is malformed",
            uri: TERMINATE_JOBS,
            slots: vec![Slot::Malformed("not a job id!!:0"), Slot::Live],
            reason: "terminate past the child reference",
        },
        Row {
            label: "TerminateJobs, an ARN-form entry the pattern does not govern",
            uri: TERMINATE_JOBS,
            slots: vec![
                Slot::Live,
                Slot::Arn("job/00faa413-0000-4000-8000-000000000004"),
                Slot::Malformed("has a space"),
            ],
            reason: "terminate with an ARN in the list",
        },
    ]
}

/// One emulator with a queue and a job definition to submit into.
struct Fixture {
    batch: Batch,
    queue_arn: String,
    definition: String,
}

/// A fresh emulator carrying a compute environment, a queue over it and one container job
/// definition. Nothing registers capacity, so every job submitted here rests in `RUNNABLE`
/// until a caller ends it.
async fn fixture(prefix: &str) -> Fixture {
    let batch = Batch::new();
    let environment_arn = compute_environment(&batch, &format!("ce-{prefix}")).await;
    let queue_arn = job_queue(&batch, &format!("q-{prefix}"), &environment_arn).await;
    let (definition, _) =
        job_definition(&batch, &format!("jd-{prefix}"), container_properties()).await;
    Fixture {
        batch,
        queue_arn,
        definition,
    }
}

/// Submit one job called `name` onto the fixture's queue; answer its id.
async fn submit(fixture: &Fixture, name: &str) -> String {
    let answered = fixture
        .batch
        .ok(
            "/v1/submitjob",
            json!({
                "jobName": name,
                "jobQueue": &fixture.queue_arn,
                "jobDefinition": &fixture.definition,
            }),
        )
        .await;
    answered["jobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case submit {name}: expected a jobId, got {answered}"))
        .to_string()
}

/// The `successful` list a row expects: its well-formed entries in request order, each
/// named once.
fn expected_successful(row: &Row, live: &str) -> Vec<String> {
    let mut successful: Vec<String> = Vec::new();
    for slot in row.slots.iter().copied().filter(|s| slot_is_well_formed(*s)) {
        let value = slot_value(slot, live);
        if !successful.contains(&value) {
            successful.push(value);
        }
    }
    successful
}

/// The `errors` list a row expects: one `ValidationException` detail per malformed entry,
/// in request order, each named once.
fn expected_errors(row: &Row, live: &str) -> Vec<Value> {
    let mut seen: Vec<String> = Vec::new();
    let mut errors: Vec<Value> = Vec::new();
    for slot in row
        .slots
        .iter()
        .copied()
        .filter(|s| !slot_is_well_formed(*s))
    {
        let value = slot_value(slot, live);
        if seen.contains(&value) {
            continue;
        }
        errors.push(json!({
            "job": &value,
            "code": VALIDATION_EXCEPTION,
            "message": unsupported_name_sentence(&value),
        }));
        seen.push(value);
    }
    errors
}

/// RULE: every entry of a bulk job call's `jobs` list is held to the identifier shape the
/// singular call applies — a malformed entry is absent from `successful` and reported as
/// one `ValidationException` item on `errors`, while the well-formed entries of the same
/// request stay successful and are processed.
#[tokio::test]
async fn a_bulk_job_call_refuses_each_malformed_entry_and_processes_the_rest() {
    let table = rows();
    let fixture = fixture("bulk-entries").await;

    // Every row's own live job is submitted first, so the polls below cover them all at
    // once and no row's call can end another row's job.
    let mut live: Vec<String> = Vec::new();
    for (index, _) in table.iter().enumerate() {
        live.push(submit(&fixture, &format!("bulk-entry-{index}")).await);
    }
    for (row, id) in table.iter().zip(&live) {
        until_status(&fixture.batch, row.label, id, state::JOB_RUNNABLE).await;
    }

    for (row, id) in table.iter().zip(&live) {
        let case = row.label;
        let requested: Vec<String> = row
            .slots
            .iter()
            .copied()
            .map(|slot| slot_value(slot, id))
            .collect();

        let (status, answered) = fixture
            .batch
            .call(row.uri, json!({"jobs": &requested, "reason": row.reason}))
            .await;
        assert_eq!(
            status, 200,
            "case {case}: the result is reported per job, so the call answers 200, got \
             {status} {answered}"
        );
        assert_eq!(
            answered["successful"],
            json!(expected_successful(row, id)),
            "case {case}: only the well-formed entries are accepted, got {answered}"
        );
        assert_eq!(
            answered["errors"],
            json!(expected_errors(row, id)),
            "case {case}: one ValidationException entry per malformed id, got {answered}"
        );

        // The sentence the handler answers is the one asserted here, so neither side can
        // drift without a failure.
        for detail in answered["errors"].as_array().cloned().unwrap_or_default() {
            let job = detail["job"].as_str().unwrap_or_default().to_string();
            assert_eq!(
                state::unsupported_name_message(&job),
                unsupported_name_sentence(&job),
                "case {case}: the sentence the handler answers must be the one asserted here"
            );
        }

        // The live entry of the same request was PROCESSED: a job resting in `RUNNABLE` is
        // ended by either call, carrying the caller's reason.
        let detail = describe_job(&fixture.batch, id).await;
        assert_eq!(
            detail["status"].as_str(),
            Some(state::JOB_FAILED),
            "case {case}: the well-formed live entry must have been processed, got {detail}"
        );
        assert_eq!(
            detail["statusReason"].as_str(),
            Some(row.reason),
            "case {case}: the caller's reason is what the ended job records, got {detail}"
        );
    }
}

/// RULE (the same rule where NOTHING in the request is addressable): a bulk job call whose
/// every entry is malformed accepts none of them, reports one `ValidationException` per
/// entry, and changes no job — a request of that shape addresses nothing.
#[tokio::test]
async fn a_bulk_job_call_of_only_malformed_entries_changes_nothing() {
    let fixture = fixture("bulk-malformed").await;
    let bystander = submit(&fixture, "bulk-malformed-bystander").await;
    until_status(
        &fixture.batch,
        "the bystander",
        &bystander,
        state::JOB_RUNNABLE,
    )
    .await;

    // Rows differ in the operation; the list itself spans a space, a slash, the empty
    // string and an identifier past the length bound.
    for uri in [CANCEL_JOBS, TERMINATE_JOBS] {
        let requested: Vec<String> = vec![
            "has a space".to_string(),
            "has/a/slash".to_string(),
            String::new(),
            over_long_identifier(),
        ];
        let case = format!("{uri} with only malformed entries");
        let (status, answered) = fixture
            .batch
            .call(uri, json!({"jobs": &requested, "reason": "end nothing"}))
            .await;
        assert_eq!(
            status, 200,
            "case {case}: a malformed entry is reported per job, not as the call's status, \
             got {status} {answered}"
        );
        assert_eq!(
            answered["successful"],
            json!([] as [String; 0]),
            "case {case}: nothing in the request was addressable, got {answered}"
        );
        let reported: Vec<Value> = requested
            .iter()
            .map(|job| {
                json!({
                    "job": job,
                    "code": VALIDATION_EXCEPTION,
                    "message": unsupported_name_sentence(job),
                })
            })
            .collect();
        assert_eq!(
            answered["errors"],
            json!(reported),
            "case {case}: one ValidationException entry per entry, got {answered}"
        );

        // A call that addressed nothing left the queue's work alone.
        let detail = describe_job(&fixture.batch, &bystander).await;
        assert_eq!(
            detail["status"].as_str(),
            Some(state::JOB_RUNNABLE),
            "case {case}: a job the request never named must be untouched, got {detail}"
        );
        assert!(
            detail["statusReason"].is_null(),
            "case {case}: nothing was ended, so no reason is recorded, got {detail}"
        );
    }

    // A well-formed id the ARN form carries is NOT held to the name pattern: the same call
    // reports it successful, which is what makes the refusals above the pattern and not the
    // bulk path refusing whatever it cannot resolve.
    let absent_arn = arn("job/00000000-0000-4000-8000-000000000005");
    for uri in [CANCEL_JOBS, TERMINATE_JOBS] {
        let case = format!("{uri} with the absent ARN {absent_arn:?}");
        let (status, answered) = fixture
            .batch
            .call(uri, json!({"jobs": [&absent_arn], "reason": "end nothing"}))
            .await;
        assert_eq!(
            status, 200,
            "case {case}: expected 200, got {status} {answered}"
        );
        assert_eq!(
            answered["successful"],
            json!([&absent_arn]),
            "case {case}: a well-formed reference naming nothing is successful, got {answered}"
        );
        assert_eq!(
            answered["errors"],
            json!([] as [Value; 0]),
            "case {case}: nothing was refused, got {answered}"
        );
    }
}
