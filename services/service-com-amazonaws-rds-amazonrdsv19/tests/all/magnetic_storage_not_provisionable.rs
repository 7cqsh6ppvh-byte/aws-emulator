// SPDX-License-Identifier: CC0-1.0

//! Legacy MAGNETIC storage, at the doors that PROVISION a DB instance volume.
//!
//! RULE: `StorageType` still publishes `standard` — magnetic storage — for a DB instance whose
//! volume is its own ("Valid Values: `gp2 | gp3 | io1 | io2 | standard`"), but Amazon RDS no
//! longer provisions a magnetic volume: a request that NAMES it at a door which creates a new
//! volume (the create, the restores, the read replica) is refused with HTTP 400 and
//! `InvalidParameterValue`, carrying the sentence that states the deprecation and names the
//! storage types offered instead, and nothing is minted. Every other type the member publishes
//! for the engine is provisioned as asked.
//!
//! The rows span what the rule generalises over: each provisioned type the member publishes
//! (General Purpose SSD both generations, Provisioned IOPS SSD both generations), a request
//! that names no type at all, the magnetic type on four engine families whose published
//! magnetic range differs, a size at the magnetic floor (so the refusal is the TYPE's and not
//! the size's), and the magnetic type in another case. A second test carries the same rule to
//! another provisioning door, the read replica.
//!
//! Two neighbouring answers are deliberately NOT this rule's and are pinned by their own
//! suites: the `standard` of an Amazon DocumentDB or Amazon Neptune instance, whose storage its
//! CLUSTER manages, is that cluster's default type rather than magnetic storage
//! (`crate::docdb_instance_attributes`), and a MODIFICATION of a volume that already exists
//! still converts to magnetic storage (`crate::valid_db_instance_modifications`).
//!
//! Source: `smithy_query(query="doc", shape="CreateDBInstanceMessage", member="StorageType")`
//! for the value list, and `member="AllocatedStorage"` for the magnetic ranges, read back
//! through the service's own published table.
//!
//! Every call goes over the wire: the service is mounted on a `MultiServiceRouter` exactly as
//! the production router mounts it, each request is a real awsQuery form POST, and every
//! assertion reads the XML the emulator answered with.

use service_com_amazonaws_rds_amazonrdsv19::ops::describe_orderable_db_instance_options::{
    is_magnetic_storage, storage_profiles, LEGACY_MAGNETIC_STORAGE,
};
use service_com_amazonaws_rds_amazonrdsv19::state as st;

use crate::db_instances::{call, emulator, expect_error, expect_ok, text};
use crate::lifecycle_poll_loops::poll_until;

/// The error code Amazon RDS answers a parameter value it cannot serve with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The fault a report answers for a DB instance that does not exist.
const DB_INSTANCE_NOT_FOUND: &str = "DBInstanceNotFound";

/// The fixed clause of the deprecation sentence, which is what tells a caller that magnetic
/// volumes are no longer provisionable at all rather than merely unavailable here.
const DEPRECATION: &str = "magnetic storage is deprecated";

/// A master user every row carries, inside every engine's published bound, so the only refusal
/// in play is the one under test.
const MASTER_USER: &str = "emuadmin";

/// A master user password inside every engine's published policy, for the same reason.
const PASSWORD: &str = "Emulator-Probe-1";

/// What a row expects of the create.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The type is one Amazon RDS still provisions: created, and reported back.
    Provisioned,
    /// The type names magnetic storage: refused, and nothing minted.
    Refused,
}

/// One (engine, storage type, size) a create is made with.
struct Row {
    case: &'static str,
    engine: &'static str,
    class: &'static str,
    /// `StorageType`, or `None` for a request that names none.
    storage_type: Option<&'static str>,
    /// `Iops`, which the Provisioned IOPS SSD types are ordered with.
    iops: Option<i32>,
    allocated_storage: i32,
    outcome: Outcome,
    /// The type the volume ends up on, which an accepted create reports.
    reported_storage_type: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "General Purpose SSD gp2",
        engine: "postgres",
        class: "db.t3.micro",
        storage_type: Some("gp2"),
        iops: None,
        allocated_storage: 20,
        outcome: Outcome::Provisioned,
        reported_storage_type: "gp2",
    },
    Row {
        case: "General Purpose SSD gp3",
        engine: "postgres",
        class: "db.t3.micro",
        storage_type: Some("gp3"),
        iops: None,
        allocated_storage: 20,
        outcome: Outcome::Provisioned,
        reported_storage_type: "gp3",
    },
    Row {
        case: "Provisioned IOPS SSD io1",
        engine: "mysql",
        class: "db.m5.large",
        storage_type: Some("io1"),
        iops: Some(1_000),
        allocated_storage: 100,
        outcome: Outcome::Provisioned,
        reported_storage_type: "io1",
    },
    Row {
        case: "Provisioned IOPS SSD io2",
        engine: "mysql",
        class: "db.m5.large",
        storage_type: Some("io2"),
        iops: Some(1_000),
        allocated_storage: 100,
        outcome: Outcome::Provisioned,
        reported_storage_type: "io2",
    },
    Row {
        case: "a create that names no storage type at all",
        engine: "mariadb",
        class: "db.t3.medium",
        storage_type: None,
        iops: None,
        allocated_storage: 20,
        outcome: Outcome::Provisioned,
        reported_storage_type: "gp2",
    },
    Row {
        case: "magnetic storage, at the size the recorded create asked for",
        engine: "postgres",
        class: "db.t3.micro",
        storage_type: Some(LEGACY_MAGNETIC_STORAGE),
        iops: None,
        allocated_storage: 20,
        outcome: Outcome::Refused,
        reported_storage_type: LEGACY_MAGNETIC_STORAGE,
    },
    Row {
        case: "magnetic storage at the floor of its own published range, so the type is what \
               is refused",
        engine: "mysql",
        class: "db.m5.large",
        storage_type: Some(LEGACY_MAGNETIC_STORAGE),
        iops: None,
        allocated_storage: 5,
        outcome: Outcome::Refused,
        reported_storage_type: LEGACY_MAGNETIC_STORAGE,
    },
    Row {
        case: "magnetic storage on an engine whose magnetic range starts higher",
        engine: "oracle-se2",
        class: "db.m5.xlarge",
        storage_type: Some(LEGACY_MAGNETIC_STORAGE),
        iops: None,
        allocated_storage: 100,
        outcome: Outcome::Refused,
        reported_storage_type: LEGACY_MAGNETIC_STORAGE,
    },
    Row {
        case: "magnetic storage on an engine with a magnetic range of its own",
        engine: "sqlserver-ex",
        class: "db.t3.small",
        storage_type: Some(LEGACY_MAGNETIC_STORAGE),
        iops: None,
        allocated_storage: 100,
        outcome: Outcome::Refused,
        reported_storage_type: LEGACY_MAGNETIC_STORAGE,
    },
    Row {
        case: "magnetic storage named in another case",
        engine: "mariadb",
        class: "db.t3.medium",
        storage_type: Some("STANDARD"),
        iops: None,
        allocated_storage: 50,
        outcome: Outcome::Refused,
        reported_storage_type: LEGACY_MAGNETIC_STORAGE,
    },
];

/// The create one row makes.
fn create_params(row: &Row, identifier: &str) -> Vec<(&'static str, String)> {
    let mut params: Vec<(&'static str, String)> = vec![
        ("DBInstanceIdentifier", identifier.to_string()),
        ("Engine", row.engine.to_string()),
        ("DBInstanceClass", row.class.to_string()),
        ("AllocatedStorage", row.allocated_storage.to_string()),
        ("MasterUsername", MASTER_USER.to_string()),
        ("MasterUserPassword", PASSWORD.to_string()),
    ];
    if let Some(storage_type) = row.storage_type {
        params.push(("StorageType", storage_type.to_string()));
    }
    if let Some(iops) = row.iops {
        params.push(("Iops", iops.to_string()));
    }
    params
}

/// Assert the deprecation sentence a refused request carries: the type the request named, the
/// fixed deprecation clause, and every type the engine IS offered.
fn assert_deprecation_sentence(case: &str, engine: &str, named: &str, message: &str) {
    assert!(
        message.contains(DEPRECATION),
        "case {case:?}: expected the refusal to state that {DEPRECATION}, got {message:?}"
    );
    assert!(
        message.contains(named),
        "case {case:?}: expected the refusal to name the storage type the request asked for \
         ({named:?}), got {message:?}"
    );
    // The replacements are the types the published table offers for the engine, so the
    // caller is pointed at storage an order can really be placed on.
    for profile in storage_profiles(engine) {
        assert!(
            message.contains(profile.name),
            "case {case:?}: expected the refusal to offer the storage type {:?} the engine \
             publishes, got {message:?}",
            profile.name
        );
    }
}

/// RULE: a create that names magnetic storage is refused as the parameter value it is and mints
/// nothing; every other published type is provisioned as asked.
#[tokio::test]
async fn a_create_naming_magnetic_storage_is_refused_and_mints_nothing() {
    let router = emulator();

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        // The service's own table and this suite agree on which type is the magnetic one: a
        // row whose expectation drifted from the table fails here.
        if let Some(named) = row.storage_type {
            assert_eq!(
                is_magnetic_storage(row.engine, named),
                row.outcome == Outcome::Refused,
                "case {case:?}: expected {named:?} on {} to be the magnetic type: {}",
                row.engine,
                row.outcome == Outcome::Refused
            );
        }

        let identifier = format!("emu-magnetic-{index}");
        let response = call(&router, "CreateDBInstance", &create_params(row, &identifier)).await;

        match row.outcome {
            Outcome::Provisioned => {
                let created = expect_ok(case, response);
                let reported = text(&created, "StorageType");
                assert_eq!(
                    reported, row.reported_storage_type,
                    "case {case:?}: expected the instance to be provisioned on {:?}, got \
                     {reported:?}",
                    row.reported_storage_type
                );
                // ...and the STORE agrees: the type is read back through the report.
                let described = expect_ok(
                    case,
                    call(
                        &router,
                        "DescribeDBInstances",
                        &[("DBInstanceIdentifier", identifier.clone())],
                    )
                    .await,
                );
                let stored = text(&described, "StorageType");
                assert_eq!(
                    stored, row.reported_storage_type,
                    "case {case:?}: expected the stored storage type {:?}, got {stored:?}",
                    row.reported_storage_type
                );
            }
            Outcome::Refused => {
                let refused = expect_error(case, response, 400, INVALID_PARAMETER_VALUE);
                let message = text(&refused, "Message");
                let named = row
                    .storage_type
                    .expect("a refused row names the storage type it is refused for");
                assert_deprecation_sentence(case, row.engine, named, &message);

                // Nothing was minted: the report answers the identifier's not-found fault.
                let not_found = expect_error(
                    case,
                    call(
                        &router,
                        "DescribeDBInstances",
                        &[("DBInstanceIdentifier", identifier.clone())],
                    )
                    .await,
                    404,
                    DB_INSTANCE_NOT_FOUND,
                );
                let message = text(&not_found, "Message");
                let expected = format!("DBInstance {identifier} not found.");
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected the report to answer {expected:?}, got {message:?}"
                );
            }
        }
    }
}

/// RULE, at a second door that provisions a volume: a read replica names its own
/// `StorageType`, and magnetic storage is refused there with the same sentence and nothing
/// minted, while a provisioned type is created.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_replica_naming_magnetic_storage_is_refused_and_mints_nothing() {
    let router = emulator();

    // The source of the replicas: a General Purpose SSD instance, waited for by polling the
    // report until it is available, because a replica is only taken of an instance that is.
    let source = "emu-magnetic-source";
    expect_ok(
        "the source instance",
        call(
            &router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", source.to_string()),
                ("Engine", "postgres".to_string()),
                ("DBInstanceClass", "db.m5.large".to_string()),
                ("AllocatedStorage", "100".to_string()),
                ("StorageType", "gp2".to_string()),
                ("MasterUsername", MASTER_USER.to_string()),
                ("MasterUserPassword", PASSWORD.to_string()),
            ],
        )
        .await,
    );
    poll_until(
        "the source instance",
        "the source instance reaches available",
        || async {
            call(
                &router,
                "DescribeDBInstances",
                &[("DBInstanceIdentifier", source)],
            )
            .await
        },
        |status, body| {
            status == 200 && text(body, "DBInstanceStatus") == st::DB_INSTANCE_STATUS_AVAILABLE
        },
    )
    .await;

    let case = "a read replica on magnetic storage";
    let replica = "emu-magnetic-replica";
    let refused = expect_error(
        case,
        call(
            &router,
            "CreateDBInstanceReadReplica",
            &[
                ("DBInstanceIdentifier", replica),
                ("SourceDBInstanceIdentifier", source),
                ("StorageType", LEGACY_MAGNETIC_STORAGE),
            ],
        )
        .await,
        400,
        INVALID_PARAMETER_VALUE,
    );
    let message = text(&refused, "Message");
    assert_deprecation_sentence(case, "postgres", LEGACY_MAGNETIC_STORAGE, &message);
    expect_error(
        case,
        call(
            &router,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", replica)],
        )
        .await,
        404,
        DB_INSTANCE_NOT_FOUND,
    );

    // The control case: the same replica on a type Amazon RDS still provisions is created.
    let case = "a read replica on a provisioned type";
    let created = expect_ok(
        case,
        call(
            &router,
            "CreateDBInstanceReadReplica",
            &[
                ("DBInstanceIdentifier", "emu-magnetic-replica-gp3"),
                ("SourceDBInstanceIdentifier", source),
                ("StorageType", "gp3"),
            ],
        )
        .await,
    );
    let reported = text(&created, "StorageType");
    assert_eq!(
        reported, "gp3",
        "case {case:?}: expected the replica to be provisioned on gp3, got {reported:?}"
    );
}
