// SPDX-License-Identifier: CC0-1.0

//! How `ApplyPendingMaintenanceAction` reports a `ResourceIdentifier` that resolves to nothing,
//! driven end to end over the awsQuery wire.
//!
//! RULE: `ResourceIdentifier` is judged as a parameter VALUE, so which resource TYPE the value
//! names moves nothing.
//!
//! * A value that ADDRESSES ONE OF THE RESOURCES THAT CARRY PENDING MAINTENANCE ACTIONS — an ARN
//!   of this service whose resource type is `cluster` or `db`
//!   (`arn:aws:rds:<region>:<account>:cluster:<identifier>`) — but names a cluster or an instance
//!   this service holds nothing under is refused like any other unresolvable value: the Query
//!   API's `InvalidParameterValue` (HTTP 400) and the fixed text `Unknown resource: ` followed by
//!   the whole ARN, never the resource IDENTIFIER inside it, and never the operation's modelled
//!   `ResourceNotFoundFault` (`smithy_query(query="operation",
//!   operation="ApplyPendingMaintenanceAction")` lists it at HTTP 404 with awsQuery code
//!   `ResourceNotFoundFault`, "The specified resource ID was not found.").
//! * EVERY OTHER value that names no resource of the account — an ARN of a resource type that
//!   carries no maintenance action, another vendor's ARN, a value that is no ARN at all — earns
//!   that same refusal: `InvalidParameterValue` (HTTP 400) and `Unknown resource: ` followed by the
//!   value the member carried, WHOLE.
//!
//! The rows span what the rule generalises over: the resource type the value names, and — for
//! the cluster half — the ARN's region, account and partition, the identifier's length at the
//! bound `DBClusterIdentifier` publishes and one character past it, its case, a near-miss of a
//! stored cluster, and a stored DB INSTANCE's identifier spelled under the cluster resource type.
//! The contrast is each stored resource's own ARN, which is SERVED, and the store itself, which a
//! refusal leaves exactly as it was — so the rows are about the value and not about the call.
//!
//! Every call goes over the wire through the harness `db_instances.rs` keeps, and the cluster and
//! instance the controls resolve against are stood up through the same implemented operations a
//! client would use.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_cluster_subject_operations::{cluster_arn, create_available_cluster};
use crate::db_instances::{
    call, emulator, expect_error, expect_ok, text, texts, wait_for_settle, REGION,
};
use crate::maintenance_action_absent_resource::{
    apply, ACCOUNT, INVALID_PARAMETER_VALUE, UNKNOWN_RESOURCE,
};

/// The code the operation's modelled not-found fault renders with, written out here rather than
/// read off the crate under test: no row may be answered with it, because a miss on this member is
/// a parameter refusal.
const RESOURCE_NOT_FOUND_FAULT: &str = "ResourceNotFoundFault";

/// The cluster and the instance this suite stands up, so every row is answered about the value it
/// carries rather than because the account holds nothing of that kind.
const STORED_CLUSTER: &str = "emu-maint-cluster-stored";
const STORED_INSTANCE: &str = "emu-maint-cluster-instance";

/// The longest identifier `CreateDBCluster` documents for a DB cluster: 1–63 letters, digits or
/// hyphens (`smithy_query(query="doc",shape="CreateDBClusterMessage",
/// member="DBClusterIdentifier")`).
const MAX_IDENTIFIER_LEN: usize = 63;

/// An identifier of `length` characters that no row ever creates a cluster for.
fn identifier_of_length(length: usize) -> String {
    let mut identifier = String::from("c");
    while identifier.len() < length {
        identifier.push('x');
    }
    identifier
}

/// A `cluster` ARN of this service in another region, account or partition.
fn foreign_cluster_arn(partition: &str, region: &str, account: &str, identifier: &str) -> String {
    format!("arn:{partition}:rds:{region}:{account}:cluster:{identifier}")
}

/// Stand up one available cluster and one available instance.
async fn seed(router: &MultiServiceRouter) {
    create_available_cluster(router, STORED_CLUSTER, "aurora-postgresql", &[]).await;
    expect_ok(
        "the instance the controls resolve against",
        call(
            router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", STORED_INSTANCE),
                ("Engine", "postgres"),
                ("DBInstanceClass", "db.t3.micro"),
            ],
        )
        .await,
    );
    wait_for_settle();
}

/// RULE, the cluster and instance half: a value addressing a DB cluster or a DB instance this
/// service holds nothing under is the same parameter refusal, echoing the whole ARN.
#[tokio::test]
async fn a_maintained_resource_arn_that_names_nothing_is_the_parameter_refusal() {
    let router = emulator();
    seed(&router).await;

    let longest = identifier_of_length(MAX_IDENTIFIER_LEN);
    let past_the_bound = identifier_of_length(MAX_IDENTIFIER_LEN + 1);
    // (case, the value the request carries, the cluster identifier the message must name)
    let rows: Vec<(&str, String, String)> = vec![
        (
            "a cluster ARN for a cluster that was never created",
            cluster_arn("emu-maint-cluster-absent"),
            "emu-maint-cluster-absent".to_string(),
        ),
        (
            "a near-miss of the stored cluster",
            cluster_arn(&format!("{STORED_CLUSTER}-2")),
            format!("{STORED_CLUSTER}-2"),
        ),
        (
            "the stored cluster's identifier differing only in case",
            cluster_arn(&STORED_CLUSTER.to_ascii_uppercase()),
            STORED_CLUSTER.to_ascii_uppercase(),
        ),
        (
            "a one-character identifier",
            cluster_arn("c"),
            "c".to_string(),
        ),
        (
            "an identifier as long as the member admits",
            cluster_arn(&longest),
            longest.clone(),
        ),
        (
            "an identifier one character past that bound",
            cluster_arn(&past_the_bound),
            past_the_bound.clone(),
        ),
        (
            "the stored cluster's ARN in another region",
            foreign_cluster_arn("aws", "eu-west-1", ACCOUNT, STORED_CLUSTER),
            STORED_CLUSTER.to_string(),
        ),
        (
            "the stored cluster's ARN in another account",
            foreign_cluster_arn("aws", REGION, "210987654321", STORED_CLUSTER),
            STORED_CLUSTER.to_string(),
        ),
        (
            "a cluster ARN in the China partition",
            foreign_cluster_arn("aws-cn", "cn-north-1", ACCOUNT, "emu-maint-cluster-cn"),
            "emu-maint-cluster-cn".to_string(),
        ),
        (
            "a cluster ARN in a GovCloud partition",
            foreign_cluster_arn(
                "aws-us-gov",
                "us-gov-west-1",
                ACCOUNT,
                "emu-maint-cluster-gov",
            ),
            "emu-maint-cluster-gov".to_string(),
        ),
        (
            "the stored DB instance's identifier under the cluster resource type",
            cluster_arn(STORED_INSTANCE),
            STORED_INSTANCE.to_string(),
        ),
        (
            "a DB instance ARN for an instance that was never created",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:emu-maint-cluster-absent-db"),
            "emu-maint-cluster-absent-db".to_string(),
        ),
        (
            "the stored cluster's identifier under the DB instance resource type",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{STORED_CLUSTER}"),
            STORED_CLUSTER.to_string(),
        ),
    ];

    for (case, resource, identifier) in &rows {
        let body = expect_error(
            case,
            apply(&router, resource).await,
            400,
            INVALID_PARAMETER_VALUE,
        );
        let message = text(&body, "Message");
        assert_eq!(
            message,
            format!("{UNKNOWN_RESOURCE}{resource}"),
            "case {case:?}: expected the refusal to echo {resource:?} whole, got {message:?}"
        );
        // The second half of the rule: the value the caller has to correct is the whole ARN, so
        // the sentence must not shrink to the resource identifier inside it.
        assert_ne!(
            message,
            format!("{UNKNOWN_RESOURCE}{identifier}"),
            "case {case:?}: expected the whole value and not the identifier {identifier:?}, got \
             {message:?}"
        );
        assert!(
            !body.contains(RESOURCE_NOT_FOUND_FAULT),
            "case {case:?}: expected the parameter refusal and not the modelled not-found fault, \
             got {body}"
        );
        // The awsQuery envelope types a client error `Sender`, and names the one request it
        // answers.
        assert_eq!(
            text(&body, "Type"),
            "Sender",
            "case {case:?}: expected a Sender fault, got {body}"
        );
        assert!(
            !text(&body, "RequestId").is_empty(),
            "case {case:?}: expected the error envelope to carry a RequestId, got {body}"
        );
    }

    // Every refusal above was a refusal: the store still holds exactly the cluster and the
    // instance this suite created.
    let clusters = expect_ok(
        "the clusters the account holds after the reports",
        call(&router, "DescribeDBClusters", &[("", ""); 0]).await,
    );
    assert_eq!(
        texts(&clusters, "DBClusterIdentifier"),
        vec![STORED_CLUSTER.to_string()],
        "a refused maintenance action must store nothing, got {clusters}"
    );

    // The control: each stored resource's own ARN resolves and is answered with its own
    // pending-action report.
    for (case, resource) in [
        ("the stored cluster's ARN", cluster_arn(STORED_CLUSTER)),
        (
            "the stored instance's ARN",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{STORED_INSTANCE}"),
        ),
    ] {
        let served = expect_ok(case, apply(&router, &resource).await);
        assert_eq!(
            text(&served, "ResourceIdentifier"),
            resource,
            "case {case:?}: expected the report to name the resolved resource, got {served}"
        );
    }
}

/// RULE, the other half: a value that addresses neither a DB cluster nor a DB instance is the
/// same parameter refusal, echoing the value whole — so the refusal above follows from the value
/// resolving to nothing and not from the resource type it names.
#[tokio::test]
async fn a_value_that_addresses_no_maintained_resource_is_the_same_parameter_refusal() {
    let router = emulator();
    seed(&router).await;

    // (case, the value the request carries)
    let rows: Vec<(&str, String)> = vec![
        (
            "a DB cluster snapshot ARN, a type whose prefix the cluster type is",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster-snapshot:emu-maint-cluster-cs"),
        ),
        (
            "a cluster ARN with no identifier after its resource type",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster:"),
        ),
        (
            "a cluster resource field carrying no identifier at all",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster"),
        ),
        (
            "a cluster ARN whose account field is not an account id",
            format!("arn:aws:rds:{REGION}:not-an-account:cluster:emu-maint-cluster-acct"),
        ),
        (
            "another vendor's cluster ARN",
            format!("arn:aws:redshift:{REGION}:{ACCOUNT}:cluster:emu-maint-cluster-other"),
        ),
        (
            "the stored cluster's bare identifier, which is no ARN",
            STORED_CLUSTER.to_string(),
        ),
        ("a value of no identifier shape at all", "?".to_string()),
    ];

    for (case, resource) in &rows {
        let body = expect_error(
            case,
            apply(&router, resource).await,
            400,
            INVALID_PARAMETER_VALUE,
        );
        let message = text(&body, "Message");
        assert_eq!(
            message,
            format!("{UNKNOWN_RESOURCE}{resource}"),
            "case {case:?}: expected the refusal to echo {resource:?} whole, got {message:?}"
        );
        assert_eq!(
            text(&body, "Type"),
            "Sender",
            "case {case:?}: expected a Sender fault, got {body}"
        );
    }
}
