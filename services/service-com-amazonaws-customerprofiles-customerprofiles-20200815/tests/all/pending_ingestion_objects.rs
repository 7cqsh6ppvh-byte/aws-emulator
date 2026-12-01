// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `GetDomain`'s `Stats.PendingIngestionObjectCount`.
//!
//! The rule under test: every counter `DomainStats` declares is reported on every read,
//! counted off the data the domain itself holds, and is 0 when there is nothing to count —
//! `PendingIngestionObjectCount` being the objects the domain has been handed to ingest and
//! has not ingested yet. Profile data reaches a domain to be ingested by being written to
//! the upload target of one of its upload jobs, and it is the START of that job that
//! performs the ingest, so what is still owed an ingest is the records of the files written
//! to jobs no call has started; once a job has been started its records are in the domain
//! and `ObjectCount` counts them instead.
//!
//! The assertions sweep the number of records a file holds, the number of jobs holding one,
//! a file holding no record at all, a re-written file and the two sides of a start — never
//! one recorded number.
//!
//! Every case goes through the real router, so what is asserted is the wire behaviour a
//! client sees. The HTTP plumbing and the create helpers are this crate's one test
//! harness, in `tests/all/domain_profile_lifecycle.rs`, and the `Stats` reader is the one
//! in `tests/all/domain_stats.rs`.

use serde_json::{json, Value};

use crate::domain_profile_lifecycle::Emulator;
use crate::domain_stats::stats;
use crate::upload_job_processing::{create_job, field, settled_job, start_job, upload_file};

/// `GetDomain`'s `Stats.PendingIngestionObjectCount`, read through this crate's one `Stats`
/// reader, which asserts every counter of the shape is reported — each is a count, so it is
/// present even when it is zero.
async fn pending(emulator: &Emulator, case: &str, domain: &str) -> i64 {
    stats(emulator, case, domain)
        .await
        .pending_ingestion_object_count
}

/// `GetDomain`'s `Stats.ObjectCount`, for the cases that assert where a job's records went.
async fn objects(emulator: &Emulator, case: &str, domain: &str) -> i64 {
    stats(emulator, case, domain).await.object_count
}

/// One upload job of this domain, mapping a single column.
async fn job(emulator: &Emulator, domain: &str, display_name: &str) -> String {
    create_job(
        emulator,
        domain,
        json!({
            "DisplayName": display_name,
            "Fields": { "email": field("email", "EMAIL_ADDRESS", "_profile.EmailAddress") },
            "UniqueKey": "email",
        }),
    )
    .await
}

/// A CSV holding `records` data rows past its header.
fn file(records: usize) -> String {
    let mut file = String::from("email\n");
    for index in 0..records {
        file.push_str(&format!("person-{index}@example.com\n"));
    }
    file
}

/// The counter follows the records waiting to be ingested, over a sweep of file sizes, of
/// the number of jobs holding one, and of a file holding no record at all.
#[tokio::test]
async fn pending_ingestion_counts_the_records_waiting_to_be_ingested() {
    let emulator = Emulator::new();
    emulator.create_domain("pendingdom", 90).await;

    // A domain with nothing waiting reports the counter at its default.
    assert_eq!(
        pending(&emulator, "a fresh domain", "pendingdom").await,
        0,
        "case \"a fresh domain\": expected no object waiting to be ingested"
    );

    // A job whose upload target has not been written holds no record, so nothing waits.
    let empty_job = job(&emulator, "pendingdom", "nothing-uploaded.csv").await;
    assert_eq!(
        pending(&emulator, "a job with nothing uploaded", "pendingdom").await,
        0,
        "case \"a job with nothing uploaded\": expected no object waiting to be ingested"
    );

    // (case, the records this write leaves on the job, what then waits). The file is
    // re-written on the same job, which is what the upload target takes until the job is
    // started, so the last write is what waits.
    let rows: [(&str, usize, i64); 5] = [
        ("a file holding one record", 1, 1),
        ("a file holding three records", 3, 3),
        ("a file holding only its header row", 0, 0),
        ("the file re-written with more records", 7, 7),
        ("the file re-written with fewer records", 2, 2),
    ];
    for (case, records, expected) in rows {
        upload_file(&emulator, "pendingdom", &empty_job, &file(records)).await;
        assert_eq!(
            pending(&emulator, case, "pendingdom").await,
            expected,
            "case {case:?}: expected {expected} object(s) waiting to be ingested"
        );
    }

    // A second job's records wait beside the first job's: the counter is the domain's, not
    // one job's.
    let second = job(&emulator, "pendingdom", "second.csv").await;
    upload_file(&emulator, "pendingdom", &second, &file(4)).await;
    assert_eq!(
        pending(&emulator, "two jobs holding files", "pendingdom").await,
        6,
        "case \"two jobs holding files\": expected the two files' records (2 + 4) to wait"
    );

    // One domain's waiting records are not another's.
    emulator.create_domain("otherpending", 90).await;
    assert_eq!(
        pending(&emulator, "another domain", "otherpending").await,
        0,
        "case \"another domain\": expected only its own records to be counted"
    );

    // A read changes nothing a later read sees.
    assert_eq!(
        pending(&emulator, "read twice", "pendingdom").await,
        6,
        "case \"read twice\": expected two reads of an unchanged domain to agree"
    );
}

/// Starting a job ingests its records, so they stop waiting and become objects of the
/// domain — the two counters move together, and the records of a job that is still waiting
/// are untouched by another job's start.
#[tokio::test]
async fn a_start_moves_a_job_s_records_out_of_the_pending_count() {
    let emulator = Emulator::new();
    emulator.create_domain("ingestpending", 90).await;

    let started = job(&emulator, "ingestpending", "started.csv").await;
    upload_file(&emulator, "ingestpending", &started, &file(3)).await;
    let waiting = job(&emulator, "ingestpending", "waiting.csv").await;
    upload_file(&emulator, "ingestpending", &waiting, "email\nada@example.com\n").await;

    assert_eq!(
        pending(&emulator, "before the start", "ingestpending").await,
        4,
        "case \"before the start\": expected both files' records (3 + 1) to wait"
    );
    let before = objects(&emulator, "before the start", "ingestpending").await;
    assert_eq!(
        before, 0,
        "case \"before the start\": a record that has not been ingested is not an object of \
         the domain, got {before}"
    );

    let (status, answer) = start_job(&emulator, "ingestpending", &started).await;
    assert_eq!(
        status, 200,
        "case \"the start\": expected StartUploadJob 200, got {status} {answer:?}"
    );

    // The start performed the ingest, so the started job's records no longer wait — only the
    // job nothing has started does.
    assert_eq!(
        pending(&emulator, "straight after the start", "ingestpending").await,
        1,
        "case \"straight after the start\": expected only the un-started job's record to wait"
    );

    // And once the processing the clock owes has fallen due, the ingested records are
    // objects of the domain: the three records reached three profiles, each held as one
    // object of the standard profile model.
    let settled = settled_job(&emulator, "ingestpending", &started).await;
    assert_eq!(
        settled.get("Status").and_then(Value::as_str),
        Some("SUCCEEDED"),
        "case \"after the span\": expected the run to have succeeded, got {settled:?}"
    );
    assert_eq!(
        (
            pending(&emulator, "after the span", "ingestpending").await,
            objects(&emulator, "after the span", "ingestpending").await
        ),
        (1, 3),
        "case \"after the span\": expected the ingested records to be objects of the domain \
         and only the un-started job's record to wait"
    );
}
