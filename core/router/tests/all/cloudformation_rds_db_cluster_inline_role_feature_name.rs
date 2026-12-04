// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation-deployed `AWS::RDS::DBCluster` whose INLINE `AssociatedRoles` entry
//! names a feature its engine does not publish does to the stack — and in which words.
//!
//! The rule under test: **a `FeatureName` outside the `SupportedFeatureNames` the new cluster's
//! engine version publishes is refused by the call that TOOK the entry, `CreateDBCluster`,
//! which carries the `AssociatedRoles` list itself — so the cluster is never created, the
//! resource fails with Amazon RDS's own sentence and the stack rolls back; and that sentence
//! names the engine IMMEDIATELY after "for the" ("The feature name &lt;FeatureName&gt; is not
//! valid for the &lt;engine&gt;."), with the feature name taken from the template and the engine
//! named by the description `DescribeDBEngineVersions` publishes for it.** The association CALL
//! `AddRoleToDBCluster` words the same defect its own way, introducing the engine with "for the
//! engine" — the DB INSTANCE side of this suite
//! (`cloudformation_rds_db_instance_associated_roles`) pins that one, because
//! `CreateDBInstance` carries no `AssociatedRoles` member and the provisioner reaches it
//! through that call.
//!
//! WHY the wording matters here: every refusal of this class shares one error code, so a client
//! reading the stack-event reason matches on the sentence to tell a terminal "this engine has no
//! such feature, change the template" from the role refusal a caller is meant to retry. A reason
//! worded differently fails that match.
//!
//! Three crates have to agree for this to hold: CloudFormation deploys the stack and copies the
//! refusal into the resource's status reason, Amazon RDS owns the cluster and judges the feature
//! name, and IAM answers for the role the entry names — so the suite lives here rather than in
//! any one of them.
//!
//! The rows span what the rule generalises over: the ENGINE the entry is rejected for (both
//! Aurora families, one published under a description that parenthesises its dialect), the FORM
//! of the rejected value (a feature name the OTHER Aurora family publishes, one published for
//! the Oracle and SQL Server engines alone, and a published name written in another case) and,
//! as the control, a declaration carrying no entry at all, which reaches a complete stack with
//! an available cluster.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{block_of, blocks_of, element, elements, form_encode, opt_element};

/// The Region every request here is signed for, and so the Region the estate lives in.
const REGION: &str = "us-west-2";

/// The master user every cluster below is created with, and its password — test credentials,
/// and the only place in this suite they appear.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";

/// The service principal a role Amazon RDS acts under for a DB cluster feature must trust, so
/// every row's role is one the service can take on and the graded refusal is the FEATURE's
/// rather than the role's.
const RDS_PRINCIPAL: &str = "rds.amazonaws.com";

/// The statuses a stack settles in: the one a create every owning service accepted reaches, and
/// the one a create whose rolled-back resources were all removed again reaches.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// The `ResourceStatus` a resource whose create failed reports.
const RESOURCE_CREATE_FAILED: &str = "CREATE_FAILED";

/// The `HandlerErrorCode` class CloudFormation reports a refusal of the request a resource's
/// declaration asked for under, which the resource's status reason names beside the owning
/// service's own message.
const HANDLER_INVALID_REQUEST: &str = "HandlerErrorCode: InvalidRequest";

/// The `DBCluster$Status` a cluster that is up reports.
const AVAILABLE: &str = "available";

/// The logical ids in every template below.
const DB_CLUSTER: &str = "AuroraCluster";
const DB_CLUSTER_ROLE: &str = "ClusterRole";

/// How long one poll waits before the next, and how many are made: every transition waited for
/// here is owed on another service's own clock, so the suite waits for the CONDITION rather than
/// for a span, with a budget far longer than the spans themselves so a loaded host does not
/// decide the outcome.
const POLL: Duration = Duration::from_millis(50);
/// See [`POLL`].
const POLLS: usize = 2_400;

/// The emulator as it is ASSEMBLED, on one engine (`aws_emulator_router::build_router`): the
/// CloudFormation provisioner's own calls are dispatched back into this same router, so the
/// cluster it creates and the role the entry names are the ones this stack deployed.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the
    // credential scope is what routes a request.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request and what each handler reads its Region from.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One awsQuery call of `service`, answered with the HTTP status and the XML body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One Amazon RDS call over its awsQuery wire.
async fn rds(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(router, "rds", "2014-10-31", action, members).await
}

/// One CloudFormation call over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(router, "cloudformation", "2010-05-15", action, members).await
}

/// One row of the table: the cluster's engine, the `FeatureName` its inline `AssociatedRoles`
/// entry names, and what the deployment must then do.
struct Row {
    case: &'static str,
    /// The stack, and the prefix every resource of this row is named under.
    stack: &'static str,
    /// `Engine`: the family the declared cluster runs.
    engine: &'static str,
    /// The `FeatureName` the inline entry names — `None` for the control, whose declaration
    /// carries no `AssociatedRoles` at all.
    feature_name: Option<&'static str>,
    /// The `StackStatus` the deployment has to settle in.
    settles_in: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "the S3 import feature of the other Aurora family, on Aurora MySQL",
        stack: "xsvc-rds-cluster-inline-my-s3import",
        engine: "aurora-mysql",
        feature_name: Some("s3Import"),
        settles_in: ROLLBACK_COMPLETE,
    },
    Row {
        case: "a published name written in another case, on Aurora MySQL",
        stack: "xsvc-rds-cluster-inline-my-case",
        engine: "aurora-mysql",
        feature_name: Some("s3import"),
        settles_in: ROLLBACK_COMPLETE,
    },
    Row {
        case: "the S3 integration of the Oracle and SQL Server engines, on Aurora PostgreSQL",
        stack: "xsvc-rds-cluster-inline-pg-s3integration",
        engine: "aurora-postgresql",
        feature_name: Some("S3_INTEGRATION"),
        settles_in: ROLLBACK_COMPLETE,
    },
    Row {
        case: "the control: the same declaration without the entry",
        stack: "xsvc-rds-cluster-inline-none",
        engine: "aurora-mysql",
        feature_name: None,
        settles_in: CREATE_COMPLETE,
    },
];

/// The template one row deploys: the role an entry would name, and the cluster — which declares
/// the inline `AssociatedRoles` entry only where the row names a feature.
fn template(row: &Row) -> String {
    let stack = row.stack;
    let mut properties = json!({
        "DBClusterIdentifier": format!("{stack}-cluster"),
        "Engine": row.engine,
        "MasterUsername": MASTER_USER,
        "MasterUserPassword": MASTER_PASSWORD,
    });
    if let Some(feature_name) = row.feature_name {
        properties["AssociatedRoles"] = json!([{
            "RoleArn": { "Fn::GetAtt": [DB_CLUSTER_ROLE, "Arn"] },
            "FeatureName": feature_name,
        }]);
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "a DB cluster and the IAM role its declared feature would act under",
        "Resources": {
            DB_CLUSTER_ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": format!("{stack}-role"),
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": { "Service": RDS_PRINCIPAL },
                            "Action": "sts:AssumeRole",
                        }],
                    },
                },
            },
            DB_CLUSTER: {
                "Type": "AWS::RDS::DBCluster",
                "Properties": properties,
            },
        },
        "Outputs": {
            "DbClusterIdentifier": { "Value": { "Ref": DB_CLUSTER } },
        },
    })
    .to_string()
}

/// The `StackStatus` the stack reports now.
async fn stack_status(router: &MultiServiceRouter, stack: &str) -> String {
    let (status, body) = cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "DescribeStacks {stack:?}: expected HTTP 200, got {status} with body {body}"
    );
    opt_element(&body, "StackStatus").unwrap_or_default()
}

/// Poll `stack` until the create has finished, in whatever status it finished in — which is what
/// each row says it must settle in: the transitions on the way are owed on the stack's own clock,
/// so this waits for the condition rather than for a span.
async fn wait_past_the_create(router: &MultiServiceRouter, stack: &str) -> String {
    let mut last = stack_status(router, stack).await;
    for _ in 0..POLLS {
        if !last.ends_with("_IN_PROGRESS") {
            return last;
        }
        tokio::time::sleep(POLL).await;
        last = stack_status(router, stack).await;
    }
    last
}

/// The `ResourceStatusReason` the stack's EVENTS carry for the `CREATE_FAILED` of one logical
/// resource, read from the event that carries both so the reason cannot be read off another
/// resource's event.
///
/// The EVENTS are where a failed create's reason stays readable: a rolled-back create removes
/// the resource again, so what the stack reports for it afterwards is its own removal.
async fn failed_create_reason(
    router: &MultiServiceRouter,
    stack: &str,
    logical_id: &str,
) -> (Option<String>, String) {
    let (status, body) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "DescribeStackEvents {stack:?}: expected HTTP 200, got {status} with body {body}"
    );
    let found = blocks_of(&body, "member")
        .into_iter()
        .find(|member| {
            element(member, "LogicalResourceId") == logical_id
                && element(member, "ResourceStatus") == RESOURCE_CREATE_FAILED
        })
        .map(|member| {
            elements(member, "ResourceStatusReason")
                .into_iter()
                .next()
                .unwrap_or_default()
        });
    (found, body.clone())
}

/// Every `ResourceStatusReason` the stack has recorded, so a deployment that did not settle where
/// the row says reports WHY rather than only that it did not.
async fn failure_reasons(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let (_, events) = cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    elements(&events, "ResourceStatusReason")
}

/// The `DBEngineDescription` `DescribeDBEngineVersions` publishes for `engine` — the one name of
/// the engine a client has already read, and the one the refusal has to carry.
///
/// Every version of an engine is published under the same description, so the distinct values are
/// asserted to be exactly one and that one is answered.
async fn published_description(router: &MultiServiceRouter, case: &str, engine: &str) -> String {
    let (status, body) = rds(router, "DescribeDBEngineVersions", &[("Engine", engine)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the engine catalogue for {engine:?}, got {status} with {body}"
    );
    let mut published = elements(&body, "DBEngineDescription");
    published.sort();
    published.dedup();
    assert_eq!(
        published.len(),
        1,
        "case {case:?}: the engine {engine} is published under one description, got {published:?}"
    );
    published.into_iter().next().expect("checked just above")
}

/// Every `FeatureName` `DescribeDBEngineVersions` publishes for `engine`, across its versions —
/// the domain of the member, which is where the premise of each refused row is read from. The
/// list's entries carry no `@xmlName` of their own (`smithy_query(query="shape",
/// shape="FeatureNameList")`), so each is reported under the default `member` element.
async fn published_feature_names(
    router: &MultiServiceRouter,
    case: &str,
    engine: &str,
) -> Vec<String> {
    let (status, body) = rds(router, "DescribeDBEngineVersions", &[("Engine", engine)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the engine catalogue for {engine:?}, got {status} with {body}"
    );
    let mut published: Vec<String> = blocks_of(&body, "SupportedFeatureNames")
        .into_iter()
        .flat_map(|listed| elements(listed, "member"))
        .collect();
    published.sort();
    published.dedup();
    published
}

/// The sentence the refusal of an inline entry carries, spelled out here rather than taken from
/// the code under test: the fixed text, the `FeatureName` the template carried and the engine's
/// published description, which follows "for the" directly.
fn sentence(feature_name: &str, description: &str) -> String {
    format!("The feature name {feature_name} is not valid for the {description}.")
}

/// The `(RoleArn, FeatureName, Status)` triples Amazon RDS reports on the DB cluster
/// `identifier`, read one per `AssociatedRoles` entry.
fn associated_roles(body: &str) -> Vec<(String, String, String)> {
    let Some(listed) = block_of(body, "AssociatedRoles") else {
        return Vec::new();
    };
    blocks_of(listed, "DBClusterRole")
        .into_iter()
        .map(|entry| {
            (
                element(entry, "RoleArn"),
                element(entry, "FeatureName"),
                element(entry, "Status"),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cfn_db_cluster_inline_role_entry_is_held_to_the_engines_feature_names() {
    for row in ROWS {
        let case = row.case;
        let router = build_router();
        let stack = row.stack;
        let identifier = format!("{stack}-cluster");

        // The engine's own catalogue first: the name the refusal has to call the engine by, and
        // the premise that the row's value is outside the feature names that engine publishes.
        let description = published_description(&router, case, row.engine).await;
        let published = published_feature_names(&router, case, row.engine).await;
        if let Some(feature_name) = row.feature_name {
            assert!(
                !published.contains(&feature_name.to_string()),
                "case {case:?}: {} publishes no feature name {feature_name:?} for this rule to \
                 refuse, it publishes {published:?}",
                row.engine
            );
        }

        let body = template(row);
        let (status, answered) = cloudformation(
            &router,
            "CreateStack",
            &[
                ("StackName", stack),
                ("TemplateBody", &body),
                ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {answered}"
        );

        let settled = wait_past_the_create(&router, stack).await;
        assert_eq!(
            settled, row.settles_in,
            "case {case:?}: expected the stack to settle in {:?}, got {settled:?} with resource \
             failures {:?}",
            row.settles_in,
            failure_reasons(&router, stack).await
        );

        match row.feature_name {
            // A value the engine does not publish: the DB cluster's own create failed, carrying
            // Amazon RDS's sentence for the call that took the entry, and the rollback left no
            // cluster behind — so the stack publishes no database acting for a feature its
            // engine has none of.
            Some(feature_name) => {
                let (reason, events) = failed_create_reason(&router, stack, DB_CLUSTER).await;
                let reason = reason.unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected a {RESOURCE_CREATE_FAILED} event for \
                         {DB_CLUSTER}, got the events {events}"
                    )
                });
                let expected = sentence(feature_name, &description);
                assert!(
                    reason.contains(&expected) && reason.contains(HANDLER_INVALID_REQUEST),
                    "case {case:?}: expected the cluster's reason to carry {expected:?} and \
                     {HANDLER_INVALID_REQUEST:?}, got {reason:?}"
                );
                let (status, body) = rds(
                    &router,
                    "DescribeDBClusters",
                    &[("DBClusterIdentifier", &identifier)],
                )
                .await;
                assert_eq!(
                    status, 404,
                    "case {case:?}: expected Amazon RDS to hold no cluster {identifier:?} after \
                     the rollback, got {status} with {body}"
                );
            }
            // The control: the same declaration without the entry reaches a complete stack with
            // a cluster Amazon RDS reports up and acting for nothing.
            None => {
                let (status, body) = rds(
                    &router,
                    "DescribeDBClusters",
                    &[("DBClusterIdentifier", &identifier)],
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected Amazon RDS to hold the cluster {identifier:?}, got \
                     {status} with {body}"
                );
                let reported_status = element(&body, "Status");
                assert_eq!(
                    reported_status, AVAILABLE,
                    "case {case:?}: expected the cluster {identifier:?} to report {AVAILABLE}, \
                     got {reported_status:?} with {body}"
                );
                let reported = associated_roles(&body);
                assert!(
                    reported.is_empty(),
                    "case {case:?}: a declaration carrying no entry associates nothing, got \
                     {reported:?}"
                );
            }
        }
    }
}
