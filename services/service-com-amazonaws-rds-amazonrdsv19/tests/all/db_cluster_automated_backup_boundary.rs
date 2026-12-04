// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the RETAINED automated backup of a DELETED DB CLUSTER: the boundary
//! `DeleteDBCluster`, `DescribeDBClusterAutomatedBackups` and
//! `DeleteDBClusterAutomatedBackup` draw between a backup that is there and one that is gone.
//!
//! Every call goes over the wire through `db_instances::emulator`, the one mounting helper
//! this test target has, as a real awsQuery form POST carrying the SigV4 credential scope the
//! router keys on, and every assertion reads the XML the emulator answered with.
//!
//! The rule under test: a DB cluster that keeps automated backups and is deleted with
//! `DeleteAutomatedBackups` turned off leaves an automated backup behind — reported `retained`
//! by `DescribeDBClusterAutomatedBackups`, keyed by the source cluster's own
//! `DbClusterResourceId`, after the cluster itself has left the store —
//! `DeleteDBClusterAutomatedBackup` removes exactly that backup and answers it, after which
//! the same id resolves to nothing and is refused `DBClusterAutomatedBackupNotFoundFault`;
//! while a resource id whose cluster is still here names that cluster's own `active` backup,
//! which this delete cannot take (`InvalidDBClusterAutomatedBackupStateFault`).
//!
//! The rows span what the rule generalises over: the ENGINE the source cluster runs, the
//! retention period it keeps backups for (the floor, a middle value and the published
//! ceiling), and what the delete asked for — the member sent FALSE, the member left absent
//! (the documented default, which removes the backup) and the member sent TRUE. A DB cluster's
//! `BackupRetentionPeriod` has a FLOOR of one day ("Retention period must be between 1 and
//! 35"), so there is no cluster that keeps no automated backups at all to span.
//!
//! Nothing here waits on the clock: every transition this service owes is waited for by
//! polling a REPORTING call through the one poll loop this test target has
//! (`crate::lifecycle_poll_loops::poll_until`), so what ends a wait is the CONDITION.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{
    call, emulator, expect_error, expect_ok, optional_text, subtrees, text, texts, REGION,
};
use crate::lifecycle_poll_loops::poll_until;

/// The account id every generated emulator presents, which the ARNs below are read against.
const ACCOUNT: &str = "000000000000";

/// The wire error `<Code>` the model binds `DBClusterAutomatedBackupNotFoundFault` to.
const NOT_FOUND: &str = "DBClusterAutomatedBackupNotFoundFault";

/// The wire error `<Code>` the model binds `InvalidDBClusterAutomatedBackupStateFault` to.
const INVALID_STATE: &str = "InvalidDBClusterAutomatedBackupStateFault";

/// What the delete asked about the automated backups of the cluster it retired.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// `DeleteAutomatedBackups=false`: keep them.
    Keep,
    /// The member absent, which is the documented default: remove them.
    Default,
    /// `DeleteAutomatedBackups=true`: remove them.
    Remove,
}

impl Asked {
    /// The member as the delete sends it, if at all.
    fn member(self) -> Option<&'static str> {
        match self {
            Self::Keep => Some("false"),
            Self::Default => None,
            Self::Remove => Some("true"),
        }
    }

    /// Whether a cluster that keeps automated backups leaves one behind under this request.
    fn retains(self) -> bool {
        self == Self::Keep
    }
}

/// One row: a cluster to create, delete and then look for the backup of.
struct Row {
    case: &'static str,
    identifier: &'static str,
    engine: &'static str,
    /// `BackupRetentionPeriod` the cluster is created with; zero keeps no backups at all.
    retention: i32,
    asked: Asked,
    /// Which spelling of the backup the reclamation names it by: its own ARN when set, the
    /// source cluster's `DbClusterResourceId` otherwise. The operation documents both.
    by_arn: bool,
}

/// The rows differ along what the rule generalises over: the engine, the retention period,
/// what the delete asked about the backups, and which spelling the reclamation names the
/// backup by.
const ROWS: &[Row] = &[
    Row {
        case: "an aurora-mysql cluster whose delete keeps the backup",
        identifier: "emu-cab-mysql-keep",
        engine: "aurora-mysql",
        // `BackupRetentionPeriod`'s floor for a cluster that keeps backups at all.
        retention: 1,
        asked: Asked::Keep,
        by_arn: false,
    },
    Row {
        case: "an aurora-postgresql cluster whose backup is reclaimed by its ARN",
        identifier: "emu-cab-pg-keep",
        engine: "aurora-postgresql",
        retention: 7,
        asked: Asked::Keep,
        by_arn: true,
    },
    Row {
        case: "a cluster at the published retention ceiling whose delete keeps the backup",
        identifier: "emu-cab-max-keep",
        engine: "aurora-mysql",
        // The ceiling `BackupRetentionPeriod` publishes ("a value from 0 to 35").
        retention: 35,
        asked: Asked::Keep,
        by_arn: false,
    },
    Row {
        case: "a cluster whose delete takes the documented default",
        identifier: "emu-cab-default",
        engine: "aurora-mysql",
        retention: 7,
        asked: Asked::Default,
        by_arn: false,
    },
    Row {
        case: "a cluster whose delete removes the backups",
        identifier: "emu-cab-remove",
        engine: "aurora-postgresql",
        retention: 7,
        asked: Asked::Remove,
        by_arn: true,
    },
];

/// `DescribeDBClusters` for one cluster, as the HTTP status and the body.
async fn read_cluster(router: &MultiServiceRouter, identifier: &str) -> (u16, String) {
    call(
        router,
        "DescribeDBClusters",
        &[("DBClusterIdentifier", identifier)],
    )
    .await
}

/// `DescribeDBClusterAutomatedBackups` for one source cluster's resource id, as the HTTP
/// status and the body.
async fn read_backup(router: &MultiServiceRouter, resource_id: &str) -> (u16, String) {
    call(
        router,
        "DescribeDBClusterAutomatedBackups",
        &[("DbClusterResourceId", resource_id)],
    )
    .await
}

/// Create the row's cluster and poll it to `available`, answering its `DbClusterResourceId`.
async fn available_cluster(router: &MultiServiceRouter, row: &Row) -> String {
    let retention = row.retention.to_string();
    expect_ok(
        row.case,
        call(
            router,
            "CreateDBCluster",
            &[
                ("DBClusterIdentifier", row.identifier),
                ("Engine", row.engine),
                ("MasterUsername", "emuadmin"),
                ("MasterUserPassword", "emu-Secret-99"),
                ("BackupRetentionPeriod", retention.as_str()),
            ],
        )
        .await,
    );
    let (body, _) = poll_until(
        row.case,
        &format!("{} reaching available", row.identifier),
        || read_cluster(router, row.identifier),
        |status, body| {
            status == 200 && optional_text(body, "Status").as_deref() == Some("available")
        },
    )
    .await;
    text(&body, "DbClusterResourceId")
}

#[tokio::test]
async fn a_deleted_clusters_retained_automated_backup_appears_and_is_then_reclaimed() {
    let router = emulator();

    for row in ROWS {
        let resource_id = available_cluster(&router, row).await;
        // While the cluster is here its own backup is the `active` one, keyed by the same
        // resource id the retained record will be keyed by — so the id a client read before
        // the delete is the id it reads the backup by after it.
        let reported = expect_ok(row.case, read_backup(&router, &resource_id).await);
        assert_eq!(
            text(&reported, "Status"),
            "active",
            "case {:?}: a cluster that is still here has an active backup: {reported}",
            row.case
        );

        let mut delete = vec![
            ("DBClusterIdentifier", row.identifier),
            ("SkipFinalSnapshot", "true"),
        ];
        if let Some(member) = row.asked.member() {
            delete.push(("DeleteAutomatedBackups", member));
        }
        expect_ok(row.case, call(&router, "DeleteDBCluster", &delete).await);
        // The cluster's removal is the transition the accepted delete OWES, so the reads
        // below are made once the cluster itself has left the store — waited for by polling
        // the report, never by sleeping.
        poll_until(
            row.case,
            &format!("{} leaving the store", row.identifier),
            || read_cluster(&router, row.identifier),
            |status, _| status == 404,
        )
        .await;

        let retains = row.asked.retains();
        // WHICH spelling this row names the backup by: the operation takes either the source
        // cluster's resource id or the backup's own ARN.
        let named = match row.by_arn {
            true => format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster-auto-backup:{resource_id}"),
            false => resource_id.clone(),
        };
        if !retains {
            // A delete that was not asked to keep the backup leaves nothing for the report to
            // find, and nothing for the reclamation to take.
            expect_error(
                row.case,
                read_backup(&router, &resource_id).await,
                404,
                NOT_FOUND,
            );
            expect_error(
                row.case,
                call(
                    &router,
                    "DeleteDBClusterAutomatedBackup",
                    &[("DbClusterResourceId", named.as_str())],
                )
                .await,
                404,
                NOT_FOUND,
            );
            continue;
        }

        // The retained backup: the properties the cluster had when the delete was accepted,
        // under the status the member documents for "automated backups for deleted clusters".
        let (body, _) = poll_until(
            row.case,
            &format!("the retained backup of {}", row.identifier),
            || read_backup(&router, &resource_id),
            |status, _| status == 200,
        )
        .await;
        let backups = subtrees(&body, "DBClusterAutomatedBackup");
        assert_eq!(
            backups.len(),
            1,
            "case {:?}: exactly one backup is reported for one source cluster, got {body}",
            row.case
        );
        let backup = &backups[0];
        assert_eq!(
            text(backup, "Status"),
            "retained",
            "case {:?}: the backup of a deleted cluster is retained: {backup}",
            row.case
        );
        assert_eq!(
            text(backup, "DBClusterIdentifier"),
            row.identifier,
            "case {:?}: the backup names the cluster it was taken of: {backup}",
            row.case
        );
        assert_eq!(
            text(backup, "DbClusterResourceId"),
            resource_id,
            "case {:?}: the backup is keyed by the source cluster's resource id: {backup}",
            row.case
        );
        assert_eq!(
            text(backup, "Engine"),
            row.engine,
            "case {:?}: the backup reports the engine the source cluster ran: {backup}",
            row.case
        );
        assert_eq!(
            text(backup, "BackupRetentionPeriod"),
            row.retention.to_string(),
            "case {:?}: the backup reports the retention the source cluster kept: {backup}",
            row.case
        );
        assert_eq!(
            text(backup, "DBClusterAutomatedBackupsArn"),
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster-auto-backup:{resource_id}"),
            "case {:?}: {backup}",
            row.case
        );
        assert_eq!(
            texts(backup, "EarliestTime").len(),
            1,
            "case {:?}: the backup reports the window it can be restored to: {backup}",
            row.case
        );
        // The `retained` status is also what the documented status filter selects it by, and
        // the cluster it names is gone, so the report is the only place it is left.
        let filtered = expect_ok(
            row.case,
            call(
                &router,
                "DescribeDBClusterAutomatedBackups",
                &[
                    ("Filters.Filter.1.Name", "status"),
                    ("Filters.Filter.1.Values.Value.1", "retained"),
                ],
            )
            .await,
        );
        assert!(
            texts(&filtered, "DbClusterResourceId").contains(&resource_id),
            "case {:?}: the retained backup is selected by the status filter: {filtered}",
            row.case
        );

        // The reclamation answers the backup it removed — the same record the report carried —
        // named by whichever of the two spellings this row carries.
        let removed = expect_ok(
            row.case,
            call(
                &router,
                "DeleteDBClusterAutomatedBackup",
                &[("DbClusterResourceId", named.as_str())],
            )
            .await,
        );
        assert_eq!(
            text(&removed, "DbClusterResourceId"),
            resource_id,
            "case {:?}: the delete answers the backup it removed: {removed}",
            row.case
        );
        assert_eq!(
            text(&removed, "Status"),
            "retained",
            "case {:?}: {removed}",
            row.case
        );
        // And after it the backup reads as gone, so a repeat delete is the not-found refusal.
        expect_error(
            row.case,
            read_backup(&router, &resource_id).await,
            404,
            NOT_FOUND,
        );
        let refused = expect_error(
            row.case,
            call(
                &router,
                "DeleteDBClusterAutomatedBackup",
                &[("DbClusterResourceId", named.as_str())],
            )
            .await,
            404,
            NOT_FOUND,
        );
        // The refusal names the `DbClusterResourceId` the request carried, in whichever of the
        // two spellings this row named the backup by.
        let expected = format!(
            "The DB cluster automated backups weren't found for the following DB cluster \
             resource id: {named}."
        );
        assert_eq!(
            text(&refused, "Message"),
            expected,
            "case {:?}: the repeat delete is refused the sentence Amazon RDS words for this \
             call: {refused}",
            row.case
        );
    }
}

#[tokio::test]
async fn the_backup_of_a_cluster_that_is_still_here_is_not_this_deletes_to_take() {
    let router = emulator();
    let row = Row {
        case: "a live cluster's own automated backup",
        identifier: "emu-cab-live",
        engine: "aurora-mysql",
        retention: 7,
        asked: Asked::Keep,
        by_arn: false,
    };
    let resource_id = available_cluster(&router, &row).await;

    // "The automated backup is in an invalid state. For example, this automated backup is
    // associated with an active cluster": the backups of a cluster this service still holds
    // go with that cluster, so this call refuses them and removes nothing.
    let refused = expect_error(
        row.case,
        call(
            &router,
            "DeleteDBClusterAutomatedBackup",
            &[("DbClusterResourceId", resource_id.as_str())],
        )
        .await,
        400,
        INVALID_STATE,
    );
    assert!(
        text(&refused, "Message").contains(row.identifier),
        "case {:?}: the refusal names the active cluster the backup belongs to: {refused}",
        row.case
    );
    let still_there = expect_ok(row.case, read_backup(&router, &resource_id).await);
    assert_eq!(
        text(&still_there, "Status"),
        "active",
        "case {:?}: the refused delete removed nothing: {still_there}",
        row.case
    );

    // An id no cluster of this region ever had names no backup at all, which is the
    // not-found refusal rather than the state one — and its sentence names the id the request
    // carried, which is the only place that value can come from.
    const NEVER_ALLOCATED: &str = "cluster-NOTHINGHEREATALL00000000";
    let refused = expect_error(
        row.case,
        call(
            &router,
            "DeleteDBClusterAutomatedBackup",
            &[("DbClusterResourceId", NEVER_ALLOCATED)],
        )
        .await,
        404,
        NOT_FOUND,
    );
    let expected = format!(
        "The DB cluster automated backups weren't found for the following DB cluster resource \
         id: {NEVER_ALLOCATED}."
    );
    assert_eq!(
        text(&refused, "Message"),
        expected,
        "case {:?}: the refusal names the resource id it could not resolve: {refused}",
        row.case
    );
}
