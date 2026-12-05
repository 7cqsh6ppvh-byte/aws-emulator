// SPDX-License-Identifier: CC0-1.0

//! The IAM role an Aurora DB cluster a stack DEPLOYED is given afterwards, over Amazon RDS's
//! own wire: the association a client makes once the stack it waited on has settled, and the
//! role the same stack created for it.
//!
//! RULE under test: **a role is associated with a DB cluster for an engine feature only where
//! the trust policy that role carries lets the service principal Amazon RDS acts under perform
//! `sts:AssumeRole` on it; every other document is REFUSED, with HTTP 400
//! `InvalidParameterValue` and one fixed sentence, and records nothing — and the decision is
//! settled on the first call, so repeating it answers the same refusal rather than eventually
//! accepting.** The decision is the ROLE's: it does not depend on which feature the request
//! named, and a role the principal may assume is recorded with a TERMINAL `Status`
//! (`DBClusterRole$Status` documents `ACTIVE`, `PENDING` and `INVALID`, of which `PENDING` is
//! the one that is not terminal), so a client that waits for the association to be usable has
//! something to wait for.
//!
//! Why it matters: a client deploys the cluster and its role in one stack, waits for the stack,
//! and then associates the role — the documented order, since Amazon RDS takes the association
//! only on an `available` cluster. Both halves of that flow have to reach a terminal answer:
//! the stack has to settle, and the association call has to either hold or be refused
//! definitively. An association that is neither accepted nor refused, or a refusal that might
//! still turn into an acceptance, leaves every such client (and every waiter written against
//! it) polling for ever instead of being told the role cannot be used.
//!
//! The rows differ along what the rule generalises over — WHICH principal the trust policy
//! names, HOW MANY it names, WHICH action it grants, WHAT effect it states, and which FEATURE
//! the association is for — so what the refused rows pin is the trust decision rather than one
//! document, and the accepted rows are its positive control.
//!
//! The second case is the other side of the same decision inside the deployment: a cluster that
//! DECLARES such a role in its own `AssociatedRoles` fails, so the stack reaches a terminal
//! `ROLLBACK_COMPLETE` carrying that refusal as the resource's reason, and Amazon RDS holds no
//! cluster afterwards.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use service_com_amazonaws_rds_amazonrdsv19::state::ROLE_NOT_TRUSTED_MESSAGE;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    assert_sdk_diagnostic_with_attempts, create_stack, failed_resource_reason, member,
    quoted_and_class, refusal, router, settled_stack, stack_event_reasons, xml_blocks, xml_text,
    xml_texts, REGION,
};
use crate::stack_lifecycle::rds;

/// The engine every cluster below runs, and the master credentials a cluster is created with.
/// Aurora PostgreSQL is the family whose published `SupportedFeatureNames` carry the S3
/// features an association names, which is where a client reads them
/// (`DescribeDBEngineVersions`).
const ENGINE: &str = "aurora-postgresql";
const MASTER_USERNAME: &str = "dbadmin";
const MASTER_PASSWORD: &str = "an-example-password";

/// The service principal a role Amazon RDS acts under for a DB cluster feature must trust, and
/// the principals of other services it must not accept in its place — including the one the
/// snapshot EXPORT acts under, which is a different principal of the same service.
const RDS_PRINCIPAL: &str = "rds.amazonaws.com";
const COMPUTE_PRINCIPAL: &str = "ec2.amazonaws.com";
const STORAGE_PRINCIPAL: &str = "s3.amazonaws.com";
const EXPORT_PRINCIPAL: &str = "export.rds.amazonaws.com";

/// The `Status` an association that holds is reported under, and the one that is not terminal:
/// `DBClusterRole$Status` documents `ACTIVE`, `PENDING` and `INVALID`, and says `PENDING` is
/// "the IAM role ARN is being associated with the DB cluster".
const ACTIVE: &str = "ACTIVE";
const PENDING: &str = "PENDING";

/// The code and status Amazon RDS answers a role integration it cannot perform with: the Query
/// API's service-common client refusal, since `AddRoleToDBCluster` models no fault for it
/// (`smithy_query(query="operation",operation="AddRoleToDBCluster")`).
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";
const REFUSED_STATUS: u16 = 400;

/// How many times a refused association is repeated, to hold that the refusal is the settled
/// answer rather than a window that later admits the role.
const REPEATS: usize = 3;

/// The `StackStatus` a create every owning service accepted settles in, and the one a create
/// whose rolled-back resources were all removed again settles in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// The resource status a resource whose create its provider could not carry out records.
const CREATE_FAILED: &str = "CREATE_FAILED";

/// The `Capabilities` a create whose template names an IAM role under a name of its own has to
/// acknowledge ("if you have IAM resources with custom names, you must specify
/// CAPABILITY_NAMED_IAM").
const NAMED_IAM: &str = "CAPABILITY_NAMED_IAM";

/// The SDK's own name for Amazon RDS, as the exception its SDK raises states it, and the head
/// that diagnostic opens with — where the service's own sentence ends.
const RDS_SERVICE: &str = "Rds";
const DIAGNOSTIC_OPENS: &str = " (Service: ";

/// The `HandlerErrorCode` class a refusal of the REQUEST falls in.
const INVALID_REQUEST: &str = "InvalidRequest";

/// What Amazon RDS answers for a DB cluster it does not hold: the `httpError` of the
/// `DBClusterNotFoundFault` `DescribeDBClusters` models, and the `awsQueryError` code that
/// fault carries (`smithy_query(query="operation",operation="DescribeDBClusters")`).
const NOT_FOUND_STATUS: u16 = 404;
const DB_CLUSTER_NOT_FOUND: &str = "DBClusterNotFoundFault";

/// One trust-policy form the stack creates a role under: whether it lets Amazon RDS assume the
/// role, and the feature the association names.
struct Row {
    case: &'static str,
    /// The trust policy, as the template declares it.
    trust: fn() -> Value,
    /// Whether that document grants `rds.amazonaws.com` the `sts:AssumeRole` an association
    /// needs.
    assumable: bool,
    /// `FeatureName`: one of the engine version's published `SupportedFeatureNames`, varied
    /// across the rows because the trust decision is the ROLE's and does not depend on it.
    feature: &'static str,
}

/// `sts:AssumeRole` for one service principal — the form of the trust policy in "Setting up IAM
/// roles to access Amazon S3" (Amazon RDS User Guide).
fn assume_role_for(principal: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": principal },
            "Action": "sts:AssumeRole",
        }],
    })
}

const ROWS: &[Row] = &[
    Row {
        case: "the documented trust policy",
        trust: || assume_role_for(RDS_PRINCIPAL),
        assumable: true,
        feature: "s3Import",
    },
    Row {
        case: "a statement naming several service principals, one of them Amazon RDS",
        trust: || {
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "Service": [COMPUTE_PRINCIPAL, RDS_PRINCIPAL] },
                    "Action": "sts:AssumeRole",
                }],
            })
        },
        assumable: true,
        feature: "s3Export",
    },
    Row {
        case: "a statement whose action wildcard covers the assume",
        trust: || {
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "Service": RDS_PRINCIPAL },
                    "Action": "sts:*",
                }],
            })
        },
        assumable: true,
        feature: "Bedrock",
    },
    Row {
        case: "a role trusting the compute service only",
        trust: || assume_role_for(COMPUTE_PRINCIPAL),
        assumable: false,
        feature: "s3Import",
    },
    Row {
        case: "a role trusting the object-storage service only",
        trust: || assume_role_for(STORAGE_PRINCIPAL),
        assumable: false,
        feature: "s3Export",
    },
    Row {
        case: "a role trusting the snapshot-export principal only",
        trust: || assume_role_for(EXPORT_PRINCIPAL),
        assumable: false,
        feature: "s3Import",
    },
    Row {
        case: "a role granting Amazon RDS another STS action only",
        trust: || {
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "Service": RDS_PRINCIPAL },
                    "Action": "sts:TagSession",
                }],
            })
        },
        assumable: false,
        feature: "Lambda",
    },
    Row {
        case: "a document that allows the assume and then explicitly denies it",
        trust: || {
            json!({
                "Version": "2012-10-17",
                "Statement": [
                    {
                        "Effect": "Allow",
                        "Principal": { "Service": RDS_PRINCIPAL },
                        "Action": "sts:AssumeRole",
                    },
                    {
                        "Effect": "Deny",
                        "Principal": { "Service": RDS_PRINCIPAL },
                        "Action": "sts:AssumeRole",
                    },
                ],
            })
        },
        assumable: false,
        feature: "Comprehend",
    },
];

/// The logical id and the output key one row's role is declared and published under.
fn role_id(index: usize) -> String {
    format!("Role{index}")
}

/// The stack's outputs, keyed by `OutputKey`: the answer carries one `OutputValue` per key, so
/// the two parallel lists zip.
///
/// `pub(crate)` so the sibling suite that deploys the same estate with the roles' identity
/// policies and paths varied ([`crate::rds_cluster_mixed_trust_role_deployment`]) reads the
/// stack's published ARNs through this one reader rather than growing a second copy of it.
pub(crate) fn outputs_of(case: &str, described: &str) -> BTreeMap<String, String> {
    let keys = xml_texts(described, "OutputKey");
    let values = xml_texts(described, "OutputValue");
    assert_eq!(
        keys.len(),
        values.len(),
        "case {case:?}: expected one OutputValue per OutputKey {keys:?}, got {values:?} in \
         {described}"
    );
    keys.into_iter().zip(values).collect()
}

/// One `AWS::IAM::Role` declaration carrying `trust`, under a name of the stack's own.
fn declared_role(stack: &str, index: usize, trust: Value) -> Value {
    json!({
        "Type": "AWS::IAM::Role",
        "Properties": {
            "RoleName": format!("{stack}-role-{index}"),
            "AssumeRolePolicyDocument": trust,
        },
    })
}

/// The `(RoleArn, FeatureName, Status)` triples Amazon RDS reports on a DB cluster, read one per
/// `AssociatedRoles` entry of its answer.
///
/// `pub(crate)` for the reason [`outputs_of`] is: both suites ask Amazon RDS the same question
/// about a cluster a stack deployed, so there is one reading of that answer.
pub(crate) async fn reported_roles(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> Vec<(String, String, String)> {
    let (code, described) = rds(
        router,
        "DescribeDBClusters",
        &[("DBClusterIdentifier", identifier)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected Amazon RDS to report {identifier}, got {code} with {described}"
    );
    xml_blocks(&described, "AssociatedRoles")
        .iter()
        .flat_map(|listed| xml_blocks(listed, "DBClusterRole"))
        .map(|entry| {
            (
                xml_text(&entry, "RoleArn").unwrap_or_default(),
                xml_text(&entry, "FeatureName").unwrap_or_default(),
                xml_text(&entry, "Status").unwrap_or_default(),
            )
        })
        .collect()
}

/// One `AddRoleToDBCluster` over Amazon RDS's own wire.
///
/// `pub(crate)` for the reason [`outputs_of`] is: one caller of that operation for both suites.
pub(crate) async fn add_role(
    router: &MultiServiceRouter,
    identifier: &str,
    role_arn: &str,
    feature: &str,
) -> (u16, String) {
    rds(
        router,
        "AddRoleToDBCluster",
        &[
            ("DBClusterIdentifier", identifier),
            ("RoleArn", role_arn),
            ("FeatureName", feature),
        ],
    )
    .await
}

#[tokio::test]
async fn an_aurora_cluster_a_stack_deployed_takes_only_the_roles_amazon_rds_may_assume() {
    let router = router();
    let stack = "rds-cluster-role-after-deploy";
    let identifier = format!("{stack}-cluster");

    // One stack, carrying the cluster and every row's role: the estate a client deploys before
    // it associates anything.
    let mut resources = serde_json::Map::new();
    let mut outputs = serde_json::Map::new();
    resources.insert(
        "Cluster".to_string(),
        json!({
            "Type": "AWS::RDS::DBCluster",
            "DeletionPolicy": "Delete",
            "Properties": {
                "DBClusterIdentifier": identifier,
                "Engine": ENGINE,
                "MasterUsername": MASTER_USERNAME,
                "MasterUserPassword": MASTER_PASSWORD,
            },
        }),
    );
    outputs.insert(
        "ClusterId".to_string(),
        json!({ "Value": { "Ref": "Cluster" } }),
    );
    for (index, row) in ROWS.iter().enumerate() {
        let logical = role_id(index);
        resources.insert(
            logical.clone(),
            declared_role(stack, index, (row.trust)()),
        );
        outputs.insert(
            logical.clone(),
            json!({ "Value": { "Fn::GetAtt": [logical, "Arn"] } }),
        );
    }
    let template = json!({
        "Resources": Value::Object(resources),
        "Outputs": Value::Object(outputs),
    })
    .to_string();

    let case = "the deploy";
    let (code, created) = create_stack(
        &router,
        stack,
        &template,
        &[member("Capabilities.member.1", NAMED_IAM)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} with {created}"
    );
    // The stack SETTLES: the waiter below ends as soon as the status is not an operation in
    // flight, and a deploy that never reached one would fail here instead of leaving a client
    // polling.
    let described = settled_stack(case, &router, REGION, stack).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(CREATE_COMPLETE),
        "case {case:?}: expected the deploy to complete, got {described} with failure reasons \
         {:?}",
        stack_event_reasons(&router, REGION, stack).await
    );
    let published = outputs_of(case, &described);
    assert_eq!(
        published.get("ClusterId").map(String::as_str),
        Some(identifier.as_str()),
        "case {case:?}: expected the stack to publish the cluster it created, got {published:?}"
    );

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let role_arn = published.get(&role_id(index)).unwrap_or_else(|| {
            panic!("case {case:?}: expected the stack to publish the role it created, got {published:?}")
        });

        if !row.assumable {
            // Repeated, because what is pinned is that the refusal is SETTLED: every attempt
            // answers the same code and the same sentence, and the cluster never reports the
            // association.
            for attempt in 1..=REPEATS {
                let (code, answered) = add_role(&router, &identifier, role_arn, row.feature).await;
                assert_eq!(
                    code, REFUSED_STATUS,
                    "case {case:?}: attempt {attempt} must be refused {REFUSED_STATUS}, got \
                     {code} with {answered}"
                );
                let (answered_code, message) = refusal(&answered);
                assert_eq!(
                    answered_code, INVALID_PARAMETER_VALUE,
                    "case {case:?}: attempt {attempt} expected {INVALID_PARAMETER_VALUE}, got \
                     {answered_code:?} with {message:?}"
                );
                assert_eq!(
                    message, ROLE_NOT_TRUSTED_MESSAGE,
                    "case {case:?}: attempt {attempt} expected the fixed sentence \
                     {ROLE_NOT_TRUSTED_MESSAGE:?}, got {message:?}"
                );
                let reported = reported_roles(&router, case, &identifier).await;
                assert!(
                    reported.is_empty(),
                    "case {case:?}: attempt {attempt} must record nothing, got {reported:?}"
                );
            }
            continue;
        }

        let (code, answered) = add_role(&router, &identifier, role_arn, row.feature).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected the association to hold, got {code} with {answered}"
        );
        let reported = reported_roles(&router, case, &identifier).await;
        let wanted = vec![(
            role_arn.clone(),
            row.feature.to_string(),
            ACTIVE.to_string(),
        )];
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected the association reported {wanted:?}, got {reported:?}"
        );
        assert!(
            reported.iter().all(|(_, _, status)| status != PENDING),
            "case {case:?}: an association's reported Status must be terminal, got {reported:?}"
        );

        // The next row starts from the state this one started from.
        let (code, removed) = rds(
            &router,
            "RemoveRoleFromDBCluster",
            &[
                ("DBClusterIdentifier", &identifier),
                ("RoleArn", role_arn),
                ("FeatureName", row.feature),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the association must be removable again, got {code} with {removed}"
        );
        let reported = reported_roles(&router, case, &identifier).await;
        assert!(
            reported.is_empty(),
            "case {case:?}: expected the cluster to report no association after the removal, \
             got {reported:?}"
        );
    }
}

#[tokio::test]
async fn a_cluster_declaring_a_role_amazon_rds_will_not_associate_rolls_the_stack_back() {
    for (index, row) in ROWS.iter().enumerate().filter(|(_, row)| !row.assumable) {
        let case = row.case;
        let router = router();
        let stack = "rds-cluster-declared-role";
        let identifier = format!("{stack}-cluster");
        let logical = role_id(index);
        let mut resources = serde_json::Map::new();
        resources.insert(logical.clone(), declared_role(stack, index, (row.trust)()));
        resources.insert(
            "Cluster".to_string(),
            json!({
                "Type": "AWS::RDS::DBCluster",
                "DeletionPolicy": "Delete",
                "Properties": {
                    "DBClusterIdentifier": identifier,
                    "Engine": ENGINE,
                    "MasterUsername": MASTER_USERNAME,
                    "MasterUserPassword": MASTER_PASSWORD,
                    "AssociatedRoles": [{
                        "RoleArn": { "Fn::GetAtt": [logical, "Arn"] },
                        "FeatureName": row.feature,
                    }],
                },
            }),
        );
        let template = json!({ "Resources": Value::Object(resources) }).to_string();

        let (code, created) = create_stack(
            &router,
            stack,
            &template,
            &[member("Capabilities.member.1", NAMED_IAM)],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200 — the declaration is one a template may \
             state — got {code} with {created}"
        );
        // TERMINAL, and terminal in the rolled-back status: the refusal of the association the
        // declaration asked for is the resource's own failure.
        let reached = xml_text(&settled_stack(case, &router, REGION, stack).await, "StackStatus")
            .unwrap_or_default();
        assert_eq!(
            reached, ROLLBACK_COMPLETE,
            "case {case:?}: expected the refused association to roll the stack back, got \
             {reached:?} with failure reasons {:?}",
            stack_event_reasons(&router, REGION, stack).await
        );

        // And the stack's own account of why names the refusal Amazon RDS answered.
        let reason =
            failed_resource_reason(case, &router, REGION, stack, "Cluster", CREATE_FAILED).await;
        let (quoted, class) = quoted_and_class(case, &reason);
        let (sentence, _) = quoted.split_once(DIAGNOSTIC_OPENS).unwrap_or_else(|| {
            panic!("case {case:?}: expected the SDK diagnostic after the sentence, got {quoted:?}")
        });
        assert_eq!(
            sentence, ROLE_NOT_TRUSTED_MESSAGE,
            "case {case:?}: expected Amazon RDS's own sentence for a role integration it cannot \
             perform, got {quoted:?}"
        );
        assert_eq!(
            class, INVALID_REQUEST,
            "case {case:?}: expected the {INVALID_REQUEST} class, got {class:?} in {reason:?}"
        );
        assert_sdk_diagnostic_with_attempts(case, &quoted, RDS_SERVICE, REFUSED_STATUS);

        // The rollback took the cluster away again: Amazon RDS holds none for the declaration
        // it refused.
        let (code, read) = rds(
            &router,
            "DescribeDBClusters",
            &[("DBClusterIdentifier", &identifier)],
        )
        .await;
        assert_eq!(
            code, NOT_FOUND_STATUS,
            "case {case:?}: expected no DB cluster after the rollback, got {code} with {read}"
        );
        assert_eq!(
            xml_text(&read, "Code").as_deref(),
            Some(DB_CLUSTER_NOT_FOUND),
            "case {case:?}: expected the modelled not-found code, got {read}"
        );
    }
}
