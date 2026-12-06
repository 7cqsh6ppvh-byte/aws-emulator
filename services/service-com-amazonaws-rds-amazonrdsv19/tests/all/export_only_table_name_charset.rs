// SPDX-License-Identifier: CC0-1.0

//! The CHARACTERS a name an export selector carries may be written out of, and what
//! `StartExportTask` answers an `ExportOnly` entry outside them.
//!
//! RULE under test: every NAME an `ExportOnly` entry carries is written out of the characters
//! Amazon RDS admits in one — the basic Latin letters, the digits `0`-`9`, the dollar symbol
//! and the underscore — with the `.` that separates the names of a multi-part entry. An entry
//! carrying any other character names no object a source could hold, so the call is refused
//! `InvalidParameterValue` with the sentence that states the admitted set, naming the offending
//! entry as the request wrote it, and NO export task is created. An entry written out of those
//! characters, in any of the forms the member publishes, is served.
//!
//! The rows span what the rule generalises over: the admitted characters (letters in both cases,
//! digits, `$`, `_`) and the forms the member publishes (`database`, `database.table`,
//! `database.schema.table`), against the ways a character can fall outside the set (a hyphen —
//! the character a DNS-shaped name carries — a space, a colon, a slash, a hash and a percent
//! sign), in each position an entry has (the database, the schema and the table), plus a list
//! whose SECOND entry is the broken one, so the refusal is not reached only by looking at the
//! first.
//!
//! Amazon S3, IAM and KMS are mounted beside Amazon RDS on ONE engine, exactly as the assembled
//! router mounts them, so the destination, the role and the key every row carries are ones
//! those services really hold and the only thing a row changes is the selector. Every call goes
//! over the wire as a real awsQuery form POST.

use crate::db_instances::{call, expect_error, expect_ok, subtrees, text, texts, REGION};
use crate::lifecycle_poll_loops::poll_until;
use crate::rds_s3_integration::{
    available_instance, create_bucket, emulator, export_role_policy, kms, role,
};
use service_com_amazonaws_rds_amazonrdsv19::state as st;
use smithy_server_runtime::MultiServiceRouter;

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// The Query API error code Amazon RDS answers a value a parameter does not accept with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The estate every row exports from: the source snapshot, the destination bucket, the export
/// role and the key the exported data is encrypted under.
struct Fixture {
    router: MultiServiceRouter,
    bucket: String,
    snapshot_arn: String,
    key_arn: String,
    role_arn: String,
}

/// Stand it up: an available DB instance, an available snapshot of it, the bucket, the key and
/// the role.
async fn fixture() -> Fixture {
    let (router, _engine) = emulator();
    let instance = "emu-exponly-instance";
    available_instance(&router, instance, "mysql").await;
    let snapshot = "emu-exponly-snapshot";
    expect_ok(
        "snapshot the source",
        call(
            &router,
            "CreateDBSnapshot",
            &params![
                "DBInstanceIdentifier" => instance,
                "DBSnapshotIdentifier" => snapshot,
            ],
        )
        .await,
    );
    // The snapshot is `creating` when the call answers and an export reads one that is
    // available: wait for that CONDITION rather than for a span.
    let described = params!["DBSnapshotIdentifier" => snapshot];
    poll_until(
        "snapshot the source",
        "the DB snapshot",
        || call(&router, "DescribeDBSnapshots", &described),
        |status, body| status == 200 && body.contains("<Status>available</Status>"),
    )
    .await;
    let bucket = "emu-exponly-destination".to_string();
    create_bucket(&router, &bucket, REGION).await;
    let key_arn = kms(&router)
        .create_key()
        .description("the export's encryption key")
        .send()
        .await
        .expect("the emulated KMS creates the export key")
        .key_metadata()
        .and_then(|metadata| metadata.arn())
        .expect("the created key reports its ARN")
        .to_string();
    let role_arn = role(
        &router,
        "emu-exponly-export-role",
        st::EXPORT_SERVICE_PRINCIPAL,
        Some(export_role_policy("*")),
    )
    .await;
    Fixture {
        router,
        bucket,
        snapshot_arn: format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:{snapshot}"),
        key_arn,
        role_arn,
    }
}

impl Fixture {
    /// Start one export of the fixture's snapshot, limited to `export_only`.
    async fn start(&self, identifier: &str, export_only: &[&str]) -> (u16, String) {
        let mut request: Vec<(String, String)> = vec![
            ("ExportTaskIdentifier".to_string(), identifier.to_string()),
            ("SourceArn".to_string(), self.snapshot_arn.clone()),
            ("S3BucketName".to_string(), self.bucket.clone()),
            ("IamRoleArn".to_string(), self.role_arn.clone()),
            ("KmsKeyId".to_string(), self.key_arn.clone()),
        ];
        // The awsQuery form of a list member is `ExportOnly.member.<n>`, indexed from one.
        for (at, entry) in export_only.iter().enumerate() {
            request.push((
                format!("ExportOnly.member.{}", at + 1),
                (*entry).to_string(),
            ));
        }
        call(&self.router, "StartExportTask", &request).await
    }

    /// The export tasks this Region holds under `identifier`.
    async fn tasks_under(&self, identifier: &str) -> Vec<String> {
        let reported = expect_ok(
            identifier,
            call(
                &self.router,
                "DescribeExportTasks",
                &params!["ExportTaskIdentifier" => identifier],
            )
            .await,
        );
        texts(&reported, "ExportTaskIdentifier")
    }
}

/// RULE: an `ExportOnly` entry carrying a character outside the admitted set is refused with
/// AWS's sentence naming that entry, and no export task is created.
#[tokio::test]
async fn an_export_only_entry_outside_the_admitted_characters_is_refused_and_records_nothing() {
    let fixture = fixture().await;
    // (the case, the ExportOnly list, the entry the refusal must name)
    let rows: &[(&str, &[&str], &str)] = &[
        ("a hyphen in the database name", &["sim2real-db"], "sim2real-db"),
        (
            "a hyphen in the table name",
            &["appdb.order-lines"],
            "appdb.order-lines",
        ),
        (
            "a hyphen in the schema of a three-part entry",
            &["appdb.public-main.orders"],
            "appdb.public-main.orders",
        ),
        ("a space", &["app db"], "app db"),
        ("a colon", &["appdb:orders"], "appdb:orders"),
        ("a slash", &["appdb/orders"], "appdb/orders"),
        ("a hash", &["appdb.orders#1"], "appdb.orders#1"),
        ("a percent sign", &["appdb.orders%"], "appdb.orders%"),
        (
            "the SECOND entry of a list, the first being well formed",
            &["appdb", "appdb.order-lines"],
            "appdb.order-lines",
        ),
    ];
    for (index, (case, export_only, offending)) in rows.iter().enumerate() {
        let identifier = format!("emu-exponly-refused-{index}");
        let answered = fixture.start(&identifier, export_only).await;
        let body = expect_error(case, answered, 400, INVALID_PARAMETER_VALUE);
        let expected = format!(
            "{offending} isn't a valid valid table name for the export table task. Table names \
             can contain only basic Latin letters, digits 0-9, dollar symbols ($), and \
             underscores (_)."
        );
        let answered_message = text(&body, "Message");
        assert_eq!(
            answered_message, expected,
            "case {case:?}: expected the message {expected:?}, got {answered_message:?} in \
             {body}"
        );
        let kind = text(&body, "Type");
        assert_eq!(
            kind, "Sender",
            "case {case:?}: expected a Sender fault, got {kind:?} in {body}"
        );
        // A refused export records nothing: the Region holds no task under the identifier.
        let held = fixture.tasks_under(&identifier).await;
        assert!(
            held.is_empty(),
            "case {case:?}: a refused export records no task, got {held:?}"
        );
    }
}

/// RULE, the other side of it: an entry written out of the admitted characters is SERVED, in
/// every form the member publishes, and the task it creates carries the selector it was given.
#[tokio::test]
async fn an_export_only_entry_inside_the_admitted_characters_is_served() {
    let fixture = fixture().await;
    // (the case, the ExportOnly list) — the admitted characters in each position, across the
    // one-, two- and three-part forms the member publishes.
    let rows: &[(&str, &[&str])] = &[
        ("one database", &["appdb"]),
        ("a database and a table", &["appdb.orders"]),
        ("a database, a schema and a table", &["appdb.public.orders"]),
        ("digits and an underscore", &["app_db2.order_lines_2024"]),
        ("a dollar symbol, as MySQL admits in a name", &["app$db.order$lines"]),
        ("upper-case Latin letters", &["APPDB.ORDERS"]),
        ("two well-formed entries", &["appdb", "otherdb.public.ledger"]),
    ];
    for (index, (case, export_only)) in rows.iter().enumerate() {
        let identifier = format!("emu-exponly-served-{index}");
        let body = expect_ok(case, fixture.start(&identifier, export_only).await);
        let reported = text(&body, "ExportTaskIdentifier");
        assert_eq!(
            reported, identifier,
            "case {case:?}: expected the accepted export to report its own identifier, got \
             {body}"
        );
        let carried: Vec<String> = subtrees(&body, "ExportOnly")
            .into_iter()
            .flat_map(|list| texts(&list, "member"))
            .collect();
        let expected: Vec<String> = export_only.iter().map(|only| (*only).to_string()).collect();
        assert_eq!(
            carried, expected,
            "case {case:?}: expected the task to carry the selector the request named, got \
             {body}"
        );
        // And the Region holds exactly that one task under the identifier.
        let held = fixture.tasks_under(&identifier).await;
        assert_eq!(
            held,
            vec![identifier.clone()],
            "case {case:?}: expected the served export to be held under its identifier, got \
             {held:?}"
        );
    }
}
