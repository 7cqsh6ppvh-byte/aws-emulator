// SPDX-License-Identifier: CC0-1.0

//! HOW the file a snapshot export writes beside its data reports a database it covered that
//! held nothing to write.
//!
//! The rule this suite pins: **a `perTableStatus` entry of `export_tables_info_<…>.json` for a
//! target the export wrote nothing for carries the reason as a NESTED warning — a
//! `warningMessage` holding a `skippedDatabase` list of `{"reason": …}` objects — and carries
//! none of the members an entry for a target that WAS written carries (no status, no size, no
//! file list), while an entry for a table that was written carries those and no warning.** So
//! the one path a client reads a skip from, `warningMessage.skippedDatabase[*].reason`, is the
//! path the document really has, and a consumer validating the document finds no member AWS
//! does not emit.
//!
//! The reason token itself is fixed: `DATABASE_IS_EMPTY` for a database the export covered that
//! held no table of its own, which is what tooling branches on to tell "nothing to export" from
//! "extraction failed".
//!
//! The rows span what the rule generalises over: a source where EVERY covered target was
//! skipped (no client ever connected to it, so the document carries skips alone) and one where a
//! written table sits BESIDE a skipped database (so the document carries both kinds of entry at
//! once, and each carries only its own members).
//!
//! Amazon S3, IAM and KMS are mounted beside this service on ONE engine, exactly as the
//! assembled router mounts them, and the document asserted here is the object Amazon S3 itself
//! hands back through `ListObjectsV2` and `GetObject`.

use serde_json::Value;
use service_com_amazonaws_rds_amazonrdsv19::state as st;

use crate::db_instance_engine_endpoint::{
    available_instance, postgres_login, Transport, DATABASE, MASTER_PASSWORD, MASTER_USER,
};
use crate::db_instances::{call, expect_ok};
use crate::postgres_snapshot_export_system_catalog::{
    available_snapshot, destination, listed_keys, object_bytes,
};
use crate::rds_s3_integration::emulator;

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The database a PostgreSQL server's own initialisation creates, which a snapshot of an
/// instance no client has written to carries and an export of that snapshot covers: `postgres`.
const SERVER_DATABASE: &str = "postgres";

/// The members an entry for a target nothing was written for must NOT carry: a skipped target
/// has no status of its own, no size and no file list, and names the database only as the
/// entry's `target`.
const MEMBERS_A_SKIP_DOES_NOT_CARRY: &[&str] =
    &["status", "skipReason", "sizeGB", "files", "database"];

/// One row: the source an export is taken of, what a client wrote into it first, and what the
/// export's own file must then report.
struct Row {
    case: &'static str,
    slug: &'static str,
    /// The statements a client runs on the database the instance came with, `&[]` for a source
    /// no client has connected to at all.
    seeded: &'static [&'static str],
    /// The `<schema>.<table>` targets the export must report as WRITTEN.
    written: &'static [&'static str],
    /// The databases it must report as skipped, each with the empty-database reason.
    skipped: &'static [&'static str],
}

const ROWS: &[Row] = &[
    Row {
        case: "a source no client has connected to, whose every covered target is skipped",
        slug: "emu-skipwarn-bare",
        seeded: &[],
        written: &[],
        skipped: &[SERVER_DATABASE],
    },
    Row {
        case: "a source carrying one written table beside the server's own empty database",
        slug: "emu-skipwarn-mixed",
        seeded: &[
            "CREATE TABLE gauges (id integer PRIMARY KEY, reading integer)",
            "INSERT INTO gauges VALUES (1, 7)",
        ],
        written: &["public.gauges"],
        skipped: &[SERVER_DATABASE],
    },
];

/// Every row: the export's own file reports each skipped database through the nested warning and
/// nothing else, and each written table through its own members and no warning.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skipped_database_is_reported_as_a_nested_warning() {
    for row in ROWS {
        let (router, _engine) = emulator();
        let instance = format!("{}-source", row.slug);
        let snapshot = format!("{}-snapshot", row.slug);
        let task = format!("{}-task", row.slug);
        let (address, port) = available_instance(&router, &instance, "postgres", &[]).await;
        if !row.seeded.is_empty() {
            let mut session = postgres_login(
                &address,
                port,
                Transport::Tls,
                MASTER_USER,
                MASTER_PASSWORD,
                Some(DATABASE),
            )
            .await
            .unwrap_or_else(|refusal| {
                panic!(
                    "case {:?}: the master user must be admitted, got {refusal:?}",
                    row.case
                )
            });
            for statement in row.seeded {
                session.query(statement).await.unwrap_or_else(|refusal| {
                    panic!(
                        "case {:?}: {statement:?} must run, got {refusal:?}",
                        row.case
                    )
                });
            }
        }

        let destination = destination(&router, row.slug).await;
        let source_arn = available_snapshot(&router, &instance, &snapshot).await;
        expect_ok(
            row.case,
            call(
                &router,
                "StartExportTask",
                &params![
                    "ExportTaskIdentifier" => task,
                    "SourceArn" => source_arn,
                    "S3BucketName" => destination.bucket,
                    "IamRoleArn" => destination.role_arn,
                    "KmsKeyId" => destination.key_id,
                ],
            )
            .await,
        );

        let keys = listed_keys(&router, &destination.bucket).await;
        let manifest_key = keys
            .iter()
            .find(|key| key.contains("export_tables_info"))
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the export writes the file that says what it wrote, got {keys:?}",
                    row.case
                )
            })
            .clone();
        let manifest = object_bytes(&router, &destination.bucket, &manifest_key).await;
        let document: Value = serde_json::from_slice(&manifest).unwrap_or_else(|error| {
            panic!(
                "case {:?}: the export's JSON file must parse: {error}",
                row.case
            )
        });
        let entries = document
            .get("perTableStatus")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {:?}: expected perTableStatus in {document}", row.case))
            .clone();

        // The skips, read the way a client reads them: every `(target, reason)` the nested
        // warning path yields, and nothing outside it.
        let reported: Vec<(String, String)> = entries
            .iter()
            .flat_map(|entry| {
                let target = entry
                    .get("target")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                entry
                    .get("warningMessage")
                    .and_then(|warning| warning.get("skippedDatabase"))
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    .iter()
                    .map(|skip| {
                        (
                            target.clone(),
                            skip.get("reason")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let wanted: Vec<(String, String)> = row
            .skipped
            .iter()
            .map(|database| {
                (
                    (*database).to_string(),
                    st::SKIP_REASON_DATABASE_IS_EMPTY.to_string(),
                )
            })
            .collect();
        assert_eq!(
            reported, wanted,
            "case {:?}: expected the skipped databases {wanted:?}, got {document}",
            row.case
        );

        // A skipped entry carries the warning and NOTHING ELSE: none of the members an entry
        // for a written target carries.
        for entry in &entries {
            if entry.get("warningMessage").is_none() {
                continue;
            }
            for member in MEMBERS_A_SKIP_DOES_NOT_CARRY {
                assert!(
                    entry.get(member).is_none(),
                    "case {:?}: a skipped target carries no {member:?} member, got {entry}",
                    row.case
                );
            }
        }

        // And the entries for the tables that WERE written are untouched by the rule: each
        // reports the status the export ended in and carries no warning.
        for target in row.written {
            let entry = entries
                .iter()
                .find(|entry| entry.get("target").and_then(Value::as_str) == Some(*target))
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?}: expected {target} in the export's file, got {document}",
                        row.case
                    )
                });
            assert_eq!(
                entry.get("status").and_then(Value::as_str),
                Some(st::EXPORT_TASK_STATUS_COMPLETE),
                "case {:?}: a table that was written reports the export's status, got {entry}",
                row.case
            );
            assert!(
                entry.get("warningMessage").is_none(),
                "case {:?}: a table that was written carries no warning, got {entry}",
                row.case
            );
        }
    }
}
