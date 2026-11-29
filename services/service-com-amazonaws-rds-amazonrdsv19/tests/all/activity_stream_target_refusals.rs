// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the two refusals the activity-stream calls answer a request they will
//! not serve with: the KEY rule `StartActivityStream` holds a request to before it resolves
//! anything, and how both calls NAME a DB cluster or DB instance their `ResourceArn` resolved
//! to nothing.
//!
//! The rules under test:
//!
//! 1. A database activity stream is encrypted under a CUSTOMER MANAGED KMS key — the Amazon
//!    Web Services managed key Amazon RDS encrypts a resource under when its request names no
//!    key (the account's default RDS key, the one its `aws/rds` alias points at) is not one a
//!    stream may use. So a `StartActivityStream` whose `KmsKeyId` names that key is refused
//!    with HTTP 400 `InvalidParameterCombination` and the fixed sentence "Activity Streams
//!    cannot use Default RDS KMS key.", whichever of the four spellings `KmsKeyId` admits
//!    named it ("the key ARN, key ID, alias ARN, or alias name for the KMS key",
//!    `smithy_query(query="operation", operation="StartActivityStream")`). The rule is about
//!    the VALUE the request carried rather than about the resource it names, so it is answered
//!    BEFORE the `ResourceArn` target is resolved: a request that names both that key and a
//!    resource this account does not hold is told about its key, not about its target.
//!
//! 2. A `ResourceArn` that resolves to no DB cluster or DB instance of this account in the
//!    request's Region is the matching not-found fault (HTTP 404), and the fault names the
//!    resource by its own IDENTIFIER — the ARN's resource-name segment — in the
//!    `DBCluster not found: <identifier>` / `DBInstance not found: <identifier>` form this
//!    front door words those two faults in everywhere else it raises them. The Region, the
//!    account and the ARN the request addressed the resource by are not part of that sentence.
//!
//! The tables span what the rules generalise over: for the key rule, each of the four
//! spellings that name the one key, crossed with both resource kinds a stream belongs to,
//! targets that resolve and targets that do not, and both modes a stream can be asked for;
//! for the naming rule, both resource kinds, both calls, and identifier forms that differ in
//! length and in the characters they carry — including one that exists here and is addressed
//! under ANOTHER account's ARN, where the account the caller wrote is the part that must not
//! appear in the answer.
//!
//! Every call goes over the wire through the harness in `db_instances.rs`, the default key is
//! read from the emulated KMS mounted beside this service rather than assumed, and every wait
//! is the poll loop a client writes (`lifecycle_poll_loops::poll_until`) rather than a sleep.
//!
//! The sibling suites: `activity_stream_delivery` drives the starts and stops that are SERVED,
//! and `activity_stream_resource_arn_region` the Region rule a `ResourceArn` is held to.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_error, expect_ok, text, REGION};
use crate::lifecycle_poll_loops::poll_until;
use crate::rds_s3_integration::{emulator as emulator_with_kms, kms};

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// Another account's id, for an ARN that names a resource of this Region under an owner that
/// is not this one.
const OTHER_ACCOUNT: &str = "123456789012";

/// The alias AWS publishes for the Amazon Web Services managed key that encrypts Amazon RDS
/// resources for an account (`aws/rds`, the alias the KMS console and the RDS User Guide's
/// "Encrypting Amazon RDS resources" name that key by). Written out here rather than taken
/// from the code under test; the key behind it is read from KMS.
const RDS_DEFAULT_KEY_ALIAS: &str = "alias/aws/rds";

/// The sentence a start that names the account's default RDS key is refused with. It has no
/// variable part — it names neither the key nor the resource — so the whole sentence,
/// including the trailing period, is the requirement.
const DEFAULT_KEY_REFUSAL: &str = "Activity Streams cannot use Default RDS KMS key.";

// The members of `ActivityStreamMode` (`smithy_query(query="shape",
// shape="ActivityStreamMode")`: async | sync), which a start has to name one of.
/// The database session handles an activity stream event asynchronously.
const ASYNC: &str = "async";
/// And synchronously.
const SYNC: &str = "sync";

/// The `available` member of `DBCluster$Status` and of `DBInstance$DBInstanceStatus`: the
/// state a modification of either resource can be taken in, which a created resource reaches
/// on this service's clock.
const AVAILABLE: &str = "available";

/// The `starting` member of `ActivityStreamStatus`: the status an accepted start reports until
/// the clock makes it due.
const STARTING: &str = "starting";

/// A DB cluster this account holds in the request's Region.
const PRESENT_CLUSTER: &str = "emu-das-refusal-cluster";

/// A DB instance this account holds in the request's Region.
const PRESENT_INSTANCE: &str = "emu-das-refusal-instance";

/// The Aurora engine the cluster rows run: a cluster-level database activity stream belongs to
/// an Aurora cluster.
const CLUSTER_ENGINE: &str = "aurora-postgresql";

/// The engine and class the instance rows run: Amazon RDS serves instance-level streams for
/// the Oracle and Microsoft SQL Server families.
const INSTANCE_ENGINE: &str = "oracle-se2";
const INSTANCE_CLASS: &str = "db.m5.large";

/// Which resource kind a row addresses: a stream belongs either to a DB cluster or to a DB
/// instance, and each has its own ARN form, its own not-found fault and its own wording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Cluster,
    Instance,
}

impl Kind {
    /// The `arn:<partition>:rds:<region>:<account>:<type>:<identifier>` form Amazon RDS gives
    /// this resource kind ("Constructing an ARN for Amazon RDS": `cluster` for a DB cluster,
    /// `db` for a DB instance).
    fn arn(self, account: &str, identifier: &str) -> String {
        let resource_type = match self {
            Self::Cluster => "cluster",
            Self::Instance => "db",
        };
        format!("arn:aws:rds:{REGION}:{account}:{resource_type}:{identifier}")
    }

    /// The wire `<Code>` of the not-found fault this kind raises
    /// (`smithy_query(query="operation", operation="StartActivityStream")`:
    /// `DBClusterNotFoundFault` and `DBInstanceNotFoundFault`, each 404, the instance's under
    /// the `awsQueryError` code Amazon RDS publishes for it).
    fn not_found_code(self) -> &'static str {
        match self {
            Self::Cluster => "DBClusterNotFoundFault",
            Self::Instance => "DBInstanceNotFound",
        }
    }

    /// The sentence that fault carries for `identifier`: the fixed text of this resource
    /// family, then the resource as the request named it.
    fn not_found_message(self, identifier: &str) -> String {
        match self {
            Self::Cluster => format!("DBCluster not found: {identifier}"),
            Self::Instance => format!("DBInstance not found: {identifier}"),
        }
    }
}

/// One key of this account in the spellings `KmsKeyId` admits.
struct Key {
    key_id: String,
    key_arn: String,
    alias_name: String,
    alias_arn: String,
}

/// The account's default RDS key, as KMS itself reports it — having asserted that Amazon Web
/// Services is the MANAGER of that key, which is what makes it the account's default rather
/// than one a caller created.
///
/// Its id is minted per run, so nothing about it is restated here.
async fn account_default_key(router: &MultiServiceRouter) -> Key {
    let described = kms(router)
        .describe_key()
        .key_id(RDS_DEFAULT_KEY_ALIAS)
        .send()
        .await
        .expect("the emulated KMS resolves the account's aws/rds key");
    let metadata = described
        .key_metadata()
        .expect("the described key reports its metadata");
    let manager = metadata.key_manager().map(|manager| manager.as_str());
    assert_eq!(
        manager,
        Some("AWS"),
        "the key behind {RDS_DEFAULT_KEY_ALIAS} must be managed by Amazon Web Services, got \
         {manager:?}"
    );
    Key {
        key_id: metadata.key_id().to_string(),
        key_arn: metadata
            .arn()
            .expect("the described key reports its ARN")
            .to_string(),
        alias_name: RDS_DEFAULT_KEY_ALIAS.to_string(),
        alias_arn: format!("arn:aws:kms:{REGION}:{ACCOUNT}:{RDS_DEFAULT_KEY_ALIAS}"),
    }
}

/// A key a caller created in this account — a CUSTOMER managed key — with an alias of its own
/// pointed at it, which is what a database activity stream may be encrypted under.
async fn customer_managed_key(router: &MultiServiceRouter) -> Key {
    let created = kms(router)
        .create_key()
        .description("the key the served start below encrypts its stream under")
        .send()
        .await
        .expect("the emulated KMS creates the key");
    let metadata = created
        .key_metadata()
        .expect("the created key reports its metadata");
    let alias_name = "alias/emu-das-refusal-key";
    kms(router)
        .create_alias()
        .alias_name(alias_name)
        .target_key_id(metadata.key_id())
        .send()
        .await
        .expect("the emulated KMS points the alias at the key");
    Key {
        key_id: metadata.key_id().to_string(),
        key_arn: metadata
            .arn()
            .expect("the created key reports its ARN")
            .to_string(),
        alias_name: alias_name.to_string(),
        alias_arn: format!("arn:aws:kms:{REGION}:{ACCOUNT}:{alias_name}"),
    }
}

/// Create the resource `identifier` of `kind` and poll its own describe until the clock has
/// made it available — the state a call on its activity stream needs it in.
async fn create_available(router: &MultiServiceRouter, kind: Kind, identifier: &str) {
    let case = format!("create {identifier}");
    let (action, params): (&str, Vec<(&str, &str)>) = match kind {
        Kind::Cluster => (
            "CreateDBCluster",
            vec![
                ("DBClusterIdentifier", identifier),
                ("Engine", CLUSTER_ENGINE),
                ("MasterUsername", "emuadmin"),
                ("MasterUserPassword", "a-strong-password-1"),
            ],
        ),
        Kind::Instance => (
            "CreateDBInstance",
            vec![
                ("DBInstanceIdentifier", identifier),
                ("Engine", INSTANCE_ENGINE),
                ("DBInstanceClass", INSTANCE_CLASS),
            ],
        ),
    };
    expect_ok(&case, call(router, action, &params).await);

    let (describe, identifier_member, status_member) = match kind {
        Kind::Cluster => ("DescribeDBClusters", "DBClusterIdentifier", "Status"),
        Kind::Instance => (
            "DescribeDBInstances",
            "DBInstanceIdentifier",
            "DBInstanceStatus",
        ),
    };
    poll_until(
        &case,
        &format!("{identifier} reaching {AVAILABLE}"),
        || async { call(router, describe, &[(identifier_member, identifier)]).await },
        |status, body| status == 200 && text(body, status_member) == AVAILABLE,
    )
    .await;
}

/// `StartActivityStream` for `resource_arn`, asked to apply as soon as possible so the start
/// does not wait for the resource's maintenance window.
async fn start(
    router: &MultiServiceRouter,
    resource_arn: &str,
    mode: &str,
    kms_key_id: &str,
) -> (u16, String) {
    call(
        router,
        "StartActivityStream",
        &[
            ("ResourceArn", resource_arn),
            ("Mode", mode),
            ("KmsKeyId", kms_key_id),
            ("ApplyImmediately", "true"),
        ],
    )
    .await
}

/// `StopActivityStream` for `resource_arn`, asked the same way.
async fn stop(router: &MultiServiceRouter, resource_arn: &str) -> (u16, String) {
    call(
        router,
        "StopActivityStream",
        &[
            ("ResourceArn", resource_arn),
            ("ApplyImmediately", "true"),
        ],
    )
    .await
}

/// Assert one member of a response, naming the case and the value read.
fn assert_member(case: &str, xml: &str, member: &str, expected: &str) {
    let actual = text(xml, member);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected {member} {expected:?}, got {actual:?} in {xml}"
    );
}

/// RULE: a start whose `KmsKeyId` names the account's default RDS key is refused on that key —
/// 400 `InvalidParameterCombination` with the fixed sentence — whichever spelling named it and
/// whatever the `ResourceArn` names, because the key rule is answered before the target is
/// resolved; a start that names a CUSTOMER managed key is judged on its target instead.
#[tokio::test]
async fn the_default_rds_key_is_refused_before_the_target_is_resolved() {
    let (router, _engine) = emulator_with_kms();
    let default_key = account_default_key(&router).await;
    let customer_key = customer_managed_key(&router).await;

    create_available(&router, Kind::Cluster, PRESENT_CLUSTER).await;
    create_available(&router, Kind::Instance, PRESENT_INSTANCE).await;

    // The one key, in each of the four spellings `KmsKeyId` admits: the two alias forms name
    // it by the alias AWS publishes, and the two key forms by the identity KMS reports for
    // the key that alias resolves to.
    let spellings = [
        ("the alias name AWS publishes", &default_key.alias_name),
        ("that alias's ARN", &default_key.alias_arn),
        ("the key's own id", &default_key.key_id),
        ("the key's own ARN", &default_key.key_arn),
    ];
    // Targets that resolve and targets that do not, of both resource kinds: the answer is the
    // same, which is what "before the target is resolved" means.
    let absent_cluster = "emu-das-refusal-absent-cluster";
    let absent_instance = "emu-das-refusal-absent-instance";
    let targets = [
        (
            "an available DB cluster",
            Kind::Cluster.arn(ACCOUNT, PRESENT_CLUSTER),
        ),
        (
            "an available DB instance",
            Kind::Instance.arn(ACCOUNT, PRESENT_INSTANCE),
        ),
        (
            "a DB cluster nothing created",
            Kind::Cluster.arn(ACCOUNT, absent_cluster),
        ),
        (
            "a DB instance nothing created",
            Kind::Instance.arn(ACCOUNT, absent_instance),
        ),
        (
            "a DB cluster of another account",
            Kind::Cluster.arn(OTHER_ACCOUNT, PRESENT_CLUSTER),
        ),
    ];

    for (target_case, resource_arn) in &targets {
        for (key_case, key) in &spellings {
            for mode in [ASYNC, SYNC] {
                let case = format!("{target_case}, {key_case}, mode {mode}");
                let refused = expect_error(
                    &case,
                    start(&router, resource_arn, mode, key).await,
                    400,
                    "InvalidParameterCombination",
                );
                assert_member(&case, &refused, "Message", DEFAULT_KEY_REFUSAL);
            }
        }
    }

    // A CUSTOMER managed key says nothing about the request, so the same absent target is
    // answered on the target: the key rule refuses the key it is about and nothing else.
    let case = "a DB cluster nothing created, a customer managed key";
    let refused = expect_error(
        case,
        start(
            &router,
            &Kind::Cluster.arn(ACCOUNT, absent_cluster),
            ASYNC,
            &customer_key.key_arn,
        )
        .await,
        404,
        Kind::Cluster.not_found_code(),
    );
    assert_member(
        case,
        &refused,
        "Message",
        &Kind::Cluster.not_found_message(absent_cluster),
    );

    // And the start that names a customer managed key on a cluster that IS there is served,
    // reporting the stream `starting` under that key's own ARN.
    let case = "an available DB cluster, a customer managed key named by its alias";
    let started = expect_ok(
        case,
        start(
            &router,
            &Kind::Cluster.arn(ACCOUNT, PRESENT_CLUSTER),
            ASYNC,
            &customer_key.alias_name,
        )
        .await,
    );
    assert_member(case, &started, "Status", STARTING);
    assert_member(case, &started, "KmsKeyId", &customer_key.key_arn);
}

/// One `ResourceArn` whose resource does not resolve for this account in this Region.
#[derive(Clone, Copy, Debug)]
struct TargetRow {
    case: &'static str,
    kind: Kind,
    /// The identifier the ARN names — the handle the fault must name the resource by.
    identifier: &'static str,
    /// The account the ARN names, which is never part of the answer.
    account: &'static str,
}

/// The rows: both resource kinds, identifier forms differing in length and in the characters
/// they carry, and — for each kind — a resource that EXISTS here addressed under another
/// account's ARN, where the only reason the lookup misses is the owner the caller wrote.
const TARGET_ROWS: &[TargetRow] = &[
    TargetRow {
        case: "a one-character cluster identifier",
        kind: Kind::Cluster,
        identifier: "c",
        account: ACCOUNT,
    },
    TargetRow {
        case: "a cluster identifier of digits and hyphens",
        kind: Kind::Cluster,
        identifier: "9-2026-das-0",
        account: ACCOUNT,
    },
    TargetRow {
        case: "a long cluster identifier",
        kind: Kind::Cluster,
        identifier: "emu-das-refusal-cluster-with-a-very-long-identifier-indeed-abcd",
        account: ACCOUNT,
    },
    TargetRow {
        case: "a cluster of this Region addressed under another account",
        kind: Kind::Cluster,
        identifier: PRESENT_CLUSTER,
        account: OTHER_ACCOUNT,
    },
    TargetRow {
        case: "a one-character instance identifier",
        kind: Kind::Instance,
        identifier: "i",
        account: ACCOUNT,
    },
    TargetRow {
        case: "an instance identifier of digits and hyphens",
        kind: Kind::Instance,
        identifier: "7-2026-das-1",
        account: ACCOUNT,
    },
    TargetRow {
        case: "a long instance identifier",
        kind: Kind::Instance,
        identifier: "emu-das-refusal-instance-with-a-very-long-identifier-indeed-abc",
        account: ACCOUNT,
    },
    TargetRow {
        case: "an instance of this Region addressed under another account",
        kind: Kind::Instance,
        identifier: PRESENT_INSTANCE,
        account: OTHER_ACCOUNT,
    },
];

/// RULE: both activity-stream calls name a target that resolved to nothing by the resource's
/// own identifier — never by the ARN the request addressed it with, and never by the account
/// or the Region that ARN carried.
#[tokio::test]
async fn a_target_that_resolves_to_nothing_is_named_by_its_identifier() {
    let router = emulator();

    // One cluster and one instance this account really holds, so the rows that address them
    // under another account miss because of the owner rather than because the store is empty.
    create_available(&router, Kind::Cluster, PRESENT_CLUSTER).await;
    create_available(&router, Kind::Instance, PRESENT_INSTANCE).await;

    for row in TARGET_ROWS {
        let resource_arn = row.kind.arn(row.account, row.identifier);
        let expected = row.kind.not_found_message(row.identifier);
        for (call_case, answered) in [
            (
                "StartActivityStream",
                start(
                    &router,
                    &resource_arn,
                    ASYNC,
                    "alias/emu-das-refusal-named-key",
                )
                .await,
            ),
            ("StopActivityStream", stop(&router, &resource_arn).await),
        ] {
            let case = format!("{}, {call_case}", row.case);
            let refused =
                expect_error(&case, answered, 404, row.kind.not_found_code());
            assert_member(&case, &refused, "Message", &expected);
            // Nothing of the ARN beyond the resource's own name belongs in that sentence: the
            // caller addressed a resource, and the answer is about the resource.
            let message = text(&refused, "Message");
            for leaked in ["arn:", row.account, REGION] {
                assert!(
                    !message.contains(leaked),
                    "case {case:?}: the fault must not carry {leaked:?}, got {message:?}"
                );
            }
        }
    }
}
