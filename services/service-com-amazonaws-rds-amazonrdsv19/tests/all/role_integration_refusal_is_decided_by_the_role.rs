// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal an IAM role association answers when the role and the `FeatureName` are both
//! unusable — and what each of the two sentences therefore means to a client.
//!
//! The rule under test: **`AddRoleToDBCluster` and `AddRoleToDBInstance` decide the ROLE before
//! the `FeatureName`. A `RoleArn` that names no role Amazon RDS can assume — one this account's
//! IAM does not hold, or one whose trust policy grants `sts:AssumeRole` to a principal other
//! than the one this service acts under, INCLUDING another Amazon RDS-family principal — is
//! refused HTTP 400 `InvalidParameterValue` with the one fixed role-integration sentence,
//! whatever feature name the request carries, and records no association. The sentence naming
//! the feature name and the engine is reached only once the role is one the service can take
//! on.**
//!
//! WHY: the role sentence is the one Amazon RDS answers while a role a caller has just created
//! is not yet resolvable, so a client polls it out and reads the verdict on the rest of its
//! request after it — which makes the role the half that decides a request carrying both
//! defects. A request refused for its feature name has told the client the role was fine.
//!
//! The rows span what the rule generalises over: WHAT is wrong with the role (IAM holds no such
//! role; IAM holds it and its trust policy names the snapshot-export principal
//! `export.rds.amazonaws.com`, which is an Amazon RDS principal but not the one an association
//! acts under; IAM holds it and its trust policy names an unrelated service; the role is one
//! this service may assume), the FEATURE NAME beside it (an S3 feature the engine publishes,
//! an S3 feature it does not, a machine-learning feature it does, a string that is no feature
//! of any engine, and a name published for another engine family), the ENGINE (both Aurora
//! engines, each published under its own description, and an RDS engine), and the RESOURCE the
//! association addresses (a DB cluster and a DB instance). The controls are the rows whose role
//! the service may assume and whose feature name the engine publishes: those record the
//! association the resource reports back.
//!
//! IAM is mounted beside this service on ONE engine, exactly as the assembled router mounts
//! them, so every role named here is one that service really holds (or really does not) and the
//! trust policy read is the one it stored. Every sentence is spelled out in this file rather
//! than taken from the code under test.

use crate::db_instances::{call, expect_error, expect_ok, text};
use crate::lifecycle_poll_loops::poll_until;
use crate::rds_s3_integration::{associated_roles, emulator, role};

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The master user every resource below is created with — test credentials, and the only place
/// in this suite they appear.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-77";

/// The instance class the orderable-options report offers for the RDS rows.
const INSTANCE_CLASS: &str = "db.t3.micro";

/// The sentence a role Amazon RDS cannot take on is refused with: entirely fixed text, naming
/// neither the role, nor the principal its trust policy is missing, nor the feature.
const UNUSABLE_ROLE: &str = "IAM role ARN value is invalid or does not include the required \
                             permissions for: AWS_ROLE_INTEGRATION";

/// The principal an association's role must trust for Amazon RDS to act under it.
const RDS_PRINCIPAL: &str = "rds.amazonaws.com";

/// The principal a SNAPSHOT EXPORT's role trusts ("Exporting DB snapshot data to Amazon S3",
/// Amazon RDS User Guide): an Amazon RDS principal, and not the one an association acts under,
/// so a role that trusts only this one is a role no association can be recorded for.
const EXPORT_PRINCIPAL: &str = "export.rds.amazonaws.com";

/// A principal of an unrelated service, the third form of a role this service cannot assume.
const OTHER_PRINCIPAL: &str = "ec2.amazonaws.com";

/// The `Status` an association in place reports.
const ACTIVE: &str = "ACTIVE";

/// What state the row's `RoleArn` is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// An ARN of the modelled form that IAM holds no role under.
    Absent,
    /// A role IAM holds whose trust policy names the snapshot-export principal.
    TrustsExport,
    /// A role IAM holds whose trust policy names an unrelated service.
    TrustsAnotherService,
    /// A role IAM holds that `rds.amazonaws.com` may assume.
    Usable,
}

impl Role {
    /// Whether Amazon RDS can take this role on, which is what decides whether the feature name
    /// is reached at all.
    fn is_usable(self) -> bool {
        self == Self::Usable
    }
}

/// Which resource the association addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Cluster,
    Instance,
}

impl Kind {
    /// The action one association on this resource is recorded by.
    fn action(self) -> &'static str {
        match self {
            Self::Cluster => "AddRoleToDBCluster",
            Self::Instance => "AddRoleToDBInstance",
        }
    }

    /// The member that names the resource, in the association and in the read-back.
    fn member(self) -> &'static str {
        match self {
            Self::Cluster => "DBClusterIdentifier",
            Self::Instance => "DBInstanceIdentifier",
        }
    }

    /// The call that reports what the resource holds.
    fn describe(self) -> &'static str {
        match self {
            Self::Cluster => "DescribeDBClusters",
            Self::Instance => "DescribeDBInstances",
        }
    }

    /// The member that reports the resource's own status in that report.
    fn status_member(self) -> &'static str {
        match self {
            Self::Cluster => "Status",
            Self::Instance => "DBInstanceStatus",
        }
    }
}

/// One row: the resource and engine the association addresses, the `FeatureName` it names, the
/// state of its role, and what the engine publishes.
struct Row {
    case: &'static str,
    slug: &'static str,
    kind: Kind,
    engine: &'static str,
    feature: &'static str,
    role: Role,
    /// The `DBEngineDescription` the engine catalogue publishes for `engine`, which is the name
    /// the feature-name sentence calls the engine by. Source:
    /// `DBEngineVersion$DBEngineDescription` as `DescribeDBEngineVersions` reports it for that
    /// `Engine`.
    description: &'static str,
    /// Whether the engine version publishes `feature` in its `SupportedFeatureNames` — the list
    /// `DescribeDBEngineVersions` publishes, which is where a client reads it: the Aurora MySQL
    /// versions publish the Aurora machine-learning features and NO S3 feature, the Aurora
    /// PostgreSQL versions those plus the `aws_s3` import and export, RDS for PostgreSQL the
    /// PostgreSQL ones, and `S3_INTEGRATION` is published by the Oracle and SQL Server engines
    /// alone.
    published: bool,
}

const ROWS: &[Row] = &[
    Row {
        // The class this suite was written for: a real Amazon RDS feature name that no Aurora
        // MySQL version publishes, named with the role an EXPORT trusts — a role this service
        // cannot act under, so the role decides.
        case: "the S3 export feature on an Aurora MySQL cluster, for an export-trusting role",
        slug: "amy-export-exportrole",
        kind: Kind::Cluster,
        engine: "aurora-mysql",
        feature: "s3Export",
        role: Role::TrustsExport,
        description: "Aurora MySQL",
        published: false,
    },
    Row {
        // The same request with a role the service MAY assume: the feature name then decides,
        // and the sentence names the value and the engine.
        case: "the S3 export feature on an Aurora MySQL cluster, for a role it may assume",
        slug: "amy-export-usable",
        kind: Kind::Cluster,
        engine: "aurora-mysql",
        feature: "s3Export",
        role: Role::Usable,
        description: "Aurora MySQL",
        published: false,
    },
    Row {
        case: "the S3 import feature on an Aurora MySQL cluster, for an export-trusting role",
        slug: "amy-import-exportrole",
        kind: Kind::Cluster,
        engine: "aurora-mysql",
        feature: "s3Import",
        role: Role::TrustsExport,
        description: "Aurora MySQL",
        published: false,
    },
    Row {
        case: "the S3 import feature on an Aurora MySQL cluster, for a role it may assume",
        slug: "amy-import-usable",
        kind: Kind::Cluster,
        engine: "aurora-mysql",
        feature: "s3Import",
        role: Role::Usable,
        description: "Aurora MySQL",
        published: false,
    },
    Row {
        case: "a string that is no feature of any engine, on an Aurora PostgreSQL cluster",
        slug: "apg-nonsense-usable",
        kind: Kind::Cluster,
        engine: "aurora-postgresql",
        feature: "NotARealFeatureXYZ",
        role: Role::Usable,
        description: "Aurora (PostgreSQL)",
        published: false,
    },
    Row {
        case: "the same string, for a role IAM holds nothing under",
        slug: "apg-nonsense-absent",
        kind: Kind::Cluster,
        engine: "aurora-postgresql",
        feature: "NotARealFeatureXYZ",
        role: Role::Absent,
        description: "Aurora (PostgreSQL)",
        published: false,
    },
    Row {
        case: "a feature the Aurora MySQL cluster publishes, for an export-trusting role",
        slug: "amy-sagemaker-exportrole",
        kind: Kind::Cluster,
        engine: "aurora-mysql",
        feature: "SageMaker",
        role: Role::TrustsExport,
        description: "Aurora MySQL",
        published: true,
    },
    Row {
        case: "a feature the Aurora MySQL cluster publishes, for a role it may assume",
        slug: "amy-sagemaker-usable",
        kind: Kind::Cluster,
        engine: "aurora-mysql",
        feature: "SageMaker",
        role: Role::Usable,
        description: "Aurora MySQL",
        published: true,
    },
    Row {
        case: "the S3 import feature on an Aurora PostgreSQL cluster, which publishes it",
        slug: "apg-import-usable",
        kind: Kind::Cluster,
        engine: "aurora-postgresql",
        feature: "s3Import",
        role: Role::Usable,
        description: "Aurora (PostgreSQL)",
        published: true,
    },
    Row {
        case: "another engine family's feature name on an RDS for PostgreSQL instance, for an \
               export-trusting role",
        slug: "pg-integration-exportrole",
        kind: Kind::Instance,
        engine: "postgres",
        feature: "S3_INTEGRATION",
        role: Role::TrustsExport,
        description: "PostgreSQL",
        published: false,
    },
    Row {
        case: "the same feature name on that instance, for a role trusting another service",
        slug: "pg-integration-other",
        kind: Kind::Instance,
        engine: "postgres",
        feature: "S3_INTEGRATION",
        role: Role::TrustsAnotherService,
        description: "PostgreSQL",
        published: false,
    },
    Row {
        case: "the same feature name on that instance, for a role it may assume",
        slug: "pg-integration-usable",
        kind: Kind::Instance,
        engine: "postgres",
        feature: "S3_INTEGRATION",
        role: Role::Usable,
        description: "PostgreSQL",
        published: false,
    },
    Row {
        case: "a feature the PostgreSQL instance publishes, for a role it may assume",
        slug: "pg-export-usable",
        kind: Kind::Instance,
        engine: "postgres",
        feature: "s3Export",
        role: Role::Usable,
        description: "PostgreSQL",
        published: true,
    },
];

/// The sentence a `FeatureName` the engine does not publish is refused with: the value the
/// request carried, then the engine, last, after "for the engine".
fn feature_refusal(description: &str, feature: &str) -> String {
    format!("The feature name {feature} is not valid for the engine {description}.")
}

/// Create the row's resource and answer once it reports `available`, which is the state an
/// association is recorded in.
///
/// The CONDITION is polled for, never a span: the transition is owed on this service's own
/// clock, and the loop this test target shares has a deadline generous beside it.
async fn available_resource(
    router: &smithy_server_runtime::MultiServiceRouter,
    row: &Row,
    identifier: &str,
) {
    let request: Vec<(&str, String)> = match row.kind {
        Kind::Cluster => params![
            "DBClusterIdentifier" => identifier,
            "Engine" => row.engine,
            "MasterUsername" => MASTER_USER,
            "MasterUserPassword" => MASTER_PASSWORD,
        ]
        .to_vec(),
        Kind::Instance => params![
            "DBInstanceIdentifier" => identifier,
            "Engine" => row.engine,
            "DBInstanceClass" => INSTANCE_CLASS,
            "AllocatedStorage" => 20,
            "MasterUsername" => MASTER_USER,
            "MasterUserPassword" => MASTER_PASSWORD,
        ]
        .to_vec(),
    };
    let create = match row.kind {
        Kind::Cluster => "CreateDBCluster",
        Kind::Instance => "CreateDBInstance",
    };
    expect_ok(row.case, call(router, create, &request).await);
    let read = params![row.kind.member() => identifier].to_vec();
    let status_member = row.kind.status_member();
    poll_until(
        row.case,
        "the resource",
        || call(router, row.kind.describe(), &read),
        |status, body| status == 200 && text(body, status_member) == "available",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unassumable_role_decides_the_refusal_whatever_feature_it_names() {
    for row in ROWS {
        let (router, _engine) = emulator();
        let identifier = format!("emu-roleint-{}", row.slug);
        available_resource(&router, row, &identifier).await;
        let role_arn = match row.role {
            // An ARN of the modelled form naming a role IAM holds nothing under.
            Role::Absent => format!("arn:aws:iam::000000000000:role/{identifier}-nowhere"),
            Role::TrustsExport => {
                role(&router, &format!("{identifier}-role"), EXPORT_PRINCIPAL, None).await
            }
            Role::TrustsAnotherService => {
                role(&router, &format!("{identifier}-role"), OTHER_PRINCIPAL, None).await
            }
            Role::Usable => {
                role(&router, &format!("{identifier}-role"), RDS_PRINCIPAL, None).await
            }
        };

        let answered = call(
            &router,
            row.kind.action(),
            &params![
                row.kind.member() => identifier,
                "RoleArn" => role_arn,
                "FeatureName" => row.feature,
            ],
        )
        .await;

        // The ROLE decides wherever this service cannot take it on, whatever the feature name
        // is; a role it can take on leaves the feature name to decide.
        let expected = match (row.role.is_usable(), row.published) {
            (false, _) => Some(UNUSABLE_ROLE.to_string()),
            (true, false) => Some(feature_refusal(row.description, row.feature)),
            (true, true) => None,
        };
        match &expected {
            Some(sentence) => {
                let body = expect_error(row.case, answered, 400, "InvalidParameterValue");
                let message = text(&body, "Message");
                assert_eq!(
                    &message, sentence,
                    "case {:?}: expected the sentence {sentence:?}, got {message:?}",
                    row.case
                );
            }
            None => {
                expect_ok(row.case, answered);
            }
        }

        // Read back through the resource's own report: the accepted row's association is in
        // place with the terminal status an association that holds carries, and every refused
        // row recorded nothing at all.
        let described = expect_ok(
            row.case,
            call(
                &router,
                row.kind.describe(),
                &params![row.kind.member() => identifier],
            )
            .await,
        );
        let reported = associated_roles(&described);
        let wanted: Vec<(String, String, String)> = match expected {
            None => vec![(
                role_arn.clone(),
                row.feature.to_string(),
                ACTIVE.to_string(),
            )],
            Some(_) => Vec::new(),
        };
        assert_eq!(
            reported, wanted,
            "case {:?}: expected the associations {wanted:?}, got {reported:?}",
            row.case
        );
    }
}
