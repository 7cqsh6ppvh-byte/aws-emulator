// SPDX-License-Identifier: CC0-1.0

//! WHICH half of a role association decides a request that carries two unusable values: the
//! ROLE, before the `FeatureName`.
//!
//! The rule this suite pins: **a `RoleArn` that names no role this account's IAM holds, or one
//! whose trust policy does not let `rds.amazonaws.com` assume it, is refused
//! `InvalidParameterValue` with the one fixed sentence Amazon RDS words a role integration it
//! cannot perform in — whatever `FeatureName` the request carries, and before the feature name
//! is held to what the resource's engine version publishes.** The feature-name sentence keeps
//! the case it describes: a feature the engine does not publish, named with a role the service
//! really can take on.
//!
//! WHY that order: the role sentence is the one AWS answers while a freshly created role is not
//! yet resolvable, so it is the answer a caller polls out before the verdict on the rest of its
//! request is readable at all — a client that follows that documented pattern reads the
//! feature-name verdict only once the role resolves, which is exactly what it gets here.
//!
//! The rows span what the rule generalises over: the ENGINE the feature name is rejected for
//! (two Aurora engines and two RDS engines, each published under a different description), the
//! FORM of the rejected value (a feature name another engine publishes, a string that is no
//! feature of any engine, and a published name in the wrong case), the RESOURCE the
//! association addressed (a DB instance and a DB cluster) and the state of the ROLE beside it
//! (absent from IAM, held but trusting another service, and one the service may assume). The
//! controls are the rows whose role the service CAN take on: the feature name then decides, and
//! a published one records the association the resource reports back.
//!
//! IAM is mounted beside this service on ONE engine, exactly as the assembled router mounts
//! them, so the role each row names is one that service really holds (or really does not), and
//! every sentence is spelled out here rather than taken from the code under test.

use service_com_amazonaws_rds_amazonrdsv19::state as st;

use crate::db_instances::{call, expect_error, expect_ok, text};
use crate::rds_s3_integration::{
    associated_roles, available_cluster, available_instance, emulator, role,
};

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// The sentence a role Amazon RDS cannot take on is refused with: entirely fixed text, naming
/// neither the role nor the feature.
const UNUSABLE_ROLE: &str = "IAM role ARN value is invalid or does not include the required \
                             permissions for: AWS_ROLE_INTEGRATION";

/// A service principal that is not the one Amazon RDS acts under, for the rows whose role IAM
/// holds and this service still cannot assume.
const OTHER_PRINCIPAL: &str = "ec2.amazonaws.com";

/// The `Status` an association in place reports.
const ACTIVE: &str = "ACTIVE";

/// What state the row's `RoleArn` is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// An ARN of the modelled form that IAM holds no role under.
    Absent,
    /// A role IAM holds whose trust policy names another service's principal.
    Mistrusted,
    /// A role IAM holds that `rds.amazonaws.com` may assume.
    Usable,
}

/// Which resource the association addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Instance,
    Cluster,
}

impl Kind {
    /// The action one association on this resource is recorded by.
    fn action(self) -> &'static str {
        match self {
            Self::Instance => "AddRoleToDBInstance",
            Self::Cluster => "AddRoleToDBCluster",
        }
    }

    /// The member that names the resource, in the association and in the read-back.
    fn member(self) -> &'static str {
        match self {
            Self::Instance => "DBInstanceIdentifier",
            Self::Cluster => "DBClusterIdentifier",
        }
    }

    /// The call that reports what the resource holds.
    fn describe(self) -> &'static str {
        match self {
            Self::Instance => "DescribeDBInstances",
            Self::Cluster => "DescribeDBClusters",
        }
    }
}

/// One row: the resource and engine the association addresses, the `FeatureName` it names, the
/// state of its role, and the sentence (if any) the call is refused with.
struct Row {
    case: &'static str,
    slug: &'static str,
    kind: Kind,
    engine: &'static str,
    feature: &'static str,
    role: Role,
    /// The `DBEngineDescription` the engine catalogue publishes for `engine`, which is the name
    /// the feature-name sentence calls the engine by — spelled out here rather than read from
    /// the code under test. Source: `DBEngineVersion$DBEngineDescription` as
    /// `DescribeDBEngineVersions` reports it for that `Engine`.
    description: &'static str,
    /// Whether the engine version publishes `feature` in its `SupportedFeatureNames`, which is
    /// what decides WHICH sentence the row expects.
    published: bool,
}

/// The table. Every `FeatureName` here is one the engine of its row really publishes or really
/// does not; the lists are `DBEngineVersion$SupportedFeatureNames` as `DescribeDBEngineVersions`
/// reports them — Aurora MySQL publishes the three Aurora machine-learning features and no S3
/// one, Aurora PostgreSQL publishes those plus `Lambda`, `s3Export` and `s3Import`, RDS for
/// PostgreSQL publishes the three PostgreSQL ones, and RDS for MySQL publishes none at all.
const ROWS: &[Row] = &[
    Row {
        case: "an S3 feature name on an Aurora MySQL cluster, for a role IAM does not hold",
        slug: "amy-import-absent",
        kind: Kind::Cluster,
        engine: "aurora-mysql",
        feature: "s3Import",
        role: Role::Absent,
        description: "Aurora MySQL",
        published: false,
    },
    Row {
        case: "the other S3 feature name on an Aurora MySQL cluster, for a mistrusted role",
        slug: "amy-export-mistrusted",
        kind: Kind::Cluster,
        engine: "aurora-mysql",
        feature: "s3Export",
        role: Role::Mistrusted,
        description: "Aurora MySQL",
        published: false,
    },
    Row {
        case: "a string that is no feature of any engine, on an Aurora PostgreSQL cluster",
        slug: "apg-nonsense-absent",
        kind: Kind::Cluster,
        engine: "aurora-postgresql",
        feature: "NotARealFeatureXYZ",
        role: Role::Absent,
        description: "Aurora (PostgreSQL)",
        published: false,
    },
    Row {
        case: "a published feature name in the wrong case, on an Aurora PostgreSQL cluster",
        slug: "apg-case-usable",
        kind: Kind::Cluster,
        engine: "aurora-postgresql",
        feature: "s3import",
        role: Role::Usable,
        description: "Aurora (PostgreSQL)",
        published: false,
    },
    Row {
        case: "another engine family's feature name on an RDS for PostgreSQL instance",
        slug: "pg-integration-absent",
        kind: Kind::Instance,
        engine: "postgres",
        feature: "S3_INTEGRATION",
        role: Role::Absent,
        description: "PostgreSQL",
        published: false,
    },
    Row {
        case: "an S3 feature name on an RDS for MySQL instance, which publishes none",
        slug: "my-import-mistrusted",
        kind: Kind::Instance,
        engine: "mysql",
        feature: "s3Import",
        role: Role::Mistrusted,
        description: "MySQL Community Edition",
        published: false,
    },
    Row {
        case: "a feature the Aurora MySQL cluster publishes, for a role IAM does not hold",
        slug: "amy-bedrock-absent",
        kind: Kind::Cluster,
        engine: "aurora-mysql",
        feature: "Bedrock",
        role: Role::Absent,
        description: "Aurora MySQL",
        published: true,
    },
    Row {
        case: "a feature the PostgreSQL instance publishes, for a mistrusted role",
        slug: "pg-import-mistrusted",
        kind: Kind::Instance,
        engine: "postgres",
        feature: "s3Import",
        role: Role::Mistrusted,
        description: "PostgreSQL",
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

/// Every row: the sentence the call is refused with, and what the resource reports afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unusable_role_decides_before_the_feature_name() {
    for row in ROWS {
        let (router, _engine) = emulator();
        let identifier = format!("emu-feat-{}", row.slug);
        match row.kind {
            Kind::Instance => available_instance(&router, &identifier, row.engine).await,
            Kind::Cluster => available_cluster(&router, &identifier, row.engine).await,
        }
        let role_arn = match row.role {
            // An ARN of the modelled form naming a role IAM holds nothing under.
            Role::Absent => format!("arn:aws:iam::000000000000:role/{identifier}-nowhere"),
            Role::Mistrusted => {
                role(&router, &format!("{identifier}-role"), OTHER_PRINCIPAL, None).await
            }
            Role::Usable => {
                role(
                    &router,
                    &format!("{identifier}-role"),
                    st::RDS_SERVICE_PRINCIPAL,
                    None,
                )
                .await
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

        // A role this service cannot take on decides the request whatever feature it names; a
        // role it can leaves the feature name to decide.
        let expected = match (row.role, row.published) {
            (Role::Absent | Role::Mistrusted, _) => Some(UNUSABLE_ROLE.to_string()),
            (Role::Usable, false) => Some(feature_refusal(row.description, row.feature)),
            (Role::Usable, true) => None,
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
