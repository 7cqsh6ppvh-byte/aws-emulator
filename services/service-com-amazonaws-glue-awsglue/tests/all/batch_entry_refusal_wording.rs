// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the wording a BATCH operation reports a per-entry failure with,
//! against the wording the single-call surface answers the SAME absence with.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour over state the service really holds.
//!
//! The rule under test: a batch operation reports the failure of one entry in that entry's
//! own `ErrorDetail`, worded as the BATCH surface words it — a sentence recorded apart from
//! the one the single-call surface answers for the same absence, so the per-entry text is
//! never the single call's text. The surfaces covered here are the two that report an
//! absence per entry: `BatchDeletePartition` against the single-partition delete and read,
//! and `BatchStopJobRun` against the single-run read.
//!
//! The rows differ along what the rule generalises over: which value set or run id is absent
//! (its form, length and how it misses), how many entries one request carries, and whether
//! the absent entry travels beside an entry the service CAN serve.

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::messages;
use service_com_amazonaws_glue_awsglue::state::JOB_RUN_ID_PREFIX;
use smithy_server_runtime::MultiServiceRouter;

use crate::job_runs::{create_and_start, emulator_with_engine, far_future, set_due_instant};
use crate::partitions::seed_table;
use crate::wire::{call, emulator, error_message, ok, ERROR_DETAIL_TAG};

/// The error class both absences are reported under: "A specified entity does not exist"
/// (`EntityNotFoundException`, from
/// `smithy_query(query="operation",operation="BatchDeletePartition,BatchStopJobRun")`).
const ENTITY_NOT_FOUND: &str = "EntityNotFoundException";

/// The `ErrorDetail` of one entry, as `(ErrorCode, ErrorMessage)`, with the nested type tag
/// asserted on the way through.
fn entry_detail(case: &str, entry: &Value) -> (String, String) {
    let detail = entry
        .get("ErrorDetail")
        .unwrap_or_else(|| panic!("case {case:?}: an entry carries an ErrorDetail, got {entry}"));
    assert_eq!(
        detail.get("__type").and_then(Value::as_str),
        Some(ERROR_DETAIL_TAG),
        "case {case:?}: a nested ErrorDetail carries its own type tag, got {detail}"
    );
    (
        detail
            .get("ErrorCode")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        detail
            .get("ErrorMessage")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

/// The `Errors` list of a batch answer.
fn errors<'a>(case: &str, body: &'a Value) -> &'a [Value] {
    body.get("Errors")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_else(|| panic!("case {case:?}: the batch must report an Errors list, got {body}"))
}

/// Create one partition of `table` and answer the value list it was created under.
async fn create_partition(
    router: &MultiServiceRouter,
    database: &str,
    table: &str,
    values: &[&str],
) {
    ok(
        router,
        "CreatePartition",
        &json!({
            "DatabaseName": database,
            "TableName": table,
            "PartitionInput": { "Values": values },
        }),
    )
    .await;
}

/// A batch delete of a value set the table never held reports the BATCH surface's own
/// sentence per entry, while the single-partition delete and read answer their own — and the
/// two sentences are not the same text.
#[tokio::test]
async fn a_batch_delete_entry_is_worded_apart_from_the_single_partition_refusal() {
    let router = emulator();
    let database = "batch_entry_db";
    let table = "batch_entry_table";
    seed_table(&router, database, table, &["site", "tag"]).await;
    // One partition the table DOES hold, so every row below can place its absent entry
    // beside an entry the delete can really serve.
    create_partition(&router, database, table, &["eu-west-1", "raw"]).await;

    // (case, the value set the table never held)
    let rows: Vec<(&str, Vec<&str>)> = vec![
        ("a value set nothing created", vec!["us-east-2", "curated"]),
        (
            // A partition value is table data, which the catalog's name fold does not
            // touch, so the same values in another casing name no partition of the table.
            "the held values in another casing",
            vec!["EU-WEST-1", "RAW"],
        ),
        ("one value of the held set changed", vec!["eu-west-1", "rw"]),
        (
            // The shortest value the member admits ("len 1..1024"), so the entry misses on
            // its values and not on their size.
            "single-character values",
            vec!["x", "y"],
        ),
        ("values carrying the key separator", vec!["eu/west/1", "a=b"]),
    ];

    for (case, absent) in rows {
        let answer = ok(
            &router,
            "BatchDeletePartition",
            &json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionsToDelete": [{ "Values": absent }],
            }),
        )
        .await;
        let reported = errors(case, &answer);
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: the one absent entry must be the one reported, got {answer}"
        );
        assert_eq!(
            reported[0]["PartitionValues"],
            json!(absent),
            "case {case:?}: the entry must name the values it addressed, got {answer}"
        );
        let (code, message) = entry_detail(case, &reported[0]);
        assert_eq!(
            code, ENTITY_NOT_FOUND,
            "case {case:?}: expected {ENTITY_NOT_FOUND} for the entry, got {answer}"
        );
        assert_eq!(
            message,
            messages::BATCH_PARTITION_NOT_FOUND,
            "case {case:?}: expected the batch's own sentence, got {message:?}"
        );
        assert_ne!(
            message,
            messages::PARTITION_NOT_FOUND,
            "case {case:?}: the entry must not reuse the single-partition sentence"
        );
        assert!(
            absent.iter().all(|value| !message.contains(value)),
            "case {case:?}: the sentence carries no part of the request, got {message:?}"
        );

        // The SINGLE-partition surfaces answer the same absence in their own words.
        for operation in ["DeletePartition", "GetPartition"] {
            let (status, body) = call(
                &router,
                operation,
                &json!({
                    "DatabaseName": database,
                    "TableName": table,
                    "PartitionValues": absent,
                }),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: {operation} must refuse the absent set, got {status} with {body}"
            );
            assert_eq!(
                error_message(&body),
                messages::PARTITION_NOT_FOUND,
                "case {case:?}: {operation} must answer the single-partition sentence, got {body}"
            );
        }
    }

    // The batch is still a batch: an absent entry beside one the table holds deletes the
    // one it holds and reports only the other.
    let answer = ok(
        &router,
        "BatchDeletePartition",
        &json!({
            "DatabaseName": database,
            "TableName": table,
            "PartitionsToDelete": [
                { "Values": ["us-east-2", "curated"] },
                { "Values": ["eu-west-1", "raw"] },
            ],
        }),
    )
    .await;
    let reported = errors("mixed batch", &answer);
    assert_eq!(
        reported.len(),
        1,
        "only the absent entry fails a mixed batch, got {answer}"
    );
    assert_eq!(
        entry_detail("mixed batch", &reported[0]).1,
        messages::BATCH_PARTITION_NOT_FOUND,
        "the mixed batch reports the same per-entry sentence, got {answer}"
    );
    let (status, gone) = call(
        &router,
        "GetPartition",
        &json!({
            "DatabaseName": database,
            "TableName": table,
            "PartitionValues": ["eu-west-1", "raw"],
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "the entry the table held must really be deleted, got {status} with {gone}"
    );
}

/// A batch stop naming a run id the job never minted reports the BATCH surface's own
/// sentence per entry, while `GetJobRun` answers its own — and the two are not the same
/// text. The live run named beside it is still submitted for a stop.
#[tokio::test]
async fn a_batch_stop_entry_is_worded_apart_from_the_job_run_read_refusal() {
    let (router, engine) = emulator_with_engine();
    let job = "batch-stop-wording";
    // A job that admits several runs at once, so each row can start a live run of its own.
    let live = create_and_start(
        &router,
        job,
        json!({ "ExecutionProperty": { "MaxConcurrentRuns": 10 } }),
    )
    .await;
    set_due_instant(&engine, job, far_future());

    // (case, the run id the job holds no run under)
    let rows: Vec<(&str, String)> = vec![
        (
            "a well-formed id nothing minted",
            format!("{JOB_RUN_ID_PREFIX}{:064x}", 0u64),
        ),
        ("at the 1-character floor", "r".to_string()),
        ("at the 255 ceiling", "r".repeat(255)),
        (
            "a minted id without its prefix",
            live[JOB_RUN_ID_PREFIX.len()..].to_string(),
        ),
        ("a minted id upper-cased", live.to_ascii_uppercase()),
    ];

    for (case, absent) in rows {
        let reachable = ok(&router, "StartJobRun", &json!({ "JobName": job })).await;
        let reachable = reachable["JobRunId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a start answers an id, got {reachable}"))
            .to_string();
        set_due_instant(&engine, job, far_future());

        let answer = ok(
            &router,
            "BatchStopJobRun",
            &json!({
                "JobName": job,
                "JobRunIds": [absent.clone(), reachable.clone()],
            }),
        )
        .await;
        let reported = errors(case, &answer);
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: only the absent id fails, got {answer}"
        );
        assert_eq!(
            reported[0]["JobRunId"].as_str(),
            Some(absent.as_str()),
            "case {case:?}: the entry must name the run the request named, got {answer}"
        );
        let (code, message) = entry_detail(case, &reported[0]);
        assert_eq!(
            code, ENTITY_NOT_FOUND,
            "case {case:?}: expected {ENTITY_NOT_FOUND} for the entry, got {answer}"
        );
        assert_eq!(
            message,
            messages::BATCH_STOP_JOB_RUN_NOT_FOUND,
            "case {case:?}: expected the batch's own sentence, got {message:?}"
        );
        assert_ne!(
            message,
            messages::JOB_RUN_NOT_FOUND,
            "case {case:?}: the entry must not reuse the single-run read's sentence"
        );
        assert!(
            !message.contains(&absent) && !message.contains(job),
            "case {case:?}: the sentence carries no part of the request, got {message:?}"
        );

        // The live run named beside it was submitted for a stop all the same.
        let submitted: Vec<&str> = answer
            .get("SuccessfulSubmissions")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: expected SuccessfulSubmissions, got {answer}"))
            .iter()
            .filter_map(|entry| entry.get("JobRunId").and_then(Value::as_str))
            .collect();
        assert_eq!(
            submitted,
            vec![reachable.as_str()],
            "case {case:?}: the run the stop could reach is submitted, got {answer}"
        );

        // And the single-run READ answers that same absence in its own words.
        let (status, body) = call(
            &router,
            "GetJobRun",
            &json!({ "JobName": job, "RunId": absent }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: GetJobRun must refuse the absent id, got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            messages::JOB_RUN_NOT_FOUND,
            "case {case:?}: GetJobRun must answer the read's own sentence, got {body}"
        );
    }
}

/// The batch's own sentence covers EITHER half of the pair a stop addresses a run by: a run
/// id the job holds no run under, and a `JobName` this endpoint holds no job definition
/// under, are one absence to this surface, so both report the one sentence — never the job
/// definition's own miss, which belongs to the operations that address the DEFINITION
/// ([`crate::job_not_found_message`]).
///
/// The rows differ along which half of the pair the endpoint does not hold and how many runs
/// the batch names.
#[tokio::test]
async fn either_half_of_the_pair_reports_the_batchs_own_sentence() {
    let (router, engine) = emulator_with_engine();
    let held = "batch-stop-pair-halves";
    create_and_start(
        &router,
        held,
        json!({ "ExecutionProperty": { "MaxConcurrentRuns": 10 } }),
    )
    .await;
    set_due_instant(&engine, held, far_future());
    let unminted = format!("{JOB_RUN_ID_PREFIX}{:064x}", 7u64);

    // (case, the job the stop addresses, how many runs it names)
    let rows: Vec<(&str, &str, usize)> = vec![
        ("the job is held and the run id is not", held, 1),
        ("the job is held and several run ids are not", held, 5),
        ("the endpoint holds no such job", "no-such-etl-job", 1),
        (
            "the endpoint holds no such job, several runs named",
            "no-such-etl-job",
            5,
        ),
    ];

    for (case, job, named) in rows {
        let run_ids: Vec<String> = (0..named).map(|n| format!("{unminted}{n}")).collect();
        let answer = ok(
            &router,
            "BatchStopJobRun",
            &json!({ "JobName": job, "JobRunIds": run_ids }),
        )
        .await;
        let reported = errors(case, &answer);
        assert_eq!(
            reported.len(),
            named,
            "case {case:?}: every run the stop could not reach is reported, got {answer}"
        );
        for entry in reported {
            let (code, message) = entry_detail(case, entry);
            assert_eq!(
                code, ENTITY_NOT_FOUND,
                "case {case:?}: expected {ENTITY_NOT_FOUND} for the entry, got {answer}"
            );
            assert_eq!(
                message,
                messages::BATCH_STOP_JOB_RUN_NOT_FOUND,
                "case {case:?}: expected the batch's own sentence, got {message:?}"
            );
            assert_ne!(
                message,
                messages::JOB_NOT_FOUND,
                "case {case:?}: a stop addresses runs, so it must not report the job \
                 definition's own miss"
            );
        }
    }
}

/// Both suites' per-entry sentences are worded as Glue words them, written out here as
/// literals so this suite pins the wording rather than restating the service's constants.
#[test]
fn the_per_entry_sentences_are_worded_as_glue_words_them() {
    assert_eq!(
        messages::BATCH_PARTITION_NOT_FOUND, "Partition not found",
        "unexpected BatchDeletePartition per-entry wording"
    );
    assert_eq!(
        messages::BATCH_STOP_JOB_RUN_NOT_FOUND, "Job Run not found.",
        "unexpected BatchStopJobRun per-entry wording"
    );
}
