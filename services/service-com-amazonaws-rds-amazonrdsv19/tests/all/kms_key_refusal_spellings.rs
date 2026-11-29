// SPDX-License-Identifier: CC0-1.0

//! A `KmsKeyId` / `KMSKeyId` spelled in no way the member accepts, on the paths that take
//! one.
//!
//! The member is documented the same way wherever this service takes one — "the Amazon Web
//! Services KMS key identifier is the key ARN, key ID, alias ARN, or alias name for the KMS
//! key" (`smithy_query(query="doc",shape="CopyDBSnapshotMessage",member="KmsKeyId")`) — so a
//! value of none of those four forms names no key of any account, which is the same thing the
//! one modelled `KMSKeyNotAccessibleFault` reports for a key that cannot be reached (HTTP
//! 400, `Error/Type` `Sender`). The sibling suite `encryption_key_accessibility.rs` covers
//! the other half, where the value IS one of the four forms and the key behind it cannot
//! encrypt; this one covers the form itself, and the fact that such a request creates
//! nothing.
//!
//! Asserted over a TABLE crossing
//!
//! * the paths that take a key reference and check its form — both snapshot copies
//!   (`CopyDBSnapshot`, `CopyDBClusterSnapshot`) and the custom engine version
//!   (`CreateCustomDBEngineVersion`), which between them spell the member both ways the model
//!   spells it;
//! * with values that are none of the four forms: a value of a key id's LENGTH outside its
//!   alphabet, a truncated key id, an ARN of another service, and an alias name missing the
//!   `alias/` prefix the member requires of one. A plain word is NOT among them: that single
//!   value is already asserted against two of these paths by
//!   `parameter_group_and_snapshot_copies.rs` and `custom_db_engine_versions.rs`, so this
//!   table carries only the forms no suite covers.
//!
//! Each row asserts the status, the wire `<Code>`, the `Sender` class, that the refusal names
//! the value the request carried, and that the resource the row asked for is reported by
//! nothing.

use crate::db_instances::{call, expect_error, expect_ok, text, texts, wait_for_settle};
use crate::rds_s3_integration::{available_cluster, available_instance, emulator};
use smithy_server_runtime::MultiServiceRouter;

/// The DB instance the copied DB snapshot is taken from.
const SOURCE_INSTANCE: &str = "emu-key-form-source-db";

/// The DB snapshot every `CopyDBSnapshot` row copies.
const SOURCE_SNAPSHOT: &str = "emu-key-form-source-snap";

/// The DB cluster the copied cluster snapshot is taken from.
const SOURCE_CLUSTER: &str = "emu-key-form-source-cluster";

/// The DB cluster snapshot every `CopyDBClusterSnapshot` row copies.
const SOURCE_CLUSTER_SNAPSHOT: &str = "emu-key-form-source-cluster-snap";

/// The engine family the custom-engine-version rows create a CEV of, and the name form that
/// engine documents for one (`CreateCustomDBEngineVersion$EngineVersion`:
/// *major*.*minor*.*customized_string* for the Microsoft SQL Server engines).
const CEV_ENGINE: &str = "sqlserver-dev-ee";

/// Stand the sources up, so no refusal below can come from a source that is missing or not
/// yet available.
async fn fixture() -> MultiServiceRouter {
    let (router, _engine) = emulator();
    available_instance(&router, SOURCE_INSTANCE, "mysql").await;
    expect_ok(
        "snapshot the source instance",
        call(
            &router,
            "CreateDBSnapshot",
            &[
                ("DBInstanceIdentifier", SOURCE_INSTANCE),
                ("DBSnapshotIdentifier", SOURCE_SNAPSHOT),
            ],
        )
        .await,
    );
    available_cluster(&router, SOURCE_CLUSTER, "aurora-postgresql").await;
    expect_ok(
        "snapshot the source cluster",
        call(
            &router,
            "CreateDBClusterSnapshot",
            &[
                ("DBClusterIdentifier", SOURCE_CLUSTER),
                ("DBClusterSnapshotIdentifier", SOURCE_CLUSTER_SNAPSHOT),
            ],
        )
        .await,
    );
    // Both snapshots are answered in a status the clock owes `available`, and a copy reads a
    // source that holds data: the fixture waits that span out once, for both.
    wait_for_settle();
    router
}

/// One value of the table: what is wrong with it, and the value itself.
struct ValueRow {
    case: &'static str,
    value: &'static str,
}

/// Values that are none of the four forms the member documents.
fn malformed_values() -> Vec<ValueRow> {
    vec![
        ValueRow {
            // A key id is a 36-character lowercase-hexadecimal uuid, so a value of that
            // length outside its alphabet is still not one.
            case: "a value of a key id's length outside its alphabet",
            value: "zzzzzzzz-zzzz-zzzz-zzzz-zzzzzzzzzzzz",
        },
        ValueRow {
            case: "a truncated key id",
            value: "11111111-2222-3333",
        },
        ValueRow {
            case: "an ARN of another service",
            value: "arn:aws:s3:::emu-key-form-bucket",
        },
        ValueRow {
            case: "an alias name missing the alias/ prefix",
            value: "emu-key-form-alias",
        },
    ]
}

/// One path of the table: the call, the member that names its key, and the resource it would
/// have created.
struct PathRow {
    case: &'static str,
    action: &'static str,
    /// `KmsKeyId` on the snapshot copies, `KMSKeyId` on the custom engine version — the two
    /// spellings the model uses.
    key_member: &'static str,
    /// The describe that would report what this row asked for, and the member it is named
    /// under there.
    describe: &'static str,
    created_member: &'static str,
    created_name: String,
    params: Vec<(&'static str, String)>,
}

/// The paths that take a key reference and check its form, with the rest of the request each
/// needs to reach that check.
///
/// `tag` distinguishes the resources one pass over the table would ask for from another's, so
/// no row is ever refused for a name a previous row already took.
fn path_rows(tag: &str) -> Vec<PathRow> {
    let snapshot_copy = format!("emu-key-form-snap-copy-{tag}");
    let cluster_snapshot_copy = format!("emu-key-form-cluster-copy-{tag}");
    let cev_version = format!("15.00.4385.2.kms_form{tag}");
    vec![
        PathRow {
            case: "CopyDBSnapshot",
            action: "CopyDBSnapshot",
            key_member: "KmsKeyId",
            describe: "DescribeDBSnapshots",
            created_member: "DBSnapshotIdentifier",
            created_name: snapshot_copy.clone(),
            params: vec![
                ("SourceDBSnapshotIdentifier", SOURCE_SNAPSHOT.to_string()),
                ("TargetDBSnapshotIdentifier", snapshot_copy),
            ],
        },
        PathRow {
            case: "CopyDBClusterSnapshot",
            action: "CopyDBClusterSnapshot",
            key_member: "KmsKeyId",
            describe: "DescribeDBClusterSnapshots",
            created_member: "DBClusterSnapshotIdentifier",
            created_name: cluster_snapshot_copy.clone(),
            params: vec![
                (
                    "SourceDBClusterSnapshotIdentifier",
                    SOURCE_CLUSTER_SNAPSHOT.to_string(),
                ),
                ("TargetDBClusterSnapshotIdentifier", cluster_snapshot_copy),
            ],
        },
        PathRow {
            case: "CreateCustomDBEngineVersion",
            action: "CreateCustomDBEngineVersion",
            key_member: "KMSKeyId",
            describe: "DescribeDBEngineVersions",
            created_member: "EngineVersion",
            created_name: cev_version.clone(),
            params: vec![
                ("Engine", CEV_ENGINE.to_string()),
                ("EngineVersion", cev_version),
            ],
        },
    ]
}

/// Whether the describe that would hold what a row asked for reports it.
async fn is_recorded(router: &MultiServiceRouter, row: &PathRow) -> bool {
    let no_params: [(&str, &str); 0] = [];
    let body = expect_ok(row.describe, call(router, row.describe, &no_params).await);
    texts(&body, row.created_member)
        .iter()
        .any(|held| held == &row.created_name)
}

#[tokio::test]
async fn a_key_reference_of_no_documented_form_is_refused_and_creates_nothing() {
    let router = fixture().await;

    for (index, value) in malformed_values().into_iter().enumerate() {
        for row in path_rows(&format!("r{index}")) {
            let case = format!("{} with {}", row.case, value.case);
            let mut params = row.params.clone();
            params.push((row.key_member, value.value.to_string()));
            let body = expect_error(
                &case,
                call(&router, row.action, &params).await,
                400,
                "KMSKeyNotAccessibleFault",
            );
            let kind = text(&body, "Type");
            assert_eq!(
                kind, "Sender",
                "case {case:?}: expected a Sender fault, got {kind:?} in {body}"
            );
            // The refusal is about the value the REQUEST carried, so it names it.
            let message = text(&body, "Message");
            assert!(
                message.contains(value.value),
                "case {case:?}: expected the message to name {:?}, got {message:?}",
                value.value
            );

            // And it is a decision about the request, answered before anything is minted.
            assert!(
                !is_recorded(&router, &row).await,
                "case {case:?}: a refused call records nothing, but {} reports {:?}",
                row.describe,
                row.created_name
            );
        }
    }
}
