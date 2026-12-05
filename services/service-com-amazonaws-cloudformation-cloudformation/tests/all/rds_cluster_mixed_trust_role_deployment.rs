// SPDX-License-Identifier: CC0-1.0

//! The MIXED-TRUST deploy: one CloudFormation stack that creates an Aurora PostgreSQL DB
//! cluster and several IAM roles carrying the SAME Amazon S3 permissions under DIFFERENT trust
//! policies, and the `AddRoleToDBCluster` calls a client makes once that stack has settled.
//!
//! RULE under test: **Amazon RDS records an IAM role association on a DB cluster exactly when
//! the role the `RoleArn` names is one this account's IAM holds whose stored trust policy lets
//! the service principal Amazon RDS acts under perform `sts:AssumeRole` on it. That document
//! decides it alone — the identity policies the role carries, the path IAM holds it under and
//! whether the template or CloudFormation named it do not enter the decision — and the decision
//! is SETTLED on the FIRST call: a role the principal may assume is accepted on the first
//! attempt and reported under `DBCluster$AssociatedRoles` with a terminal `Status`, and a role
//! it may not is refused HTTP 400 `InvalidParameterValue` with one fixed sentence on every
//! attempt and recorded nowhere.**
//!
//! Why it matters: the documented way to enable an Aurora S3 integration is to call
//! `AddRoleToDBCluster` and retry while the answer is that one sentence — a role created
//! moments earlier is not instantly resolvable — and then to read the association back out of
//! `DescribeDBClusters`. That loop terminates only if a role the service MAY assume stops being
//! refused, and the sentence only means "wait and retry" if a role the service may NOT assume
//! keeps it for ever. A deploy that answered the sentence to both would leave every such client
//! polling until its own deadline, told nothing about either role, and would make the whole
//! feature unreachable.
//!
//! The rows differ along what the rule generalises over: which principal the trust policy names
//! and how many, which action it grants and under what effect, whether the role carries the S3
//! identity policy at all, the path IAM holds the role under, whether the template named the
//! role or CloudFormation generated its name, and which published `FeatureName` the association
//! is for. The two roles of one such deploy — one trusting Amazon RDS, one trusting the compute
//! service, with identical S3 policies — are two rows of that class rather than the case this
//! suite is written around.
//!
//! The sibling suite [`crate::rds_cluster_role_association_after_deploy`] holds the same rule
//! over the trust DOCUMENT's forms on bare roles; this one holds it over everything ELSE a
//! declaration can carry, and its readers are shared with it.

use serde_json::{json, Value};
use service_com_amazonaws_rds_amazonrdsv19::state::{
    cluster_role_already_associated_message, ROLE_NOT_TRUSTED_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    create_stack, member, refusal, router, settled_stack, stack_event_reasons, xml_text, REGION,
};
use crate::rds_cluster_role_association_after_deploy::{add_role, outputs_of, reported_roles};
use crate::stack_lifecycle::rds;

/// The engine the cluster runs and the master credentials it is created with. Aurora PostgreSQL
/// is the family whose published `SupportedFeatureNames` carry the S3 features
/// (`DescribeDBEngineVersions`), which is where a client reads them.
const ENGINE: &str = "aurora-postgresql";
const MASTER_USERNAME: &str = "dbadmin";
const MASTER_PASSWORD: &str = "an-example-password";

/// The service principal a role Amazon RDS acts under for a DB cluster feature must trust, and
/// the principals of other services that must not pass for it.
const RDS_PRINCIPAL: &str = "rds.amazonaws.com";
const COMPUTE_PRINCIPAL: &str = "ec2.amazonaws.com";
const STORAGE_PRINCIPAL: &str = "s3.amazonaws.com";

/// The bucket the roles' identity policy grants on: a name the policy text carries and nothing
/// in this suite creates, because what the association decides is the role's TRUST and not what
/// its permissions reach.
const BUCKET: &str = "mixed-trust-import-bucket";

/// The `Status` an association that holds is reported under, and the one `DBClusterRole$Status`
/// documents as NOT terminal ("PENDING - the IAM role ARN is being associated with the DB
/// cluster"), which a settled association is therefore never left in.
const ACTIVE: &str = "ACTIVE";
const PENDING: &str = "PENDING";

/// The code and status Amazon RDS refuses a role integration it cannot perform with: the Query
/// API's client refusal, since `AddRoleToDBCluster` models no fault for it
/// (`smithy_query(query="operation",operation="AddRoleToDBCluster")`).
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";
const REFUSED_STATUS: u16 = 400;

/// How many times a refused association is repeated: what the rows pin is that the refusal is
/// the SETTLED answer, so a client retrying while it stands never stops retrying.
const REPEATS: usize = 3;

/// The `StackStatus` a create every owning service accepted settles in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The `Capabilities` a create whose template names an IAM role under a name of its own has to
/// acknowledge ("if you have IAM resources with custom names, you must specify
/// CAPABILITY_NAMED_IAM").
const NAMED_IAM: &str = "CAPABILITY_NAMED_IAM";

/// One role the stack creates, and what the association for it must answer.
struct Row {
    case: &'static str,
    /// The trust policy, as the template declares it.
    trust: fn() -> Value,
    /// Whether that document grants `rds.amazonaws.com` the `sts:AssumeRole` an association
    /// needs — the one property of the role the decision reads.
    assumable: bool,
    /// `FeatureName`: one of the engine version's published `SupportedFeatureNames`, varied
    /// because the decision is the role's and does not depend on which feature was named.
    feature: &'static str,
    /// Whether the role carries the S3 identity policy the feature's work would need, declared
    /// inline on the resource. Both sides of the decision appear with it and without it.
    identity_policy: bool,
    /// The `Path` IAM holds the role under, or `None` for IAM's default — the path is part of
    /// the role's ARN, so a row that states one associates an ARN of another form.
    path: Option<&'static str>,
    /// Whether the TEMPLATE names the role, or CloudFormation generates its name from the
    /// stack and the logical id.
    named: bool,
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

/// The identity policy a role for the S3 import feature carries, as "Setting up access to an
/// Amazon S3 bucket" (Amazon RDS User Guide) writes it: the object read and the bucket listing,
/// on the bucket and on the objects in it.
fn s3_access_policy() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["s3:GetObject", "s3:ListBucket"],
            "Resource": [
                format!("arn:aws:s3:::{BUCKET}"),
                format!("arn:aws:s3:::{BUCKET}/*"),
            ],
        }],
    })
}

const ROWS: &[Row] = &[
    Row {
        case: "the documented trust policy, with the S3 policy, on a role CloudFormation named",
        trust: || assume_role_for(RDS_PRINCIPAL),
        assumable: true,
        feature: "s3Import",
        identity_policy: true,
        path: None,
        named: false,
    },
    Row {
        case: "the same S3 policy on a role trusting the compute service instead",
        trust: || assume_role_for(COMPUTE_PRINCIPAL),
        assumable: false,
        feature: "s3Import",
        identity_policy: true,
        path: None,
        named: false,
    },
    Row {
        case: "a trusting role under a path, named by the template",
        trust: || assume_role_for(RDS_PRINCIPAL),
        assumable: true,
        feature: "s3Export",
        identity_policy: true,
        path: Some("/service-role/"),
        named: true,
    },
    Row {
        case: "a role under the same path trusting the object-storage service",
        trust: || assume_role_for(STORAGE_PRINCIPAL),
        assumable: false,
        feature: "s3Export",
        identity_policy: true,
        path: Some("/service-role/"),
        named: true,
    },
    Row {
        case: "several principals and an action wildcard, on a role with no identity policy",
        trust: || {
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "Service": [COMPUTE_PRINCIPAL, RDS_PRINCIPAL] },
                    "Action": "sts:*",
                }],
            })
        },
        assumable: true,
        feature: "Lambda",
        identity_policy: false,
        path: None,
        named: false,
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
        feature: "s3Import",
        identity_policy: false,
        path: None,
        named: false,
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
        feature: "Lambda",
        identity_policy: true,
        path: Some("/service-role/"),
        named: false,
    },
];

/// The logical id and the output key one row's role is declared and published under.
fn role_id(index: usize) -> String {
    format!("TrustRole{index}")
}

/// One `AWS::IAM::Role` declaration carrying everything its row states.
fn declared_role(stack: &str, index: usize, row: &Row) -> Value {
    let mut properties = serde_json::Map::new();
    properties.insert("AssumeRolePolicyDocument".to_string(), (row.trust)());
    if row.named {
        properties.insert(
            "RoleName".to_string(),
            json!(format!("{stack}-role-{index}")),
        );
    }
    if let Some(path) = row.path {
        properties.insert("Path".to_string(), json!(path));
    }
    if row.identity_policy {
        properties.insert(
            "Policies".to_string(),
            json!([{
                "PolicyName": "s3-import-access",
                "PolicyDocument": s3_access_policy(),
            }]),
        );
    }
    json!({
        "Type": "AWS::IAM::Role",
        "Properties": Value::Object(properties),
    })
}

/// Drop one association again, so each row starts from the state the one before it started
/// from and the published per-cluster role quota is never what refused a row.
async fn remove_role(
    router: &MultiServiceRouter,
    identifier: &str,
    role_arn: &str,
    feature: &str,
) -> (u16, String) {
    rds(
        router,
        "RemoveRoleFromDBCluster",
        &[
            ("DBClusterIdentifier", identifier),
            ("RoleArn", role_arn),
            ("FeatureName", feature),
        ],
    )
    .await
}

#[tokio::test]
async fn the_role_s_trust_alone_decides_the_association_on_a_deployed_aurora_cluster() {
    let router = router();
    let stack = "rds-cluster-mixed-trust";
    let identifier = format!("{stack}-cluster");

    // ONE stack carrying the cluster and every row's role: the estate a client deploys before
    // it associates anything, with the roles differing in trust, in permissions and in how IAM
    // holds them.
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
        resources.insert(logical.clone(), declared_role(stack, index, row));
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
    // The stack SETTLES, and settles COMPLETE: every role above is one IAM creates and the
    // cluster is one Amazon RDS brought up, so nothing here is a deploy a client has to read a
    // failure out of.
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
            panic!(
                "case {case:?}: expected the stack to publish the role it created, got \
                 {published:?}"
            )
        });

        if !row.assumable {
            // REPEATED: a client that retries while the answer is this sentence has to keep
            // reading it, so each attempt answers the same code, the same sentence and records
            // nothing.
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

        // The FIRST attempt is accepted: that is what makes the sentence above usable as "not
        // resolvable yet, retry", because a client retrying only while it stands stops here.
        let (code, answered) = add_role(&router, &identifier, role_arn, row.feature).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the first attempt must be accepted — a client retrying while the \
             refusal stands would never stop — got {code} with {answered}"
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

        // And the association is REALLY the cluster's now: the same call again is the modelled
        // already-associated refusal, in the words that name the role and the cluster, rather
        // than a second entry.
        let (code, again) = add_role(&router, &identifier, role_arn, row.feature).await;
        assert_eq!(
            code, REFUSED_STATUS,
            "case {case:?}: the recorded association must refuse a second one, got {code} with \
             {again}"
        );
        let (_, message) = refusal(&again);
        let expected = cluster_role_already_associated_message(role_arn, &identifier);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );

        // The next row starts from the state this one started from.
        let (code, removed) = remove_role(&router, &identifier, role_arn, row.feature).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the association must be removable again, got {code} with {removed}"
        );
        let reported = reported_roles(&router, case, &identifier).await;
        assert!(
            reported.is_empty(),
            "case {case:?}: expected no association after the removal, got {reported:?}"
        );
    }
}
