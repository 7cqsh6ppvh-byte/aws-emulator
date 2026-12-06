// SPDX-License-Identifier: CC0-1.0

//! WHICH ENGINES offer cross-Region replication of a DB instance's automated backups, and what
//! `StartDBInstanceAutomatedBackupsReplication` answers a source running one that does not.
//!
//! RULE under test: a feature the source instance's ENGINE does not offer is offered in no
//! Region at all, so a call for it is refused `InvalidParameterValue` with the sentence that
//! says the feature is not available in the Region of the call — decided on the RESOLVED
//! source's engine, ahead of every condition that tells the caller to do something else
//! instead (retry against another destination Region, bring the source up, turn its automated
//! backups on). Cross-Region replication of automated backups is offered by the RDS engines
//! that keep per-instance automated backups: NOT the Aurora engines, NOT the engines of the two
//! sibling control planes this front door serves — their data lives on a DB cluster's volume,
//! so such a member keeps no automated backup of its own — and NOT Amazon RDS Custom. A source
//! whose engine DOES offer it keeps the answers it always had: the same-Region sentence for a
//! source in the Region of the call, and an enabled replication for one in another Region.
//!
//! The rows span what the rule generalises over: the engine families
//! `CreateDBInstanceMessage$Engine` publishes, on both sides of the rule, over the whole
//! published list for the predicate itself; and, end to end, a standalone instance of two
//! engines that offer the feature (one whose wire this emulator serves and one it serves no
//! plane for) against members of the three families that do not, from both vantage points the
//! refusal is decided between — a source in the Region of the call and a source in another
//! Region.
//!
//! Every call goes over the wire through `db_instances::emulator`, as a real awsQuery form POST
//! carrying the SigV4 credential scope the router keys on, each signed for the Region it
//! belongs to — which is what makes the source and the destination two Regions of one
//! emulator. Nothing waits out a span: an instance is polled to `available` through
//! `lifecycle_poll_loops::poll_until`.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    engine_replicates_automated_backups, feature_not_available_message, DB_INSTANCE_ENGINES,
    SIBLING_CONTROL_PLANE_ENGINES,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instance_automated_backup_replication::{available_instance, start_replication};
use crate::db_instances::{call_in, emulator, expect_error, expect_ok, text};
use crate::lifecycle_poll_loops::poll_until;

/// The Region a replication is enabled FROM — the destination, which is the Region of the call.
const HERE: &str = "us-west-2";

/// The other Region a cross-Region row's source lives in.
const ELSEWHERE: &str = "eu-west-1";

/// The Query API error code Amazon RDS answers a value a parameter does not accept with, which
/// both refusals below travel under.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The `BackupRetentionPeriod` a standalone source instance keeps, so no row of a supported
/// engine is refused for keeping no automated backup at all.
const RETENTION: i32 = 7;

/// The master user a cluster below is created with, and its password: test credentials, and the
/// only place in this suite they appear.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// RULE: the engines that offer the feature are the RDS engines that keep per-instance
/// automated backups — every `Engine` value the create publishes outside the Aurora family, the
/// two sibling control planes' engines and Amazon RDS Custom.
///
/// Source: `smithy_query(query="doc",shape="CreateDBInstanceMessage",member="Engine")`, whose
/// published value list is what this service holds as `DB_INSTANCE_ENGINES`, plus the engines
/// of the two sibling control planes this same front door serves — both walked in full here, so
/// an engine added to either is covered by this test rather than falling out of it.
#[test]
fn the_engines_that_offer_the_feature_are_the_rds_engines_outside_those_families() {
    for engine in DB_INSTANCE_ENGINES
        .into_iter()
        .chain(SIBLING_CONTROL_PLANE_ENGINES)
    {
        let lowered = engine.to_ascii_lowercase();
        let expected = !(lowered.starts_with("aurora")
            || lowered.starts_with("custom-")
            || lowered == "docdb"
            || lowered == "neptune");
        let offered = engine_replicates_automated_backups(engine);
        assert_eq!(
            offered, expected,
            "case {engine:?}: expected the feature to be offered: {expected}, got {offered}"
        );
        // And the reading is case-insensitive, as every engine comparison of this service is.
        let upper = engine.to_ascii_uppercase();
        let offered = engine_replicates_automated_backups(&upper);
        assert_eq!(
            offered, expected,
            "case {upper:?}: the engine is read without regard to case, got {offered}"
        );
    }
}

/// One end-to-end row: the source instance's engine, how it is created, and whether that engine
/// offers the feature.
struct Row {
    case: &'static str,
    /// The identifier stem this row's resources are created under.
    stem: &'static str,
    /// `Engine`.
    engine: &'static str,
    /// `DBInstanceClass` for a member of a cluster of this engine.
    class: &'static str,
    /// Whether the instance is created as a MEMBER of a DB cluster of that engine, which is how
    /// an instance of these families exists at all.
    in_a_cluster: bool,
    /// Whether cross-Region replication of automated backups is offered for it.
    offers_the_feature: bool,
}

/// The rows: two engines that offer the feature and one member of each family that does not.
const ROWS: &[Row] = &[
    Row {
        case: "an RDS for MySQL instance",
        stem: "emu-bre-mysql",
        engine: "mysql",
        class: "db.t3.micro",
        in_a_cluster: false,
        offers_the_feature: true,
    },
    Row {
        case: "an instance of an engine this emulator serves no plane for",
        stem: "emu-bre-oracle",
        engine: "oracle-se2",
        class: "db.t3.micro",
        in_a_cluster: false,
        offers_the_feature: true,
    },
    Row {
        case: "an Aurora MySQL member, whose data lives on its cluster's volume",
        stem: "emu-bre-aurora",
        engine: "aurora-mysql",
        class: "db.r5.large",
        in_a_cluster: true,
        offers_the_feature: false,
    },
    Row {
        case: "a member of a document control plane's cluster",
        stem: "emu-bre-docdb",
        engine: "docdb",
        class: "db.t3.medium",
        in_a_cluster: true,
        offers_the_feature: false,
    },
    Row {
        case: "a member of the graph control plane's cluster",
        stem: "emu-bre-neptune",
        engine: "neptune",
        class: "db.r5.large",
        in_a_cluster: true,
        offers_the_feature: false,
    },
];

/// Create the row's source instance in `region` and answer the ARN it reports: a standalone
/// instance for an engine that has one, and a member of a cluster of its own engine for the
/// families whose instances exist only inside one.
async fn source_instance(router: &MultiServiceRouter, row: &Row, region: &str) -> String {
    let identifier = format!("{}-{region}", row.stem);
    if !row.in_a_cluster {
        let (_, arn) = available_instance(
            router,
            row.case,
            region,
            &identifier,
            row.engine,
            RETENTION,
        )
        .await;
        return arn;
    }
    let cluster = format!("{}-cl-{region}", row.stem);
    let mut cluster_request: Vec<(&str, String)> = params![
        "DBClusterIdentifier" => cluster,
        "Engine" => row.engine,
    ]
    .to_vec();
    // The engines of the two sibling control planes carry no usable master-user member on
    // their own creates, so only an Aurora cluster is created with one.
    if row.engine.starts_with("aurora") {
        cluster_request.push(("MasterUsername", MASTER_USER.to_string()));
        cluster_request.push(("MasterUserPassword", MASTER_PASSWORD.to_string()));
    }
    expect_ok(
        row.case,
        call_in(router, region, "CreateDBCluster", &cluster_request).await,
    );
    let created = expect_ok(
        row.case,
        call_in(
            router,
            region,
            "CreateDBInstance",
            &params![
                "DBInstanceIdentifier" => identifier,
                "Engine" => row.engine,
                "DBInstanceClass" => row.class,
                "DBClusterIdentifier" => cluster,
            ],
        )
        .await,
    );
    let arn = text(&created, "DBInstanceArn");
    // The member comes up on the clock: a client waits for that CONDITION before it asks for
    // anything of the instance.
    let described = params!["DBInstanceIdentifier" => identifier];
    poll_until(
        row.case,
        &format!("{identifier} reaching available in {region}"),
        || call_in(router, region, "DescribeDBInstances", &described),
        |status, body| status == 200 && body.contains("<DBInstanceStatus>available"),
    )
    .await;
    arn
}

/// RULE: for a source whose engine does not offer the feature the refusal is the
/// feature-unavailable sentence naming the Region of the CALL, and it OUTRANKS the conditions
/// that would otherwise answer such a request — the same-Region sentence, and the
/// state refusal a cluster member that keeps no automated backup of its own earns.
#[tokio::test]
async fn an_engine_without_the_feature_is_refused_as_unavailable_in_the_region_of_the_call() {
    let router = emulator();
    for row in ROWS {
        let source_arn = source_instance(&router, row, HERE).await;
        // The source is in the Region of the call, so for an engine without the feature every
        // other condition holds too: the answer is what tells them apart.
        let answered = start_replication(&router, HERE, &source_arn, &[]).await;
        let body = expect_error(row.case, answered, 400, INVALID_PARAMETER_VALUE);
        let expected = if row.offers_the_feature {
            // The feature exists for this engine, so the source's own Region is what is wrong
            // with the request and the sentence tells the caller to retry elsewhere.
            format!(
                "The source DB instance {source_arn} is located in the Region this request was \
                 made to. Automated backups are replicated to a different AWS Region."
            )
        } else {
            feature_not_available_message(HERE)
        };
        assert_eq!(
            text(&body, "Message"),
            expected,
            "case {:?}: expected the sentence this refusal carries, got {body}",
            row.case
        );
    }
}

/// RULE: the engine is judged on the RESOLVED source, so a source in ANOTHER Region — where
/// nothing else about the request is wrong — is refused the same way when its engine does not
/// offer the feature, while a source whose engine does offer it has its replication enabled.
#[tokio::test]
async fn the_engine_is_judged_on_the_resolved_source_in_whatever_region_it_lives() {
    let router = emulator();
    for row in ROWS {
        let source_arn = source_instance(&router, row, ELSEWHERE).await;
        let answered = start_replication(&router, HERE, &source_arn, &[]).await;
        if row.offers_the_feature {
            let (status, body) = answered;
            assert_eq!(
                status, 200,
                "case {:?}: an engine that offers the feature must have its replication \
                 enabled, got {status} with {body}",
                row.case
            );
            assert_eq!(
                text(&body, "DBInstanceArn"),
                source_arn,
                "case {:?}: the replicated backup must report its source instance, got {body}",
                row.case
            );
            continue;
        }
        let body = expect_error(row.case, answered, 400, INVALID_PARAMETER_VALUE);
        assert_eq!(
            text(&body, "Message"),
            feature_not_available_message(HERE),
            "case {:?}: expected the feature-unavailable sentence naming the Region of the \
             call, got {body}",
            row.case
        );
    }
}
