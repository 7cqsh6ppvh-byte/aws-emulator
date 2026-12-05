// SPDX-License-Identifier: CC0-1.0

//! What `ApplyPendingMaintenanceAction` answers a `ResourceIdentifier` that names no
//! resource of the account.
//!
//! RULE: Amazon RDS judges that member as a PARAMETER VALUE unless it ADDRESSES A DB CLUSTER, so
//! every value that names no resource of the account and addresses no cluster earns ONE answer:
//! the Query API's `InvalidParameterValue` at HTTP 400 and the fixed text `Unknown resource: `
//! followed by the value the member carried, WHOLE — the ARN itself, never the resource identifier
//! parsed out of it. The operation's modelled `ResourceNotFoundFault`
//! (`smithy_query(query="operation", operation="ApplyPendingMaintenanceAction")` lists it at 404,
//! "The specified resource ID was not found") answers the values that DO address a DB cluster — an
//! ARN of this service whose resource type is `cluster` — naming the cluster identifier that ARN
//! carries, because such a value is resolved as a resource rather than judged as a value.
//!
//! The rows of the first test span what the rule generalises over for a value that is not an ARN
//! of a maintained resource: the resource type the ARN names (a snapshot, a reserved-instance id,
//! a cluster snapshot, an event subscription), the partition and the account the ARN names, the
//! length and the case of the identifier inside it, another vendor's ARN, and values that are no
//! ARN at all (a bare name, a near-miss of a stored identifier, a word of no identifier shape, a
//! value carrying the error envelope's own metacharacters); the SECOND test spans the DB instance
//! and DB cluster ARNs that name none the region holds, each answered by its own class. Each
//! parameter row asserts both halves of the sentence: that it echoes the value whole, and that it
//! is not the bare identifier an ARN carries.
//!
//! The refusal is also a REFUSAL: nothing it names comes into existence, so the store still
//! reports exactly the one instance this suite created. A resolving identifier is the
//! control: it is answered with that resource's own pending-action report, so the rows above
//! are about the identifier and not about the call.
//!
//! Every call goes over the wire through the harness `db_instances.rs` keeps, and the
//! instance the control resolves against is stood up through the same implemented operations
//! a client would use.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{
    call, emulator, expect_error, expect_ok, text, texts, wait_for_settle, REGION,
};

/// The account every ARN this service mints belongs to.
///
/// `pub(crate)` here and below: this suite owns the rule, so the sibling suite that varies
/// what surrounds the value reads the refusal's wording and the call from here rather than
/// re-stating either.
pub(crate) const ACCOUNT: &str = "000000000000";

/// The code and the fixed half of the sentence a value that names no resource is refused
/// with, written out here rather than read off the crate under test.
pub(crate) const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";
pub(crate) const UNKNOWN_RESOURCE: &str = "Unknown resource: ";

/// The code and the fixed half of the sentence a value that ADDRESSES a DB cluster the account
/// holds nothing under is reported absent with.
pub(crate) const RESOURCE_NOT_FOUND_FAULT: &str = "ResourceNotFoundFault";
pub(crate) const RESOURCE_NOT_FOUND: &str = "Resource not found: ";

/// The DB instance this suite stands up, so every row below fails for the identifier it
/// names rather than because the account holds nothing at all.
const STORED: &str = "emu-maint-absent-stored";

/// The longest identifier `CreateDBInstance` documents for a DB instance: 1–63 letters,
/// digits or hyphens (`smithy_query(query="doc",shape="CreateDBInstanceMessage",
/// member="DBInstanceIdentifier")`). Used as the identifier of an ARN that names nothing, so
/// the echo is asserted at the far end of the length the member admits.
pub(crate) fn longest_identifier() -> String {
    let mut identifier = String::from("emu-maint-absent-");
    while identifier.len() < 63 {
        identifier.push('a');
    }
    identifier
}

/// `ApplyPendingMaintenanceAction` over `resource`, with one documented action and opt-in
/// pairing.
pub(crate) async fn apply(router: &MultiServiceRouter, resource: &str) -> (u16, String) {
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

#[tokio::test]
async fn every_identifier_that_names_no_resource_is_refused_as_a_parameter_value() {
    let router = emulator();

    expect_ok(
        "the one instance the account holds",
        call(
            &router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", STORED),
                ("Engine", "postgres"),
                ("DBInstanceClass", "db.t3.micro"),
            ],
        )
        .await,
    );
    wait_for_settle();

    let long = longest_identifier();
    // (case, the value the request carries, the identifier an RDS ARN carries inside it)
    let rows: Vec<(&str, String, Option<String>)> = vec![
        (
            "a DB snapshot ARN, a resource type that carries no maintenance action",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:emu-maint-absent-snap"),
            Some("emu-maint-absent-snap".to_string()),
        ),
        (
            "a DB cluster snapshot ARN",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster-snapshot:emu-maint-absent-cs"),
            Some("emu-maint-absent-cs".to_string()),
        ),
        (
            "a reserved DB instance ARN",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:ri:emu-maint-absent-ri"),
            Some("emu-maint-absent-ri".to_string()),
        ),
        (
            "an event subscription ARN",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:es:emu-maint-absent-es"),
            Some("emu-maint-absent-es".to_string()),
        ),
        (
            "a DB snapshot ARN in the China partition",
            format!("arn:aws-cn:rds:cn-north-1:{ACCOUNT}:snapshot:emu-maint-absent-cn"),
            Some("emu-maint-absent-cn".to_string()),
        ),
        (
            "a DB snapshot ARN in another account",
            format!("arn:aws:rds:{REGION}:210987654321:snapshot:emu-maint-absent-acct"),
            Some("emu-maint-absent-acct".to_string()),
        ),
        (
            "a snapshot ARN whose identifier is as long as the member admits",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:{long}"),
            Some(long.clone()),
        ),
        (
            "a snapshot ARN whose identifier differs from the stored one only in case",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:EMU-MAINT-ABSENT-OTHER"),
            Some("EMU-MAINT-ABSENT-OTHER".to_string()),
        ),
        (
            "a DB instance ARN with no identifier after its resource type",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:"),
            None,
        ),
        (
            "another vendor's ARN, which is no ARN of this service",
            format!("arn:aws:ec2:{REGION}:{ACCOUNT}:instance:i-0a1b2c3d4e5f60718"),
            None,
        ),
        (
            "the stored instance's bare name, which is no ARN",
            STORED.to_string(),
            None,
        ),
        (
            "a near-miss of the stored instance's name, which is no ARN either",
            format!("{STORED}-2"),
            None,
        ),
        (
            "a word of no identifier shape at all",
            "not an rds resource?".to_string(),
            None,
        ),
        (
            "a value carrying the error envelope's own metacharacters",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:snapshot:<probe&echo>"),
            Some("<probe&echo>".to_string()),
        ),
    ];

    for (case, resource, inner) in &rows {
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
        // The second half of the rule: where the value is an ARN, the sentence must not
        // shrink to the resource identifier inside it.
        if let Some(inner) = inner {
            assert_ne!(
                message,
                format!("{UNKNOWN_RESOURCE}{inner}"),
                "case {case:?}: expected the whole value and not the identifier {inner:?}, \
                 got {message:?}"
            );
        }
        // A refusal is typed as the caller's own to correct on this protocol.
        let fault_type = text(&body, "Type");
        assert_eq!(
            fault_type, "Sender",
            "case {case:?}: expected a Sender fault, got {fault_type:?} in {body}"
        );
        // A value the caller influences is ENCODED for the envelope it is carried in rather
        // than pasted into it, so the document a client parses still has one `Message`
        // element whose text is the value.
        if resource.contains('<') || resource.contains('&') {
            assert!(
                body.contains("&lt;") && body.contains("&amp;"),
                "case {case:?}: expected the envelope to escape the value's metacharacters, \
                 got {body}"
            );
        }
    }

    // The control: the stored instance's own ARN resolves, and is answered with its
    // pending-action report rather than with the refusal above.
    let resolved = expect_ok(
        "the stored instance's ARN",
        apply(&router, &format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{STORED}")).await,
    );
    assert_eq!(
        text(&resolved, "ResourceIdentifier"),
        format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{STORED}"),
        "expected the report to name the resolved resource, got {resolved}"
    );

    // And every refusal above was a refusal: the store still holds just the one instance.
    let page = expect_ok(
        "the instances the account holds after the refusals",
        call(&router, "DescribeDBInstances", &[("", ""); 0]).await,
    );
    assert_eq!(
        texts(&page, "DBInstanceIdentifier"),
        vec![STORED.to_string()],
        "a refused maintenance action must store nothing, got {page}"
    );
}

/// The DB cluster this half of the suite stands up, so each row below is answered about the
/// cluster it names rather than because the account holds no cluster at all.
const STORED_CLUSTER: &str = "emu-maint-absent-live-cluster";

/// RULE, over the two kinds that CARRY pending maintenance actions: a DB instance (`db`) ARN that
/// names none the request's region holds is refused exactly like every other unresolvable value —
/// the Query API's `InvalidParameterValue` at HTTP 400, echoing the WHOLE value the member carried
/// rather than the resource identifier inside it — while a DB cluster (`cluster`) ARN that names
/// none is RESOLVED as a resource and reported absent by the cluster identifier it carries.
///
/// The rows span what that half generalises over: the resource KIND the ARN names, the
/// identifier's length and case, the partition, account and region the ARN names, a near-miss of
/// a stored resource, and each stored resource's identifier spelled under the OTHER kind's
/// resource type — none of which moves the class, because the class follows the resource the
/// value addresses.
#[tokio::test]
async fn an_arn_that_names_no_maintained_resource_is_answered_by_the_resource_it_addresses() {
    let router = emulator();
    expect_ok(
        "the one cluster the account holds",
        call(
            &router,
            "CreateDBCluster",
            &[
                ("DBClusterIdentifier", STORED_CLUSTER),
                ("Engine", "aurora-postgresql"),
            ],
        )
        .await,
    );
    expect_ok(
        "an instance of the account, under its own resource type",
        call(
            &router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", STORED),
                ("Engine", "postgres"),
                ("DBInstanceClass", "db.t3.micro"),
            ],
        )
        .await,
    );
    wait_for_settle();

    let long = longest_identifier();
    // (case, the value the request carries, the cluster identifier the message must name)
    let cluster_rows: Vec<(&str, String, String)> = vec![
        (
            "a cluster ARN for a cluster never created",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster:emu-maint-absent-cluster"),
            "emu-maint-absent-cluster".to_string(),
        ),
        (
            "a near-miss of the stored cluster",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster:{STORED_CLUSTER}-2"),
            format!("{STORED_CLUSTER}-2"),
        ),
        (
            "the stored cluster's ARN in another region",
            format!("arn:aws:rds:eu-west-1:{ACCOUNT}:cluster:{STORED_CLUSTER}"),
            STORED_CLUSTER.to_string(),
        ),
        (
            "the stored cluster's ARN in another account",
            format!("arn:aws:rds:{REGION}:210987654321:cluster:{STORED_CLUSTER}"),
            STORED_CLUSTER.to_string(),
        ),
        (
            "a cluster ARN in the China partition",
            format!("arn:aws-cn:rds:cn-north-1:{ACCOUNT}:cluster:emu-maint-absent-cn"),
            "emu-maint-absent-cn".to_string(),
        ),
        (
            "a cluster ARN whose identifier is as long as the member admits",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster:{long}"),
            long.clone(),
        ),
        (
            "a cluster ARN whose identifier differs from the stored one only in case",
            format!(
                "arn:aws:rds:{REGION}:{ACCOUNT}:cluster:{}",
                STORED_CLUSTER.to_ascii_uppercase()
            ),
            STORED_CLUSTER.to_ascii_uppercase(),
        ),
        (
            "a stored DB instance's identifier under the cluster resource type",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster:{STORED}"),
            STORED.to_string(),
        ),
    ];

    for (case, resource, identifier) in &cluster_rows {
        let body = expect_error(
            case,
            apply(&router, resource).await,
            404,
            RESOURCE_NOT_FOUND_FAULT,
        );
        let message = text(&body, "Message");
        assert_eq!(
            message,
            format!("{RESOURCE_NOT_FOUND}{identifier}"),
            "case {case:?}: expected the fixed text and the cluster identifier {identifier:?}, \
             got {message:?}"
        );
        let fault_type = text(&body, "Type");
        assert_eq!(
            fault_type, "Sender",
            "case {case:?}: expected a Sender fault, got {fault_type:?} in {body}"
        );
    }

    // (case, the value the request carries, the resource identifier inside it)
    let instance_rows: Vec<(&str, String, String)> = vec![
        (
            "a DB instance ARN for an instance never created",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:emu-maint-absent-db"),
            "emu-maint-absent-db".to_string(),
        ),
        (
            "a near-miss of the stored instance",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{STORED}-2"),
            format!("{STORED}-2"),
        ),
        (
            "the stored instance's ARN in another region",
            format!("arn:aws:rds:eu-west-1:{ACCOUNT}:db:{STORED}"),
            STORED.to_string(),
        ),
        (
            "the stored instance's ARN in another account",
            format!("arn:aws:rds:{REGION}:210987654321:db:{STORED}"),
            STORED.to_string(),
        ),
        (
            "a DB instance ARN in a GovCloud partition",
            format!("arn:aws-us-gov:rds:us-gov-west-1:{ACCOUNT}:db:emu-maint-absent-gov"),
            "emu-maint-absent-gov".to_string(),
        ),
        (
            "a DB instance ARN whose identifier is as long as the member admits",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{long}"),
            long.clone(),
        ),
        (
            "a DB instance ARN whose identifier differs from the stored one only in case",
            format!(
                "arn:aws:rds:{REGION}:{ACCOUNT}:db:{}",
                STORED.to_ascii_uppercase()
            ),
            STORED.to_ascii_uppercase(),
        ),
        (
            "the stored cluster's identifier under the DB instance resource type",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{STORED_CLUSTER}"),
            STORED_CLUSTER.to_string(),
        ),
    ];

    for (case, resource, identifier) in &instance_rows {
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
        // The member is judged as a value, so the sentence must not shrink to the resource
        // identifier the ARN carries.
        assert_ne!(
            message,
            format!("{UNKNOWN_RESOURCE}{identifier}"),
            "case {case:?}: expected the whole value and not the identifier {identifier:?}, got \
             {message:?}"
        );
        let fault_type = text(&body, "Type");
        assert_eq!(
            fault_type, "Sender",
            "case {case:?}: expected a Sender fault, got {fault_type:?} in {body}"
        );
    }

    // The control: each stored resource's own ARN resolves, and is answered with its
    // pending-action report rather than refused — so the rows above are about the
    // identifier and not about the call.
    for (case, resource) in [
        (
            "the stored cluster's ARN",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:cluster:{STORED_CLUSTER}"),
        ),
        (
            "the stored instance's ARN",
            format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{STORED}"),
        ),
    ] {
        let resolved = expect_ok(case, apply(&router, &resource).await);
        assert_eq!(
            text(&resolved, "ResourceIdentifier"),
            resource,
            "case {case:?}: expected the report to name the resolved resource, got {resolved}"
        );
    }
}
