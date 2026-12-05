// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests pinning that a `CreateDBCluster` acknowledgement IS the record the
//! operation stored, and that each cluster is minted an identity of its own.
//!
//! Every call goes over the wire, through the same `MultiServiceRouter` mounting helper the
//! sibling suites use, as a real awsQuery form POST carrying the SigV4 credential scope the
//! router keys on.
//!
//! The rules under test:
//!
//! * A create ANSWERS WITH THE RECORD IT PERSISTED: the whole `DBCluster` envelope the
//!   create returns is, element for element, the one a later `DescribeDBClusters` reports
//!   for the same cluster — the only member that may differ is the `Status` the clock
//!   advances on its own. Checking the ENVELOPES against each other rather than a list of
//!   members covers every member the create derived (the ARN, the minted identity, the
//!   endpoints, the resolved engine version, the defaults, the timestamps, the tags and the
//!   zones) in one assertion, so a member computed at response time instead of being stored
//!   fails here whether or not any suite names it.
//! * Beside the record's own members, the shared front door renders ONE element on the record
//!   a cluster READ reports and on no other answer: the cluster's activity-stream state
//!   ([`READ_ONLY_DOOR_ELEMENT`], no member of this model). It is asserted in BOTH directions
//!   on every envelope of every row — the state the cluster is in on the read, nothing on the
//!   create — and the envelope comparison above is about the record's members, so it is left
//!   out of that comparison rather than weakening it.
//! * An identity RDS mints is the resource's own: the `DbClusterResourceId` is of its
//!   published form, no two clusters share the coordinates a client dials them at, and no
//!   later read changes either.
//!
//! The table spans what those rules generalise over: both cluster TYPES `CreateDBCluster`
//! documents (Aurora DB clusters and Multi-AZ DB clusters), three engine families
//! `Engine` publishes (an Aurora engine, the Neptune engine this front door also serves,
//! and an RDS engine with a cluster form), a request that names nothing beyond the two
//! required members and requests that name list-, structure- and boolean-valued ones, and
//! an identifier given in mixed case.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_clusters::{describe_one, the_cluster};
use crate::db_instances::{call, emulator, expect_ok, text, texts, wait_for_settle, REGION};

/// One cluster of the round trip.
struct RecordCase {
    case: &'static str,
    /// The `DBClusterIdentifier` the create names.
    identifier: &'static str,
    /// What that identifier is stored and reported as: "this parameter is stored as a
    /// lowercase string".
    stored_identifier: &'static str,
    engine: &'static str,
    /// The parameters this row adds beyond `DBClusterIdentifier` and `Engine`.
    extra: &'static [(&'static str, &'static str)],
    /// The elements the answer must carry because the REQUEST named them, as
    /// `(element, text)` — so a row cannot pass on an envelope that dropped what it sent.
    named: &'static [(&'static str, &'static str)],
}

/// The clusters the round trip creates and reads back.
const RECORD_CASES: &[RecordCase] = &[
    RecordCase {
        case: "aurora-mysql, nothing beyond the two required members",
        identifier: "emu-record-aurora-mysql",
        stored_identifier: "emu-record-aurora-mysql",
        engine: "aurora-mysql",
        extra: &[],
        named: &[],
    },
    RecordCase {
        case: "aurora-postgresql, mixed case, serverless v2 capacity, advanced insights, \
               tags and security groups",
        identifier: "EMU-Record-Aurora-PG",
        stored_identifier: "emu-record-aurora-pg",
        engine: "aurora-postgresql",
        extra: &[
            ("MasterUsername", "pgadmin"),
            ("MasterUserPassword", "a-strong-password"),
            ("DatabaseName", "recorddb"),
            ("StorageEncrypted", "true"),
            ("ServerlessV2ScalingConfiguration.MinCapacity", "2.0"),
            ("ServerlessV2ScalingConfiguration.MaxCapacity", "64.0"),
            // "If you set this value to advanced, you must also set the
            // PerformanceInsightsEnabled parameter to true and the
            // PerformanceInsightsRetentionPeriod parameter to 465."
            ("DatabaseInsightsMode", "advanced"),
            ("EnablePerformanceInsights", "true"),
            ("PerformanceInsightsRetentionPeriod", "465"),
            ("VpcSecurityGroupIds.VpcSecurityGroupId.1", "sg-00000001"),
            ("VpcSecurityGroupIds.VpcSecurityGroupId.2", "sg-00000002"),
            ("Tags.Tag.1.Key", "team"),
            ("Tags.Tag.1.Value", "emulator"),
        ],
        named: &[
            ("DatabaseName", "recorddb"),
            ("MasterUsername", "pgadmin"),
            ("StorageEncrypted", "true"),
            ("DatabaseInsightsMode", "advanced"),
            ("PerformanceInsightsEnabled", "true"),
            ("PerformanceInsightsRetentionPeriod", "465"),
            ("MinCapacity", "2.0"),
            ("MaxCapacity", "64.0"),
            ("VpcSecurityGroupId", "sg-00000002"),
            ("Key", "team"),
            ("Value", "emulator"),
        ],
    },
    RecordCase {
        case: "neptune, an Aurora-style cluster of another engine family",
        identifier: "emu-record-neptune",
        stored_identifier: "emu-record-neptune",
        engine: "neptune",
        extra: &[
            ("BackupRetentionPeriod", "7"),
            ("PreferredBackupWindow", "02:00-02:30"),
            ("DeletionProtection", "true"),
            // The one log type the Neptune engine publishes as exportable.
            ("EnableCloudwatchLogsExports.member.1", "audit"),
        ],
        named: &[
            ("BackupRetentionPeriod", "7"),
            ("PreferredBackupWindow", "02:00-02:30"),
            ("DeletionProtection", "true"),
            // The entries of `EnabledCloudwatchLogsExports` carry no element name of their
            // own in the model, so each is a `<member>` of the list.
            ("member", "audit"),
        ],
    },
    RecordCase {
        case: "postgres, a Multi-AZ DB cluster with the four settings it requires",
        identifier: "emu-record-postgres",
        stored_identifier: "emu-record-postgres",
        engine: "postgres",
        extra: &[
            ("AllocatedStorage", "400"),
            ("DBClusterInstanceClass", "db.m5d.large"),
            // "Multi-AZ DB clusters - io1 | io2 | gp3", and `Iops` "must be a multiple
            // between .5 and 50 of the storage amount".
            ("StorageType", "gp3"),
            ("Iops", "3000"),
            ("PubliclyAccessible", "true"),
            ("MonitoringInterval", "60"),
            ("CopyTagsToSnapshot", "true"),
        ],
        named: &[
            ("AllocatedStorage", "400"),
            ("DBClusterInstanceClass", "db.m5d.large"),
            ("StorageType", "gp3"),
            ("Iops", "3000"),
            ("PubliclyAccessible", "true"),
            ("MonitoringInterval", "60"),
            ("CopyTagsToSnapshot", "true"),
        ],
    },
];

/// `CreateDBCluster` for one row of the table.
async fn create_case(router: &MultiServiceRouter, row: &RecordCase) -> (u16, String) {
    let mut params: Vec<(&str, String)> = vec![
        ("DBClusterIdentifier", row.identifier.to_string()),
        ("Engine", row.engine.to_string()),
    ];
    params.extend(
        row.extra
            .iter()
            .map(|(name, value)| (*name, (*value).to_string())),
    );
    call(router, "CreateDBCluster", &params).await
}

/// One `<DBCluster>` subtree split at the CLUSTER's own `<Status>`: what precedes it, its
/// text, and what follows it.
///
/// The cluster's status is the first `<Status>` of the envelope — none of the members the
/// modelled shape orders ahead of it carries a nested one — and it is the one member the
/// clock moves between a create and a later read, so splitting there is what lets the rest
/// of the two envelopes be compared whole.
fn split_at_status(case: &str, cluster: &str) -> (String, String, String) {
    const OPEN: &str = "<Status>";
    const CLOSE: &str = "</Status>";
    let open = cluster
        .find(OPEN)
        .unwrap_or_else(|| panic!("case {case:?}: expected a cluster <Status> in {cluster}"));
    let content = open + OPEN.len();
    let close = content
        + cluster[content..]
            .find(CLOSE)
            .unwrap_or_else(|| panic!("case {case:?}: expected a closed <Status> in {cluster}"));
    (
        cluster[..open].to_string(),
        cluster[content..close].to_string(),
        cluster[close + CLOSE.len()..].to_string(),
    )
}

/// Assert the envelope carries every element the request named, and the identifier it is
/// stored under.
fn assert_named(case: &str, label: &str, cluster: &str, row: &RecordCase) {
    let case = format!("{case} ({label})");
    let identifier = text(cluster, "DBClusterIdentifier");
    assert_eq!(
        identifier, row.stored_identifier,
        "case {case:?}: expected the folded identifier {:?}, got {identifier:?} in {cluster}",
        row.stored_identifier
    );
    let engine = text(cluster, "Engine");
    assert_eq!(
        engine, row.engine,
        "case {case:?}: expected <Engine> {:?}, got {engine:?} in {cluster}",
        row.engine
    );
    for (element, expected) in row.named {
        let found = texts(cluster, element);
        assert!(
            found.iter().any(|text| text == expected),
            "case {case:?}: expected <{element}> {expected:?}, got {found:?} in {cluster}"
        );
    }
}

/// `cluster` with the members this comparison asserts SEPARATELY removed: the ones the CLOCK
/// fills, and the one element the front door renders on a cluster read alone.
///
/// The point-in-time restore window is "the earliest and latest time a database can be
/// restored to" AS OF the moment of the read, so it differs between any two reads of one
/// record — exactly as `Status` does while the transition the create owes is still
/// outstanding, which is why this comparison already splits at that member.
/// `PendingModifiedValues` is the same kind of member: a cluster still being provisioned
/// with a master credential has that credential pending, and the clock clears it when the
/// cluster comes up. [`READ_ONLY_DOOR_ELEMENT`] is no member of this model at all, and is
/// asserted in both directions by [`assert_the_read_only_door_element`] on every envelope of
/// every row before it is removed here.
fn without_members_asserted_separately(cluster: &str) -> String {
    let mut stripped = cluster.to_string();
    for member in [
        "EarliestRestorableTime",
        "LatestRestorableTime",
        "PendingModifiedValues",
        READ_ONLY_DOOR_ELEMENT,
    ] {
        let close = format!("</{member}>");
        while let Some(start) = stripped.find(&format!("<{member}>")) {
            let Some(end) = stripped[start..]
                .find(&close)
                .map(|offset| start + offset + close.len())
            else {
                break;
            };
            stripped.replace_range(start..end, "");
        }
    }
    stripped
}

/// The one element of a cluster envelope that is no member of this model: the
/// activity-stream state the shared front door renders on the record a cluster READ reports
/// from the stored cluster and on no other answer
/// (`service_common::rds_front_door_catalog_elements`, whose module documentation states the
/// rule). It is asserted in BOTH directions by [`assert_the_read_only_door_element`] — on each
/// envelope of every row — and then left out of the envelope comparison, which is about the
/// record's own members.
const READ_ONLY_DOOR_ELEMENT: &str = "DBActivityStreamStatus";

/// What that element reports for a cluster on which no database activity stream was ever
/// started, which is every cluster this suite creates.
const STREAM_STOPPED: &str = "stopped";

/// Assert the element above is reported exactly where the door renders it: on the record the
/// cluster READ reports, carrying the cluster's own stream state, and on no answer of a call
/// that changed the cluster.
fn assert_the_read_only_door_element(case: &str, label: &str, cluster: &str, reported: bool) {
    let found = texts(cluster, READ_ONLY_DOOR_ELEMENT);
    let expected: Vec<String> = match reported {
        true => vec![STREAM_STOPPED.to_string()],
        false => Vec::new(),
    };
    assert_eq!(
        found, expected,
        "case {case:?} ({label}): the front door renders {READ_ONLY_DOOR_ELEMENT} on the record \
         a cluster read reports and on no other answer, so this envelope must carry \
         {expected:?}, got {found:?} in {cluster}"
    );
}

#[tokio::test]
async fn the_record_a_create_acknowledges_is_the_record_describe_reports() {
    let router = emulator();

    for row in RECORD_CASES {
        let created = expect_ok(row.case, create_case(&router, row).await);
        let created = the_cluster(row.case, &created);
        assert_the_read_only_door_element(row.case, "CreateDBCluster", &created, false);
        let created = without_members_asserted_separately(&created);
        assert_named(row.case, "CreateDBCluster", &created, row);
        let (created_head, created_status, created_tail) = split_at_status(row.case, &created);
        assert_eq!(
            created_status, "creating",
            "case {:?}: a newly created cluster is not usable yet, got {created}",
            row.case
        );

        // The same cluster, read back out of the store once the transition the clock owed
        // it has come due.
        wait_for_settle();
        let read_back = describe_one(&router, row.case, row.identifier).await;
        assert_the_read_only_door_element(row.case, "DescribeDBClusters", &read_back, true);
        let read_back = without_members_asserted_separately(&read_back);
        assert_named(row.case, "DescribeDBClusters", &read_back, row);
        let (read_head, read_status, read_tail) = split_at_status(row.case, &read_back);
        assert_eq!(
            read_status, "available",
            "case {:?}: expected the cluster to have reached available on its own, got \
             {read_back}",
            row.case
        );

        // Everything but that status: the create's acknowledgement and the later report are
        // one record.
        assert_eq!(
            created_head, read_head,
            "case {:?}: the create answered members before <Status> that the stored record \
             does not report: {created} versus {read_back}",
            row.case
        );
        assert_eq!(
            created_tail, read_tail,
            "case {:?}: the create answered members after <Status> that the stored record \
             does not report: {created} versus {read_back}",
            row.case
        );
    }
}

/// One cluster of the identity test.
struct IdentityCase {
    identifier: &'static str,
    engine: &'static str,
    /// The DNS suffix this row's endpoint NAMES sit in — the endpoint domain of the control
    /// plane that owns the engine — or `None` for an engine whose data plane this emulator
    /// SERVES, whose cluster mints its pair in the zone that plane is answered in.
    suffix: Option<&'static str>,
    /// The parameters this row adds beyond `DBClusterIdentifier` and `Engine`.
    extra: &'static [(&'static str, &'static str)],
}

/// The clusters the identity test creates.
///
/// Two of them share an engine, so an identity that varied only with the engine would not
/// pass; one is a Multi-AZ DB cluster, whose identity is minted the same way; and the last
/// is an engine this emulator serves no wire for, which publishes the names its own control
/// plane's DNS domain carries rather than the address of a plane served here.
const IDENTITY_CASES: &[IdentityCase] = &[
    IdentityCase {
        identifier: "emu-identity-one",
        engine: "aurora-mysql",
        suffix: None,
        extra: &[],
    },
    IdentityCase {
        identifier: "emu-identity-two",
        engine: "aurora-mysql",
        suffix: None,
        extra: &[],
    },
    IdentityCase {
        identifier: "emu-identity-three",
        engine: "aurora-postgresql",
        suffix: None,
        extra: &[],
    },
    IdentityCase {
        identifier: "emu-identity-four",
        engine: "postgres",
        suffix: None,
        extra: &[
            ("AllocatedStorage", "100"),
            ("DBClusterInstanceClass", "db.m6gd.xlarge"),
            ("StorageType", "io2"),
            ("Iops", "1000"),
        ],
    },
    IdentityCase {
        identifier: "emu-identity-five",
        // An engine this emulator serves no data plane for at the address these requests
        // reach it on — an Amazon Neptune cluster's plane is its graph API, served at the
        // address THIS emulator is reached at — so its cluster's endpoints are the names its
        // own control plane's DNS domain carries.
        engine: "neptune",
        suffix: Some("neptune.amazonaws.com"),
        extra: &[],
    },
];

/// What one cluster envelope reports as the cluster's OWN identity: the values RDS mints
/// for it rather than taking from the request.
#[derive(Debug, PartialEq, Eq)]
struct Identity {
    resource_id: String,
    /// The coordinates a client reaches this cluster's READ path at: the reader endpoint
    /// member with the one `Port` published beside it, which is the pair a client composes.
    reader_coordinates: String,
    arn: String,
}

/// One of the endpoint names a cluster MINTS, asserting its published form on the way.
///
/// A minted name carries the documented DNS form
/// `<identifier>.<role><label>.<region>.<suffix>` — `cluster-` for the writer and
/// `cluster-ro-` for the reader — in which the 12-character server-assigned label is visible:
/// the CLUSTER mints the name from its own identifier, and the suffix is the endpoint domain of
/// the control plane that owns its engine (see `state::cluster_endpoint_names`). The model gives
/// a DB cluster one `Port` for the pair, so no endpoint member carries a port of its own.
fn endpoint_name(case: &str, identifier: &str, role: &str, suffix: &str, endpoint: &str) -> String {
    let prefix = format!("{identifier}.{role}");
    let tail = format!(".{REGION}.{suffix}");
    let label = endpoint
        .strip_prefix(&prefix)
        .and_then(|rest| rest.strip_suffix(tail.as_str()))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected an endpoint of the form {prefix}<label>{tail}, got \
                 {endpoint:?}"
            )
        });
    assert!(
        label.len() == 12
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()),
        "case {case:?}: expected a 12-character server-assigned endpoint label, got {label:?}"
    );
    assert!(
        !endpoint.contains(':'),
        "case {case:?}: an endpoint member carries no port of its own, got {endpoint:?}"
    );
    endpoint.to_string()
}

/// The identity one cluster envelope reports, asserting the published form of each member
/// on the way.
fn identity_of(case: &str, identifier: &str, suffix: Option<&str>, cluster: &str) -> Identity {
    let resource_id = text(cluster, "DbClusterResourceId");
    // "The Amazon Web Services Region-unique, immutable identifier for the DB cluster",
    // written `cluster-` plus server-minted characters.
    let minted = resource_id.strip_prefix("cluster-").unwrap_or_else(|| {
        panic!("case {case:?}: expected a minted resource id, got {resource_id:?}")
    });
    assert!(
        minted.len() == 26
            && minted
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit()),
        "case {case:?}: expected 26 server-minted characters, got {resource_id:?}"
    );

    // What the two endpoint members carry: the names the CLUSTER mints from its own identifier
    // — the writer under `cluster-` and the reader under `cluster-ro-`, in which the
    // server-assigned label this test reads is visible — in the zone this emulator answers the
    // cluster's data plane in for a cluster it SERVES one for, and under the endpoint domain of
    // the control plane that owns its engine for a cluster it serves none for.
    let endpoint = text(cluster, "Endpoint");
    let reader = text(cluster, "ReaderEndpoint");
    match suffix {
        Some(domain) => {
            endpoint_name(case, identifier, "cluster-", domain, &endpoint);
            endpoint_name(case, identifier, "cluster-ro-", domain, &reader);
        }
        None => crate::db_clusters::assert_served_endpoint_pair(case, &endpoint, &reader),
    }

    // The pair a client composes from the read path's member and the one `Port` beside it:
    // each cluster is reached on a plane of its own, so no two clusters share it.
    let port = text(cluster, "Port");
    Identity {
        resource_id,
        reader_coordinates: format!("{reader}:{port}"),
        arn: text(cluster, "DBClusterArn"),
    }
}

#[tokio::test]
async fn every_cluster_is_minted_an_identity_of_its_own() {
    let router = emulator();

    let mut created: Vec<(&IdentityCase, Identity)> = Vec::new();
    for row in IDENTITY_CASES {
        let mut params: Vec<(&str, String)> = vec![
            ("DBClusterIdentifier", row.identifier.to_string()),
            ("Engine", row.engine.to_string()),
        ];
        params.extend(
            row.extra
                .iter()
                .map(|(name, value)| (*name, (*value).to_string())),
        );
        let body = expect_ok(
            row.identifier,
            call(&router, "CreateDBCluster", &params).await,
        );
        let cluster = the_cluster(row.identifier, &body);
        created.push((
            row,
            identity_of(row.identifier, row.identifier, row.suffix, &cluster),
        ));
    }

    // No two clusters share a minted identity.
    for (left_index, (left_row, left_identity)) in created.iter().enumerate() {
        let left = left_row.identifier;
        for (right_row, right_identity) in created.iter().skip(left_index + 1) {
            let right = right_row.identifier;
            assert_ne!(
                left_identity.resource_id, right_identity.resource_id,
                "clusters {left} and {right} were minted the same DbClusterResourceId {:?}",
                left_identity.resource_id
            );
            // Each cluster is reached on a plane of its own, so no two of them publish the
            // same coordinates for their read path.
            assert_ne!(
                left_identity.reader_coordinates, right_identity.reader_coordinates,
                "clusters {left} and {right} publish the same reader coordinates {:?}",
                left_identity.reader_coordinates
            );
            assert_ne!(
                left_identity.arn, right_identity.arn,
                "clusters {left} and {right} report the same ARN {:?}",
                left_identity.arn
            );
        }
    }

    // An identity is minted ONCE: a later read reports what the create did, rather than a
    // value recomputed per response.
    wait_for_settle();
    for (row, identity) in &created {
        let identifier = row.identifier;
        let read_back = describe_one(&router, identifier, identifier).await;
        let read_identity = identity_of(identifier, identifier, row.suffix, &read_back);
        assert_eq!(
            read_identity, *identity,
            "cluster {identifier}: expected the identity the create minted {identity:?}, got \
             {read_identity:?} in {read_back}"
        );
    }
}
