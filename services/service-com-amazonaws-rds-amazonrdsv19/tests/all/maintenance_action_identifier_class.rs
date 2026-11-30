// SPDX-License-Identifier: CC0-1.0

//! Which error CLASS `ApplyPendingMaintenanceAction` answers an unresolvable
//! `ResourceIdentifier` with, driven end to end over the awsQuery wire.
//!
//! RULE: Amazon RDS judges `ResourceIdentifier` as a PARAMETER VALUE rather than resolving it as
//! a resource, so a value that names no resource of the account earns ONE answer — HTTP 400 with
//! the Query API's `InvalidParameterValue` and the fixed text `Unknown resource: ` followed by
//! the value the member carried, WHOLE — whatever kind of resource that value names. The kind is
//! what this suite varies, because the kind is what must NOT change the answer: the operation's
//! own modelled `ResourceNotFoundFault` (`smithy_query(query="operation",
//! operation="ApplyPendingMaintenanceAction")` lists it at HTTP 404) answers no such value, not
//! even for the `db` and `cluster` ARNs of the two resources that carry pending maintenance
//! actions.
//!
//! The rows differ along what the rule generalises over: the ARN resource type (`db`, `cluster`
//! and the types that carry no maintenance action), the partition, region and account the ARN
//! names, the form of the value (an ARN, a bare identifier, a value that is no identifier at
//! all), and whether the account holds a resource of that kind at all. The contrast is the
//! stored resources' own ARNs, which are SERVED — so the rows above are about the value and not
//! about the call.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_cluster_subject_operations::{cluster_arn, create_available_cluster};
use crate::db_instances::{call, emulator, expect_error, expect_ok, text, wait_for_settle, REGION};

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// The code and the fixed half of the sentence an unresolvable identifier earns, written out
/// here rather than read off the crate under test.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";
const UNKNOWN_RESOURCE: &str = "Unknown resource: ";

/// The DB instance and the DB cluster this suite stands up, so every row below is answered for
/// the value it carries rather than because the account holds nothing of that kind.
const STORED_INSTANCE: &str = "emu-maint-class-instance";
const STORED_CLUSTER: &str = "emu-maint-class-cluster";

/// The ARN a stored DB instance of [`REGION`] reports for itself.
fn instance_arn(identifier: &str) -> String {
    format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{identifier}")
}

/// `ApplyPendingMaintenanceAction` over `resource`, with one documented action and opt-in
/// pairing, so nothing but the identifier can decide the answer.
async fn apply(router: &MultiServiceRouter, resource: &str) -> (u16, String) {
    call(
        router,
        "ApplyPendingMaintenanceAction",
        &[
            ("ResourceIdentifier", resource),
            ("ApplyAction", "system-update"),
            ("OptInType", "immediate"),
        ],
    )
    .await
}

/// RULE: every value that names no resource of the account is refused as the value it carried,
/// at HTTP 400 with `InvalidParameterValue`, whatever kind of resource it names.
#[tokio::test]
async fn an_unresolvable_identifier_is_one_parameter_refusal_whatever_kind_it_names() {
    let router = emulator();
    create_available_cluster(&router, STORED_CLUSTER, "aurora-postgresql", &[]).await;
    expect_ok(
        "the instance the control resolves against",
        call(
            &router,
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

    // (case, the value the request carries)
    let rows: Vec<(&str, String)> = vec![
        (
            "a DB instance ARN for an instance that was never created",
            instance_arn("emu-maint-class-absent"),
        ),
        (
            "a DB cluster ARN for a cluster that was never created",
            cluster_arn("emu-maint-class-absent-cluster"),
        ),
        (
            "the stored instance's ARN in another region",
            format!("arn:aws:rds:eu-west-1:{ACCOUNT}:db:{STORED_INSTANCE}"),
        ),
        (
            "the stored cluster's ARN in another account",
            format!("arn:aws:rds:{REGION}:210987654321:cluster:{STORED_CLUSTER}"),
        ),
        (
            "a DB instance ARN in the China partition",
            format!("arn:aws-cn:rds:cn-north-1:{ACCOUNT}:db:emu-maint-class-cn"),
        ),
        (
            "the stored instance's identifier under the cluster resource type",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster:{STORED_INSTANCE}"),
        ),
        (
            "a DB snapshot ARN, a resource type that carries no maintenance action",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:emu-maint-class-snap"),
        ),
        (
            "another vendor's ARN",
            format!("arn:aws:ec2:{REGION}:{ACCOUNT}:instance:i-0a1b2c3d4e5f60718"),
        ),
        (
            "the stored instance's bare identifier, which is no ARN",
            STORED_INSTANCE.to_string(),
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

    // The contrast: each stored resource's own ARN is served with its own pending-action
    // report, so the refusals above follow from the value and not from the call.
    for (case, resource) in [
        ("the stored instance's ARN", instance_arn(STORED_INSTANCE)),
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
