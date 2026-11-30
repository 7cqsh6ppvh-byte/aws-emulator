// SPDX-License-Identifier: CC0-1.0

//! WHICH database a caller may ask about, end to end over this front door's `awsQuery` wire,
//! with the role, its policies and the session held by the IAM and STS services mounted on the
//! SAME engine as this one — the resource half of the decision whose action half the sibling
//! suite `identity_based_authorization` drives.
//!
//! THE RULE UNDER TEST: a request is authorized against the calling principal's
//! identity-based policies over the ARN of the database its input names — at the member the
//! model binds that database's identifier to, in either of the forms that member accepts (the
//! identifier or the ARN) — and the decision is taken BEFORE the database is resolved. So a
//! statement scoped to one database's ARN serves a request about THAT database and refuses one
//! about any other with HTTP 403 `AccessDenied`, whether or not the other exists; and the
//! resource-lookup fault (`DBInstanceNotFound`, worded `DBInstance <identifier> not found.`) is
//! the answer only ONCE the caller is authorized — which is what keeps "you may not ask about
//! this database" and "this database does not exist" two different answers.
//!
//! The rows span what the rule generalises over: the RESOURCE KIND (a DB instance named by
//! `DBInstanceIdentifier`, a DB cluster named by `DBClusterIdentifier`), the FORM the request
//! names it in (the identifier, the identifier in another case, the ARN), whether the named
//! database EXISTS, the WIDTH the grant's `Resource` element is written at (one ARN, every
//! resource, no grant at all), and the request that names no single database at all.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::REGION;
use crate::identity_based_authorization::{
    account, emulator, member, rds_as, session_of, statement, ACCESS_DENIED, ACCOUNT_KEY_ID,
    DENIED_STATUS,
};

/// This service's IAM action prefix, spelled out here rather than imported, so a wrong
/// constant in the implementation cannot make a test pass.
const ACTION_PREFIX: &str = "rds";

/// The code and status the resource-lookup fault of a DB instance carries: the answer an
/// AUTHORIZED caller gets for an instance that does not exist, and the positive control these
/// rows prove the ordering with.
const INSTANCE_NOT_FOUND: &str = "DBInstanceNotFound";
const NOT_FOUND_STATUS: u16 = 404;

/// The DB instances and DB clusters the account holds for these rows, and one identifier it
/// deliberately holds nothing under.
const GRANTED_INSTANCE: &str = "emu-scope-orders";
const OTHER_INSTANCE: &str = "emu-scope-ledger";
const ABSENT_INSTANCE: &str = "emu-scope-nowhere";
const GRANTED_CLUSTER: &str = "emu-scope-fleet";
const OTHER_CLUSTER: &str = "emu-scope-spare";

/// What a row expects of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// HTTP 200: the policies in force allow the action over the database the request named.
    Served,
    /// HTTP 403 `AccessDenied`, naming the ARN the decision was taken over.
    Denied,
    /// HTTP 404: the caller is authorized and the database it named does not exist.
    Absent,
}

/// One row: the request a caller makes, and the answer it must get.
struct Row {
    /// What the row is about, named in every assertion.
    case: &'static str,
    /// The operation the request names.
    operation: &'static str,
    /// The member the request names its database at.
    member: &'static str,
    /// The value it names there, or `None` for a request naming no database at all.
    named: Option<String>,
    /// The ARN the decision is taken over, for a row that expects a refusal.
    judged: Option<String>,
    expected: Expect,
}

/// The session a row is driven as: the access key id it signs with and the principal ARN a
/// refusal must name.
struct Caller {
    akid: String,
    principal: String,
}

/// `arn:aws:rds:<region>:<account>:db:<identifier>`, as this service mints it.
fn instance_arn(identifier: &str) -> String {
    format!("arn:aws:rds:{REGION}:{}:db:{identifier}", account())
}

/// `arn:aws:rds:<region>:<account>:cluster:<identifier>`, as this service mints it.
fn cluster_arn(identifier: &str) -> String {
    format!("arn:aws:rds:{REGION}:{}:cluster:{identifier}", account())
}

/// The role `role_name` with `inline` policies on it, assumed: the caller the rows sign as.
async fn caller_of(
    router: &MultiServiceRouter,
    case: &str,
    role_name: &str,
    inline: &[(&'static str, String)],
) -> Caller {
    let (akid, principal) = session_of(router, case, role_name, inline).await;
    Caller { akid, principal }
}

/// Create the DB instances and DB clusters every row reads, as the account's own credential.
async fn provision(router: &MultiServiceRouter) {
    for identifier in [GRANTED_INSTANCE, OTHER_INSTANCE] {
        let (status, created) = rds_as(
            router,
            ACCOUNT_KEY_ID,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", identifier),
                ("Engine", "postgres"),
                ("DBInstanceClass", "db.t3.micro"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {identifier:?}: the instance must be created, got {status} {created}"
        );
    }
    for identifier in [GRANTED_CLUSTER, OTHER_CLUSTER] {
        let (status, created) = rds_as(
            router,
            ACCOUNT_KEY_ID,
            "CreateDBCluster",
            &[
                ("DBClusterIdentifier", identifier),
                ("Engine", "aurora-mysql"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {identifier:?}: the cluster must be created, got {status} {created}"
        );
    }
}

/// Drive `row` as `caller` and assert the answer it requires — including, for a refusal, this
/// service's status and code and the ARN the refusal names, and for an absent database the
/// resource-lookup sentence.
async fn assert_row(router: &MultiServiceRouter, caller: &Caller, row: &Row) {
    let case = row.case;
    let params: Vec<(&str, &str)> = match &row.named {
        Some(value) => vec![(row.member, value.as_str())],
        None => Vec::new(),
    };
    let (status, body) = rds_as(router, &caller.akid, row.operation, &params).await;
    match row.expected {
        Expect::Served => assert_eq!(
            status, 200,
            "case {case:?}: expected the call to be served, got {status} {body}"
        ),
        Expect::Denied => {
            let resource = row
                .judged
                .as_deref()
                .expect("a refused row states the ARN it is judged over");
            assert_eq!(
                status, DENIED_STATUS,
                "case {case:?}: expected HTTP {DENIED_STATUS}, got {status} {body}"
            );
            assert_eq!(
                member(&body, "Code"),
                ACCESS_DENIED,
                "case {case:?}: expected {ACCESS_DENIED}, got {body}"
            );
            let action = format!("{ACTION_PREFIX}:{}", row.operation);
            assert_eq!(
                member(&body, "Message"),
                format!(
                    "User: {} is not authorized to perform: {action} on resource: {resource} \
                     because no identity-based policy allows the {action} action",
                    caller.principal
                ),
                "case {case:?}: expected IAM's refusal wording, got {body}"
            );
        }
        Expect::Absent => {
            let named = row
                .named
                .as_deref()
                .expect("an absent row names the database it asked about");
            assert_eq!(
                status, NOT_FOUND_STATUS,
                "case {case:?}: expected HTTP {NOT_FOUND_STATUS}, got {status} {body}"
            );
            assert_eq!(
                member(&body, "Code"),
                INSTANCE_NOT_FOUND,
                "case {case:?}: expected {INSTANCE_NOT_FOUND}, got {body}"
            );
            assert_eq!(
                member(&body, "Message"),
                format!("DBInstance {named} not found."),
                "case {case:?}: expected the resource-lookup sentence, got {body}"
            );
        }
    }
}

/// One row about a DB instance named by `DBInstanceIdentifier`.
fn instance_row(
    case: &'static str,
    named: Option<String>,
    judged: Option<String>,
    expected: Expect,
) -> Row {
    Row {
        case,
        operation: "DescribeDBInstances",
        member: "DBInstanceIdentifier",
        named,
        judged,
        expected,
    }
}

/// RULE: a request naming a DB instance is decided against that instance's ARN, in either
/// form the member accepts, before the instance is resolved — so a grant scoped to one
/// instance serves that one and refuses every other with `AccessDenied`, existing or not.
#[tokio::test]
async fn a_grant_scoped_to_one_instance_decides_which_instance_may_be_described() {
    let router = emulator();
    provision(&router).await;

    let granted_arn = instance_arn(GRANTED_INSTANCE);
    let other_arn = instance_arn(OTHER_INSTANCE);
    let absent_arn = instance_arn(ABSENT_INSTANCE);
    let caller = caller_of(
        &router,
        "a grant scoped to one instance",
        "rds-one-instance-role",
        &[(
            "allow-one-instance",
            statement("Allow", "rds:DescribeDBInstances", &granted_arn),
        )],
    )
    .await;

    let rows = vec![
        instance_row(
            "the instance the grant names, by identifier",
            Some(GRANTED_INSTANCE.to_string()),
            None,
            Expect::Served,
        ),
        instance_row(
            // "This parameter isn't case-sensitive", and identifiers are stored folded, so
            // the ARN the decision is taken over is the same one.
            "the instance the grant names, in another case",
            Some(GRANTED_INSTANCE.to_ascii_uppercase()),
            None,
            Expect::Served,
        ),
        instance_row(
            // "The user-supplied instance identifier or the Amazon Resource Name (ARN) of the
            // DB instance": the ARN form addresses the same instance.
            "the instance the grant names, by ARN",
            Some(granted_arn.clone()),
            None,
            Expect::Served,
        ),
        instance_row(
            "another instance of the account, by identifier",
            Some(OTHER_INSTANCE.to_string()),
            Some(other_arn.clone()),
            Expect::Denied,
        ),
        instance_row(
            "another instance of the account, by ARN",
            Some(other_arn.clone()),
            Some(other_arn.clone()),
            Expect::Denied,
        ),
        instance_row(
            // Authorization precedes resource resolution, so the refusal does not depend on
            // the instance existing.
            "an instance the account does not hold",
            Some(ABSENT_INSTANCE.to_string()),
            Some(absent_arn.clone()),
            Expect::Denied,
        ),
        instance_row(
            // A report over every instance addresses no single database, so it is judged over
            // every resource and the scoped grant of the action reaches the operation.
            "a report naming no instance at all",
            None,
            None,
            Expect::Served,
        ),
    ];
    for row in &rows {
        assert_row(&router, &caller, row).await;
    }

    // The refused request discloses nothing about the instance it was refused about, and the
    // instance the grant DOES name is reported back by the identifier and by the ARN alike.
    let (status, refused) = rds_as(
        &router,
        &caller.akid,
        "DescribeDBInstances",
        &[("DBInstanceIdentifier", OTHER_INSTANCE)],
    )
    .await;
    assert_eq!(
        status, DENIED_STATUS,
        "case \"a refused read\": expected HTTP {DENIED_STATUS}, got {status} {refused}"
    );
    assert!(
        !refused.contains("DBInstanceStatus"),
        "case \"a refused read\": expected no instance data, got {refused}"
    );
    for form in [GRANTED_INSTANCE.to_string(), granted_arn.clone()] {
        let (status, reported) = rds_as(
            &router,
            &caller.akid,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", form.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {form:?}: expected the granted instance to be served, got {status} {reported}"
        );
        assert!(
            reported.contains(GRANTED_INSTANCE),
            "case {form:?}: expected the granted instance reported back, got {reported}"
        );
        assert!(
            !reported.contains(OTHER_INSTANCE),
            "case {form:?}: expected only the instance the request named, got {reported}"
        );
    }
}

/// RULE: the resource-lookup fault is the answer only once the caller is AUTHORIZED, so the
/// same request about an instance that does not exist is `AccessDenied` for a caller no
/// statement allows over its ARN and `DBInstanceNotFound` for one that is allowed — the two
/// states a caller has to be able to tell apart.
#[tokio::test]
async fn authorization_precedes_the_instance_lookup() {
    let router = emulator();
    provision(&router).await;

    let absent_arn = instance_arn(ABSENT_INSTANCE);
    // A role holding no rds grant at all: refused over the ARN of the instance it named, even
    // though the account holds nothing under that identifier.
    let bare = caller_of(
        &router,
        "a role with no grant at all",
        "rds-no-grant-role",
        &[],
    )
    .await;
    assert_row(
        &router,
        &bare,
        &instance_row(
            "a role with no grant at all, asking about an instance that does not exist",
            Some(ABSENT_INSTANCE.to_string()),
            Some(absent_arn.clone()),
            Expect::Denied,
        ),
    )
    .await;

    // The POSITIVE CONTROL: with the action granted over every resource, the SAME request is
    // answered the resource-lookup fault — so the refusal above was the missing permission and
    // not the absent instance.
    let allowed = caller_of(
        &router,
        "a grant over every resource",
        "rds-every-instance-role",
        &[(
            "allow-every-instance",
            statement("Allow", "rds:DescribeDBInstances", "*"),
        )],
    )
    .await;
    let rows = vec![
        instance_row(
            "an authorized caller asking about an instance that does not exist",
            Some(ABSENT_INSTANCE.to_string()),
            None,
            Expect::Absent,
        ),
        instance_row(
            "an authorized caller asking about the first instance",
            Some(GRANTED_INSTANCE.to_string()),
            None,
            Expect::Served,
        ),
        instance_row(
            "an authorized caller asking about the second instance",
            Some(OTHER_INSTANCE.to_string()),
            None,
            Expect::Served,
        ),
    ];
    for row in &rows {
        assert_row(&router, &allowed, row).await;
    }
}

/// RULE: the same reading holds for the other kind of database this front door addresses — a
/// request naming a DB cluster is decided against that cluster's ARN — and a grant scoped to a
/// database of one kind does not reach a request about the other kind.
#[tokio::test]
async fn a_grant_scoped_to_one_cluster_decides_which_cluster_may_be_described() {
    let router = emulator();
    provision(&router).await;

    let granted = cluster_arn(GRANTED_CLUSTER);
    let caller = caller_of(
        &router,
        "a grant scoped to one cluster",
        "rds-one-cluster-role",
        &[(
            "allow-one-cluster",
            statement("Allow", "rds:Describe*", &granted),
        )],
    )
    .await;

    let rows = vec![
        Row {
            case: "the cluster the grant names",
            operation: "DescribeDBClusters",
            member: "DBClusterIdentifier",
            named: Some(GRANTED_CLUSTER.to_string()),
            judged: None,
            expected: Expect::Served,
        },
        Row {
            case: "the cluster the grant names, by ARN",
            operation: "DescribeDBClusters",
            member: "DBClusterIdentifier",
            named: Some(granted.clone()),
            judged: None,
            expected: Expect::Served,
        },
        Row {
            case: "another cluster of the account",
            operation: "DescribeDBClusters",
            member: "DBClusterIdentifier",
            named: Some(OTHER_CLUSTER.to_string()),
            judged: Some(cluster_arn(OTHER_CLUSTER)),
            expected: Expect::Denied,
        },
        Row {
            case: "an instance, while the grant names a cluster",
            operation: "DescribeDBInstances",
            member: "DBInstanceIdentifier",
            named: Some(GRANTED_INSTANCE.to_string()),
            judged: Some(instance_arn(GRANTED_INSTANCE)),
            expected: Expect::Denied,
        },
        Row {
            case: "a report naming no cluster at all",
            operation: "DescribeDBClusters",
            member: "DBClusterIdentifier",
            named: None,
            judged: None,
            expected: Expect::Served,
        },
    ];
    for row in &rows {
        assert_row(&router, &caller, row).await;
    }
}
