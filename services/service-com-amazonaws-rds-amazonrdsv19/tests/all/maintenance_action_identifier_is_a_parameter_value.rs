// SPDX-License-Identifier: CC0-1.0

//! That `ApplyPendingMaintenanceAction` judges its `ResourceIdentifier` as a PARAMETER VALUE,
//! driven end to end over the awsQuery wire.
//!
//! RULE: the operation reads `ResourceIdentifier` ("The RDS Amazon Resource Name (ARN) of the
//! resource that the pending maintenance action applies to",
//! `smithy_query(query="doc",shape="ApplyPendingMaintenanceActionMessage",
//! member="ResourceIdentifier")`) as a value to validate rather than as a resource to resolve, so
//! ONE answer covers every value that resolves to no resource of the endpoint the request reached:
//! HTTP 400 with the Query API's `InvalidParameterValue` and the message `Unknown resource: `
//! followed by the value the member carried, whole and in the caller's own spelling. The resource
//! TYPE the value names moves nothing, and neither does its Region, account or partition: the
//! operation's modelled `ResourceNotFoundFault`
//! (`smithy_query(query="operation",operation="ApplyPendingMaintenanceAction")` lists it at
//! httpError 404, awsQueryError code `ResourceNotFoundFault`) is not the class a miss on this
//! member belongs to.
//!
//! The first test spans the rule over the ARN RESOURCE TYPES Amazon RDS publishes for its own
//! resources — the `db` instance ARN of the request's own Region and account that the recorded
//! miss carries is one row among them — and over the fields around the type (partition, Region,
//! account) and the forms that are no ARN of this service at all. The second test holds the value
//! fixed and varies everything around the call: what the store holds, how often the call is
//! repeated, and whether a resolving value is still served afterwards.
//!
//! Every call goes over the wire through the harness `db_instances.rs` keeps, and the resources
//! the controls resolve against are stood up through the same implemented operations a client
//! would use.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_cluster_subject_operations::{cluster_arn, create_available_cluster};
use crate::db_instances::{
    call, emulator, expect_error, expect_ok, text, texts, wait_for_settle, REGION,
};
use crate::maintenance_action_absent_resource::{
    apply, ACCOUNT, INVALID_PARAMETER_VALUE, UNKNOWN_RESOURCE,
};

/// The code the operation's modelled not-found fault renders with. No row may be answered with
/// it: a `ResourceIdentifier` that resolves to nothing is a parameter refusal.
const RESOURCE_NOT_FOUND_FAULT: &str = "ResourceNotFoundFault";

/// The DB instance and the DB cluster this suite stands up, so every row is answered for the
/// value it carries rather than because the account holds nothing at all.
const STORED_INSTANCE: &str = "emu-maint-value-instance";
const STORED_CLUSTER: &str = "emu-maint-value-cluster";

/// The resource types Amazon RDS puts in the ARNs of its own resources, as "Constructing an ARN
/// for Amazon RDS" publishes them — the DB instance (`db`) and DB cluster (`cluster`) this
/// operation reports actions for among them, each asked for here under an identifier nothing
/// creates.
const RDS_ARN_RESOURCE_TYPES: [&str; 12] = [
    "cluster",
    "cluster-endpoint",
    "cluster-pg",
    "cluster-snapshot",
    "db",
    "db-proxy",
    "es",
    "og",
    "pg",
    "ri",
    "secgrp",
    "snapshot",
];

/// Assert the one refusal for `resource`: the status, the code, the whole sentence, that the
/// sentence did not shrink to some field parsed out of the value, and that the modelled not-found
/// fault is nowhere in the envelope.
async fn expect_unknown_resource(router: &MultiServiceRouter, case: &str, resource: &str) {
    let body = expect_error(
        case,
        apply(router, resource).await,
        400,
        INVALID_PARAMETER_VALUE,
    );
    let message = text(&body, "Message");
    let expected = format!("{UNKNOWN_RESOURCE}{resource}");
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
    if let Some((_, last_field)) = resource.rsplit_once(':') {
        assert_ne!(
            message,
            format!("{UNKNOWN_RESOURCE}{last_field}"),
            "case {case:?}: expected the whole value and not the field {last_field:?} inside it, \
             got {message:?}"
        );
    }
    assert!(
        !body.contains(RESOURCE_NOT_FOUND_FAULT),
        "case {case:?}: expected the parameter refusal and not the modelled not-found fault, got \
         {body}"
    );
    assert_eq!(
        text(&body, "Type"),
        "Sender",
        "case {case:?}: expected a Sender fault, got {body}"
    );
}

/// Stand up one available DB cluster and one available DB instance.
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

/// RULE: every value that resolves to nothing earns the one parameter refusal, whatever resource
/// type its ARN names and whatever surrounds that type.
#[tokio::test]
async fn every_unresolvable_resource_identifier_is_one_parameter_refusal() {
    let router = emulator();
    seed(&router).await;

    // One identifier, asked for under every resource type an RDS ARN can carry: the two this
    // operation reports actions for and the ten that carry none are all the same refusal.
    for resource_type in RDS_ARN_RESOURCE_TYPES {
        let case = format!("an ARN of resource type {resource_type} naming nothing");
        let resource =
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:{resource_type}:emu-maint-value-absent");
        expect_unknown_resource(&router, &case, &resource).await;
    }

    // The fields AROUND the resource type, over the two types this operation does report for:
    // another Region, another account, another partition, an identifier at each end of the
    // length a DB identifier admits ("1 to 63 letters, numbers, or hyphens",
    // `smithy_query(query="doc",shape="CreateDBInstanceMessage",member="DBInstanceIdentifier")`)
    // and one character past it, a near-miss of a stored resource and a stored resource's own
    // identifier under the other type.
    let longest = format!("e{}", "m".repeat(62));
    let past_the_bound = format!("e{}", "m".repeat(63));
    let mut rows: Vec<(String, String)> = Vec::new();
    for resource_type in ["db", "cluster"] {
        for (field, resource) in [
            (
                "another Region".to_string(),
                format!("arn:aws:rds:eu-west-1:{ACCOUNT}:{resource_type}:emu-maint-value-absent"),
            ),
            (
                "another account".to_string(),
                format!(
                    "arn:aws:rds:{REGION}:210987654321:{resource_type}:emu-maint-value-absent"
                ),
            ),
            (
                "the China partition".to_string(),
                format!("arn:aws-cn:rds:cn-north-1:{ACCOUNT}:{resource_type}:emu-maint-value-cn"),
            ),
            (
                "a GovCloud partition".to_string(),
                format!(
                    "arn:aws-us-gov:rds:us-gov-west-1:{ACCOUNT}:{resource_type}:emu-maint-value-gov"
                ),
            ),
            (
                "a one-character identifier".to_string(),
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:{resource_type}:e"),
            ),
            (
                "an identifier as long as the member admits".to_string(),
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:{resource_type}:{longest}"),
            ),
            (
                "an identifier one character past that bound".to_string(),
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:{resource_type}:{past_the_bound}"),
            ),
            (
                "a near-miss of the stored instance".to_string(),
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:{resource_type}:{STORED_INSTANCE}-2"),
            ),
            (
                "the stored cluster's identifier".to_string(),
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:{resource_type}:{STORED_CLUSTER}"),
            ),
            (
                "the stored instance's identifier".to_string(),
                format!("arn:aws:rds:{REGION}:{ACCOUNT}:{resource_type}:{STORED_INSTANCE}"),
            ),
            (
                "an upper-case spelling of the stored instance".to_string(),
                format!(
                    "arn:aws:rds:{REGION}:{ACCOUNT}:{resource_type}:{}",
                    STORED_INSTANCE.to_ascii_uppercase()
                ),
            ),
        ] {
            // The one pair that DOES resolve is the control at the end of this test, not a row.
            if resource == format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{STORED_INSTANCE}")
                || resource == format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster:{STORED_CLUSTER}")
            {
                continue;
            }
            rows.push((format!("a {resource_type} ARN with {field}"), resource));
        }
    }
    // And the forms that are no ARN of this service at all.
    rows.extend([
        (
            "another vendor's ARN".to_string(),
            format!("arn:aws:ec2:{REGION}:{ACCOUNT}:instance:i-0a1b2c3d4e5f60718"),
        ),
        (
            "an ARN with no identifier after its resource type".to_string(),
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:"),
        ),
        (
            "the stored instance's bare identifier, which is no ARN".to_string(),
            STORED_INSTANCE.to_string(),
        ),
        (
            "the stored cluster's bare identifier, which is no ARN".to_string(),
            STORED_CLUSTER.to_string(),
        ),
        (
            "a value of no identifier shape at all".to_string(),
            "not-an-rds-resource?".to_string(),
        ),
    ]);

    for (case, resource) in &rows {
        expect_unknown_resource(&router, case, resource).await;
    }

    // The controls: each stored resource's own ARN resolves and is answered with its own
    // pending-action report, so the rows above are about the value and not about the call.
    for (case, resource) in [
        (
            "the stored instance's ARN",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{STORED_INSTANCE}"),
        ),
        ("the stored cluster's ARN", cluster_arn(STORED_CLUSTER)),
    ] {
        let served = expect_ok(case, apply(&router, &resource).await);
        assert_eq!(
            text(&served, "ResourceIdentifier"),
            resource,
            "case {case:?}: expected the report to name the resolved resource, got {served}"
        );
    }
}

/// RULE, held against everything around the call: the refusal depends on the value alone, and it
/// is a refusal — nothing it names comes into existence.
#[tokio::test]
async fn the_refusal_depends_on_the_value_alone_and_creates_nothing() {
    let router = emulator();
    let absent = format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:emu-maint-value-probe");

    // An EMPTY store: the answer is already the one the value earns.
    expect_unknown_resource(&router, "an empty store", &absent).await;
    // Asked again, the same answer: a refused call leaves nothing a later call could resolve.
    expect_unknown_resource(&router, "the same call a second time", &absent).await;

    // Now the account holds resources of both kinds, none of them the one the value names.
    seed(&router).await;
    expect_unknown_resource(&router, "a store holding other resources", &absent).await;
    expect_unknown_resource(&router, "that store, asked again", &absent).await;

    // Every refusal was a refusal: the store still holds exactly the instance the seed created,
    // and the identifier the value carried resolves to no DB instance.
    let page = expect_ok(
        "the instances the account holds after the refusals",
        call(&router, "DescribeDBInstances", &[("", ""); 0]).await,
    );
    assert_eq!(
        texts(&page, "DBInstanceIdentifier"),
        vec![STORED_INSTANCE.to_string()],
        "a refused maintenance action must store nothing, got {page}"
    );
    expect_error(
        "describe the instance the refusals named",
        call(
            &router,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", "emu-maint-value-probe")],
        )
        .await,
        404,
        "DBInstanceNotFound",
    );

    // And a value that DOES resolve is served in the same emulator, so the refusals above are
    // about the value and not about the call.
    let resolved = expect_ok(
        "the stored instance's own ARN",
        apply(
            &router,
            &format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{STORED_INSTANCE}"),
        )
        .await,
    );
    assert_eq!(
        text(&resolved, "ResourceIdentifier"),
        format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{STORED_INSTANCE}"),
        "expected the report to name the resolved resource, got {resolved}"
    );
}
