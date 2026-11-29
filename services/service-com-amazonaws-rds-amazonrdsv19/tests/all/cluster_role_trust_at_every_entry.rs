// SPDX-License-Identifier: CC0-1.0

//! The TRUST a DB CLUSTER's IAM role association needs, at EVERY call that records one.
//!
//! The rule under test: **an IAM role is associated with a DB cluster only where the trust
//! policy that role carries lets the service principal Amazon RDS acts under
//! (`rds.amazonaws.com`) perform `sts:AssumeRole` on it; any other document is refused
//! `InvalidParameterValue` with the one fixed role-integration sentence and records nothing —
//! whichever call records the association.** An association is what lets the engine ACT UNDER
//! the role, so a role Amazon RDS cannot take on leaves it with nothing to act under: that is
//! as true of the `AssociatedRoles` a cluster is CREATED or RESTORED with ("you can use the
//! AssociatedRoles parameter to associate one or more Amazon Web Services Identity and Access
//! Management roles with the DB cluster", `CreateDBCluster`) as it is of the one
//! `AddRoleToDBCluster` makes, because each entry of those lists is the same association that
//! call makes.
//!
//! A refusal leaves nothing behind: a create or restore AWS would never have accepted leaves no
//! cluster for a later call to find, and a refused `AddRoleToDBCluster` leaves the associations
//! the cluster already holds alone. A role the principal MAY assume is the positive control — it
//! is recorded, and reported with the terminal `ACTIVE` status an association in place carries —
//! so what the refused rows pin is a refusal rather than an estate nothing can build.
//!
//! The rows span what the rule generalises over: WHICH service principal the trust policy names,
//! HOW MANY it names, WHICH action it grants and WHAT effect it states — each on a document whose
//! ARN form, length and feature name are all valid, so the only thing left to decide is the
//! trust — and the ENTRY the association is recorded through: `CreateDBCluster`'s inline
//! `AssociatedRoles`, `RestoreDBClusterFromSnapshot`'s, `RestoreDBClusterToPointInTime`'s,
//! `RestoreDBClusterFromS3`'s, and the `AddRoleToDBCluster` call each of those lists carries an
//! entry of.
//!
//! Every call goes over the wire against this service mounted beside the emulated IAM the trust
//! decision resolves against, exactly as the assembled router mounts them, and the sentence is
//! spelled out here rather than taken from the code under test.

use service_com_amazonaws_rds_amazonrdsv19::state as st;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, expect_error, expect_ok, text, REGION};
use crate::lifecycle_poll_loops::poll_until;
use crate::rds_s3_integration::{
    associated_roles, create_bucket, emulator, put_object, role, role_with_trust_document,
};

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The master user every cluster below is created with — test credentials, and the only place
/// in this suite they appear.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-41";

/// The service principal a role Amazon RDS acts under for a DB cluster feature must trust.
const RDS_PRINCIPAL: &str = "rds.amazonaws.com";

/// The `Status` an association that holds reports.
const ACTIVE: &str = "ACTIVE";

/// The sentence a role Amazon RDS cannot assume is refused with. Entirely FIXED text: it carries
/// neither the role ARN the request named, nor the principal its trust policy is missing, nor
/// the feature the entry named.
const UNTRUSTED_ROLE: &str = "IAM role ARN value is invalid or does not include the \
                              required permissions for: AWS_ROLE_INTEGRATION";

/// The code and status the Query API answers a role integration it cannot perform with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";
const REFUSED_STATUS: u16 = 400;

/// The engine every cluster this suite creates itself runs, except the one the Amazon S3
/// migration creates, which is the single engine that operation publishes
/// (`st::S3_RESTORE_CLUSTER`).
const ENGINE: &str = "aurora-postgresql";

/// A `FeatureName` the Aurora PostgreSQL versions publish, and one the Aurora MySQL versions
/// do: `SupportedFeatureNames` as `DescribeDBEngineVersions` reports it. Each row's entry names
/// a feature its cluster's engine really publishes, so nothing here can be refused for the
/// feature instead of for the role.
const POSTGRESQL_FEATURE: &str = "s3Import";
const MYSQL_FEATURE: &str = "SageMaker";

/// The object a staged Amazon S3 backup is read from, and the bytes it carries — a backup is
/// binary and nothing here reads it, so the content only has to be non-empty.
const BACKUP_KEY: &str = "xtrabackup_info";
const BACKUP_BYTES: &[u8] = b"percona-xtrabackup-emulated-payload";

/// The `SourceEngineVersion` the staged backup was taken from, one of the series the migration
/// reads (`st::S3_RESTORE_CLUSTER`).
const SOURCE_ENGINE_VERSION: &str = "8.0";

/// The ingestion policy the Amazon RDS User Guide asks an Amazon S3 migration's ingestion role
/// to carry, so nothing a row below is refused for is that role's permissions.
fn ingestion_policy() -> String {
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["s3:ListBucket","s3:GetObject"],"Resource":"*"}]}"#
        .to_string()
}

/// One trust-policy row: the document the association's role carries, and whether it lets
/// Amazon RDS assume that role.
struct TrustRow {
    case: &'static str,
    /// The trust policy, as a client sends it to `CreateRole`.
    document: &'static str,
    /// Whether that document grants `rds.amazonaws.com` the `sts:AssumeRole` an association
    /// needs.
    assumable: bool,
}

/// The trust-policy forms. Source for the form a working document takes: the trust policy of
/// "Setting up IAM roles to access Amazon S3" (Amazon RDS User Guide), which grants
/// `sts:AssumeRole` to the service principal. The rest is the policy language's own evaluation —
/// an explicit `Deny` is final, a statement about another action is about something else, and an
/// action wildcard covers the actions it prefixes — so the rows span those as well, including the
/// principal of the same service's snapshot EXPORT, which is a different principal.
const TRUST_ROWS: &[TrustRow] = &[
    TrustRow {
        case: "the documented trust policy",
        document: r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"rds.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#,
        assumable: true,
    },
    TrustRow {
        case: "a statement naming several service principals, one of them Amazon RDS",
        document: r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":["ec2.amazonaws.com","rds.amazonaws.com"]},"Action":"sts:AssumeRole"}]}"#,
        assumable: true,
    },
    TrustRow {
        case: "a statement whose action wildcard covers the assume",
        document: r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"rds.amazonaws.com"},"Action":"sts:*"}]}"#,
        assumable: true,
    },
    TrustRow {
        case: "a role trusting the compute service only",
        document: r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#,
        assumable: false,
    },
    TrustRow {
        case: "a role trusting the snapshot-export principal only",
        document: r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"export.rds.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#,
        assumable: false,
    },
    TrustRow {
        case: "a role granting Amazon RDS another STS action only",
        document: r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"rds.amazonaws.com"},"Action":"sts:TagSession"}]}"#,
        assumable: false,
    },
    TrustRow {
        case: "a document that allows the assume and then explicitly denies it",
        document: r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"rds.amazonaws.com"},"Action":"sts:AssumeRole"},{"Effect":"Deny","Principal":{"Service":"rds.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#,
        assumable: false,
    },
];

/// WHICH call records the association, as the members it is asked for with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    /// `CreateDBCluster`'s inline `AssociatedRoles`.
    Create,
    /// `RestoreDBClusterFromSnapshot`'s list of the same shape.
    RestoreFromSnapshot,
    /// `RestoreDBClusterToPointInTime`'s.
    RestoreToPointInTime,
    /// `RestoreDBClusterFromS3`'s, which creates the one engine that migration publishes.
    RestoreFromS3,
    /// `AddRoleToDBCluster`, the call one entry of such a list is made by.
    AddRole,
}

impl Entry {
    /// The action this entry calls.
    fn action(self) -> &'static str {
        match self {
            Self::Create => "CreateDBCluster",
            Self::RestoreFromSnapshot => "RestoreDBClusterFromSnapshot",
            Self::RestoreToPointInTime => "RestoreDBClusterToPointInTime",
            Self::RestoreFromS3 => "RestoreDBClusterFromS3",
            Self::AddRole => "AddRoleToDBCluster",
        }
    }

    /// Whether this entry CREATES the cluster the association is recorded on, so a refusal of it
    /// must leave no cluster behind.
    fn creates_the_cluster(self) -> bool {
        self != Self::AddRole
    }

    /// The identifier fragment resources of this entry are named under.
    fn tag(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::RestoreFromSnapshot => "snap",
            Self::RestoreToPointInTime => "pitr",
            Self::RestoreFromS3 => "s3",
            Self::AddRole => "addrole",
        }
    }

    /// The `FeatureName` the entry's association names: one the engine of the cluster that entry
    /// records on really publishes.
    fn feature(self) -> &'static str {
        match self {
            Self::RestoreFromS3 => MYSQL_FEATURE,
            _ => POSTGRESQL_FEATURE,
        }
    }
}

/// Every entry, in the order this suite drives them.
const ENTRIES: &[Entry] = &[
    Entry::Create,
    Entry::RestoreFromSnapshot,
    Entry::RestoreToPointInTime,
    Entry::RestoreFromS3,
    Entry::AddRole,
];

/// The source estate the rows are run against: the cluster a point-in-time restore reads and an
/// association is added to, the snapshot a restore reads, and the bucket the Amazon S3 migration
/// reads its backup from.
struct Source {
    cluster: &'static str,
    snapshot: &'static str,
    bucket: &'static str,
}

const SOURCE: Source = Source {
    cluster: "emu-crt-src",
    snapshot: "emu-crt-snap",
    bucket: "emu-crt-backups",
};

/// Create the source cluster and wait until it reports `available` — the state a snapshot is
/// taken in, a point-in-time restore is made from, and an association is added to.
///
/// The CONDITION is polled for, never a span: the transition is owed on this service's own
/// clock, and the loop this test target shares has a deadline generous beside it.
async fn available_source_cluster(router: &MultiServiceRouter) {
    expect_ok(
        "the source cluster",
        call(
            router,
            "CreateDBCluster",
            &params![
                "DBClusterIdentifier" => SOURCE.cluster,
                "Engine" => ENGINE,
                "MasterUsername" => MASTER_USER,
                "MasterUserPassword" => MASTER_PASSWORD,
            ],
        )
        .await,
    );
    let read = [("DBClusterIdentifier", SOURCE.cluster)];
    poll_until(
        "the source cluster",
        "the source cluster",
        || call(router, "DescribeDBClusters", &read),
        |status, body| status == 200 && text(body, "Status") == "available",
    )
    .await;
}

/// Take the source cluster's snapshot and wait until it reports `available` — the state a
/// restore reads it in. Polled for the same reason as above.
async fn available_source_snapshot(router: &MultiServiceRouter) {
    expect_ok(
        "the source snapshot",
        call(
            router,
            "CreateDBClusterSnapshot",
            &params![
                "DBClusterIdentifier" => SOURCE.cluster,
                "DBClusterSnapshotIdentifier" => SOURCE.snapshot,
            ],
        )
        .await,
    );
    let read = [("DBClusterSnapshotIdentifier", SOURCE.snapshot)];
    poll_until(
        "the source snapshot",
        "the source snapshot",
        || call(router, "DescribeDBClusterSnapshots", &read),
        |status, body| status == 200 && text(body, "Status") == "available",
    )
    .await;
}

/// The parameters one entry's call carries for the association of `role_arn` on the cluster
/// `target`.
fn request(entry: Entry, target: &str, role_arn: &str) -> Vec<(&'static str, String)> {
    let mut members: Vec<(&'static str, String)> = match entry {
        Entry::Create => params![
            "DBClusterIdentifier" => target,
            "Engine" => ENGINE,
            "MasterUsername" => MASTER_USER,
            "MasterUserPassword" => MASTER_PASSWORD,
        ]
        .to_vec(),
        Entry::RestoreFromSnapshot => params![
            "DBClusterIdentifier" => target,
            "SnapshotIdentifier" => SOURCE.snapshot,
            "Engine" => ENGINE,
        ]
        .to_vec(),
        Entry::RestoreToPointInTime => params![
            "DBClusterIdentifier" => target,
            "SourceDBClusterIdentifier" => SOURCE.cluster,
            "UseLatestRestorableTime" => true,
        ]
        .to_vec(),
        Entry::RestoreFromS3 => params![
            "DBClusterIdentifier" => target,
            "Engine" => st::S3_RESTORE_CLUSTER.engine,
            "MasterUsername" => MASTER_USER,
            "MasterUserPassword" => MASTER_PASSWORD,
            "SourceEngine" => st::S3_RESTORE_CLUSTER.source_engine,
            "SourceEngineVersion" => SOURCE_ENGINE_VERSION,
            "S3BucketName" => SOURCE.bucket,
            "S3IngestionRoleArn" => ingestion_role_arn(target),
        ]
        .to_vec(),
        Entry::AddRole => params![
            "DBClusterIdentifier" => SOURCE.cluster,
            "RoleArn" => role_arn,
            "FeatureName" => entry.feature(),
        ]
        .to_vec(),
    };
    if entry != Entry::AddRole {
        members.push((
            "AssociatedRoles.DBClusterAssociatedRole.1.RoleArn",
            role_arn.to_string(),
        ));
        members.push((
            "AssociatedRoles.DBClusterAssociatedRole.1.FeatureName",
            entry.feature().to_string(),
        ));
    }
    members
}

/// The ARN of the ingestion role an Amazon S3 migration of `target` reads its backup as: a role
/// of this account, under a name of the target's own.
fn ingestion_role_arn(target: &str) -> String {
    format!("arn:aws:iam::000000000000:role/{target}-ingest")
}

/// The `(RoleArn, FeatureName, Status)` triples the cluster `identifier` reports now.
async fn reported_roles(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> Vec<(String, String, String)> {
    let body = expect_ok(
        case,
        call(
            router,
            "DescribeDBClusters",
            &[("DBClusterIdentifier", identifier)],
        )
        .await,
    );
    associated_roles(&body)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_call_that_records_a_cluster_role_holds_the_role_to_what_amazon_rds_may_assume() {
    let (router, _engine) = emulator();
    available_source_cluster(&router).await;
    available_source_snapshot(&router).await;
    // The backup the Amazon S3 migration reads, staged in this emulator's own Amazon S3 so the
    // migration resolves a source location that really holds one.
    create_bucket(&router, SOURCE.bucket, REGION).await;
    put_object(&router, SOURCE.bucket, BACKUP_KEY, BACKUP_BYTES.to_vec()).await;

    for (index, row) in TRUST_ROWS.iter().enumerate() {
        for entry in ENTRIES {
            let case = format!("{} ({})", row.case, entry.action());
            // One role per case: a DB cluster takes one association per ROLE, so every row
            // needs a role of its own.
            let name = format!("emu-crt-{}-{index}", entry.tag());
            let role_arn = role_with_trust_document(&router, &name, row.document, None).await;
            let target = format!("emu-crt-{}-{index}", entry.tag());
            if *entry == Entry::RestoreFromS3 {
                // The migration reads its backup AS its ingestion role, which is a role of its
                // own and always one Amazon RDS may assume: what each row varies is the
                // ASSOCIATED role's trust.
                role(
                    &router,
                    &format!("{target}-ingest"),
                    RDS_PRINCIPAL,
                    Some(ingestion_policy()),
                )
                .await;
            }
            let answered = call(&router, entry.action(), &request(*entry, &target, &role_arn)).await;

            if !row.assumable {
                let body = expect_error(&case, answered, REFUSED_STATUS, INVALID_PARAMETER_VALUE);
                let message = text(&body, "Message");
                assert_eq!(
                    message, UNTRUSTED_ROLE,
                    "case {case:?}: expected the fixed sentence {UNTRUSTED_ROLE:?}, got \
                     {message:?}"
                );
                if entry.creates_the_cluster() {
                    // The cluster is never created, so the identifier the refused call named
                    // resolves to nothing.
                    let (status, body) = call(
                        &router,
                        "DescribeDBClusters",
                        &[("DBClusterIdentifier", target.as_str())],
                    )
                    .await;
                    assert_eq!(
                        status, 404,
                        "case {case:?}: a refused call leaves no cluster behind, got {status} \
                         with {body}"
                    );
                } else {
                    // And an association the cluster already holds is untouched: the role this
                    // case named is not among them.
                    let held = reported_roles(&router, &case, SOURCE.cluster).await;
                    assert!(
                        !held.iter().any(|(arn, _, _)| arn == &role_arn),
                        "case {case:?}: a refused association records nothing, got {held:?}"
                    );
                }
                continue;
            }

            expect_ok(&case, answered);
            // The accepted association is REPORTED on the cluster that holds it, read back
            // through the describe: in place from the call onwards, which is the `ACTIVE` status
            // an association that holds carries.
            let holder = match entry.creates_the_cluster() {
                true => target.as_str(),
                false => SOURCE.cluster,
            };
            let held = reported_roles(&router, &case, holder).await;
            let wanted = (
                role_arn.clone(),
                entry.feature().to_string(),
                ACTIVE.to_string(),
            );
            assert!(
                held.contains(&wanted),
                "case {case:?}: expected the association {wanted:?} on {holder}, got {held:?}"
            );

            if *entry == Entry::AddRole {
                // The source cluster starts the next row as it started this one, so the rows
                // stay independent of the published per-cluster association quota.
                expect_ok(
                    &case,
                    call(
                        &router,
                        "RemoveRoleFromDBCluster",
                        &params![
                            "DBClusterIdentifier" => SOURCE.cluster,
                            "RoleArn" => role_arn,
                            "FeatureName" => entry.feature(),
                        ],
                    )
                    .await,
                );
            }
        }
    }
}
