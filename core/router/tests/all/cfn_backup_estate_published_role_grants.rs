// SPDX-License-Identifier: CC0-1.0

//! The AWS Backup reference estate deployed from ONE template: a bucket, a vault, the
//! service role the estate's selection acts as — granted by the managed policies AWS
//! PUBLISHES for AWS Backup — the plan and the selection, each created in the service that
//! owns it.
//!
//! The RULE pinned here: **a managed-policy ARN in AWS's own namespace
//! (`arn:aws:iam::aws:policy<path><name>`) is resolved against that PUBLISHED namespace
//! rather than against the account, at whatever path it spells, so an `AWS::IAM::Role`
//! whose `ManagedPolicyArns` name published policies is provisioned carrying exactly them
//! and never fails its resource; IAM's `NoSuchEntity` (`Policy <PolicyArn> does not exist
//! or is not attachable.`) is reserved for an ARN that resolves to NO policy. A stack whose
//! role resolves therefore reaches `CREATE_COMPLETE` and publishes every `Output` it
//! declares, and each resource that depends on that role is created in its OWNING service
//! under the identifier that service minted — so the plan id the stack published is one
//! `GetBackupPlan` resolves, and the selection AWS Backup holds acts as the very role ARN
//! IAM minted.**
//!
//! SOURCES: `smithy_query(query="operation",operation="AttachRolePolicy")` for the attach's
//! empty 200 and its modelled `NoSuchEntityException`; the AWS Managed Policy Reference,
//! which publishes each policy named below at the path its ARN spells (the AWS Backup
//! service-role family under `/service-role/`, the Amazon S3 backup and restore grants and
//! the account-wide grants at the account root, and the job-function family under
//! `/job-function/`); and `smithy_query(query="shape",shape="BackupRule")` /
//! `smithy_query(query="shape",shape="BackupSelection")` for the plan and selection members
//! the reads below are judged on.
//!
//! FOUR crates have to agree for that to hold — CloudFormation makes every create the
//! template declares, IAM owns the published namespace and the role, AWS Backup owns the
//! vault, the plan and the selection, and Amazon S3 owns the bucket the selection protects
//! — so the suite lives here and runs over the WHOLE assembled service set
//! (`aws_emulator_router::build_router`), which is also what lets the in-process callback
//! CloudFormation makes reach each of them.
//!
//! The rows differ along what the rule generalises over: WHICH published policies the role
//! names and the PATHS AWS files them under (`/service-role/`, the account root,
//! `/job-function/`), HOW MANY one declaration names (one, two, four), how the selection
//! picks its resources (tag conditions, a resource ARN the same stack minted, conditions
//! with an exclusion), whether the rule declares its backup windows at all, and whether the
//! bucket declares versioning. The contrast row — the same estate with one ARN of THIS
//! ACCOUNT that names no policy it holds — is the only one that must NOT deploy, and it is
//! what says the completion of the others is not blanket success.
//!
//! No row writes an identifier AWS Backup MINTS: the plan id and the selection id asserted
//! on are the ones the stack published, then handed back to that service.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// This test crate's own form encoder and XML readers, written ONCE
// (`core/router/tests/all/query_wire.rs`) rather than per suite.
use crate::query_wire::{form_encode, opt_element, outputs_of, pairs_of, tag_set_of};
// The SigV4 header every suite here signs with, from the suite that owns it; it signs for
// the Region below.
use crate::rds_docdb_neptune_signing_name_routing::authorization;

/// The Region every request below is signed for — the one the shared header signs for.
const REGION: &str = "us-east-1";

/// The API versions the two awsQuery wires carry.
const CLOUDFORMATION_VERSION: &str = "2010-05-15";
const IAM_VERSION: &str = "2010-05-08";

/// How a stack read waits for the deployment's clock-owed spans to come due: look again
/// until the stack reports a TERMINAL status, with a deadline generous enough that a loaded
/// host still reaches it. The wait is on that condition, never on a fixed duration.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// The suffix every non-terminal stack status carries.
const IN_PROGRESS: &str = "_IN_PROGRESS";

/// The terminal status of a stack that deployed, and of one whose resource failed and was
/// rolled back.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// Managed policies AWS publishes, as the ARNs a declaration names them by.
///
/// SOURCE: the AWS Managed Policy Reference, which files each of these at the path its ARN
/// spells — the two grants an AWS Backup service role protecting Amazon S3 carries, the
/// restore grant beside them, and one `/job-function/` entry, so the rows span the path
/// depth as well as the name.
const FOR_BACKUP: &str = "arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForBackup";
const FOR_S3_BACKUP: &str = "arn:aws:iam::aws:policy/AWSBackupServiceRolePolicyForS3Backup";
const FOR_RESTORES: &str =
    "arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForRestores";
const VIEW_ONLY: &str = "arn:aws:iam::aws:policy/job-function/ViewOnlyAccess";

/// A policy ARN of THIS ACCOUNT that names no policy the account holds, for the contrast
/// row. The account is the authority on its own policies, so this is the one ARN here that
/// resolves to nothing; an ARN of AWS's own namespace is not such a value.
const UNRESOLVED_POLICY: &str = "arn:aws:iam::000000000000:policy/sim2real-never-created-policy";

/// The sentence IAM refuses a `PolicyArn` that resolves to no policy with — its fixed text,
/// which the failed resource's reason carries around the ARN the declaration named.
const NOT_ATTACHABLE: &str = "does not exist or is not attachable.";

/// The windows AWS Backup puts in force for a rule that declares none: 8 hours before an
/// unstarted job is cancelled and 7 days before an unfinished one is
/// (`services/service-com-amazonaws-backup-cryocontrollerusermanager`'s own defaults, as
/// `crate::cloudformation_provisions_backup_resources` reads them).
const DEFAULT_WINDOWS: (i64, i64) = (480, 10_080);

/// The schedule every row's rule declares (`BackupRule`'s `ScheduleExpression`: a cron
/// expression in UTC).
const SCHEDULE_EXPRESSION: &str = "cron(0 5 ? * * *)";

/// The tag the bucket carries and the condition the tag-picking selections match it with
/// (`Condition` supports `STRINGEQUALS` only).
const BACKUP_TAG: (&str, &str) = ("backup", "daily");
const STRING_EQUALS: &str = "STRINGEQUALS";

/// The server-side encryption the bucket declares, and the versioning status a versioned
/// one reports.
const SSE_ALGORITHM: &str = "AES256";
const VERSIONING_ENABLED: &str = "Enabled";

/// How one row's selection picks the resources it protects.
#[derive(Debug, Clone, Copy)]
enum Picks {
    /// Tag conditions alone.
    Tags,
    /// The ARN of the bucket this same stack minted.
    BucketArn,
    /// Tag conditions with an exclusion.
    TagsExceptLogs,
}

/// One deployment: the estate's name prefix, the published policies its role declares, and
/// the forms the rest of the declaration takes.
struct Row {
    case: &'static str,
    stack: &'static str,
    prefix: &'static str,
    managed_policies: &'static [&'static str],
    /// The windows the rule declares, or `None` to leave AWS Backup's own in force.
    windows: Option<(i64, i64)>,
    versioned: bool,
    picks: Picks,
}

const ROWS: &[Row] = &[
    Row {
        case: "the published pair an S3-protecting Backup role carries",
        stack: "bkp-estate-pair",
        prefix: "bkp-estate-pair",
        managed_policies: &[FOR_BACKUP, FOR_S3_BACKUP],
        windows: None,
        versioned: true,
        picks: Picks::Tags,
    },
    Row {
        case: "one published policy, under /service-role/, and declared windows",
        stack: "bkp-estate-single",
        prefix: "bkp-estate-single",
        managed_policies: &[FOR_BACKUP],
        windows: Some((60, 240)),
        versioned: false,
        picks: Picks::BucketArn,
    },
    Row {
        case: "four published policies spanning three paths",
        stack: "bkp-estate-wide",
        prefix: "bkp-estate-wide",
        managed_policies: &[FOR_BACKUP, FOR_S3_BACKUP, FOR_RESTORES, VIEW_ONLY],
        windows: None,
        versioned: true,
        picks: Picks::TagsExceptLogs,
    },
];

/// The contrast row: the same estate whose role names one ARN this account holds no policy
/// under, which is the only declaration here that must fail its resource.
const UNRESOLVED_ROW: Row = Row {
    case: "a published policy beside an ARN this account holds no policy under",
    stack: "bkp-estate-absent",
    prefix: "bkp-estate-absent",
    managed_policies: &[FOR_BACKUP, UNRESOLVED_POLICY],
    windows: None,
    versioned: true,
    picks: Picks::Tags,
};

/// The emulator as it is ASSEMBLED, on one engine: CloudFormation provisions each declared
/// resource through the in-process callback, and IAM, AWS Backup and Amazon S3 are the
/// services that really hold what it created.
fn build_router() -> MultiServiceRouter {
    let mut router = aws_emulator_router::build_router(aws_emulator_router::new_engine());
    router.set_request_authentication(false);
    router
}

/// Post one awsQuery form body to `signing_name`.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(&str, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One CloudFormation action, which must answer 200.
async fn cloudformation(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, String)],
) -> String {
    let (status, body) = query(
        router,
        "cloudformation",
        CLOUDFORMATION_VERSION,
        action,
        members,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must answer 200, got {status} with {body}"
    );
    body
}

/// One IAM action, with whatever status it answered.
async fn iam(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, String)],
) -> (u16, String) {
    query(router, "iam", IAM_VERSION, action, members).await
}

/// One AWS Backup read (`restJson1`: a method and a URI of its own), which must answer 200.
async fn backup(router: &MultiServiceRouter, case: &str, uri: &str) -> Value {
    let host = format!("backup.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("https://{host}{uri}"))
        .header("host", host)
        .header("authorization", authorization("backup"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: AWS Backup GET {uri} must answer 200, got {status} with {body}"
    );
    serde_json::from_str(&body).unwrap_or(Value::Null)
}

/// One Amazon S3 request against a bucket path, with whatever status it answered.
async fn s3(router: &MultiServiceRouter, method: &str, uri: &str) -> (u16, String) {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", host)
        .header("authorization", authorization("s3"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// The name every resource of one row's estate carries, as the template's `Fn::Sub` of the
/// supplied `NamePrefix` resolves it.
fn named(row: &Row, part: &str) -> String {
    format!("{}-{part}", row.prefix)
}

/// The tag conditions a tag-picking selection states.
fn list_of_tags() -> Value {
    json!([{
        "ConditionType": STRING_EQUALS,
        "ConditionKey": BACKUP_TAG.0,
        "ConditionValue": BACKUP_TAG.1
    }])
}

/// The template one row deploys: the reference estate — a bucket, a vault, the service role
/// granted by the row's managed policies, a one-rule plan targeting the vault, and a
/// selection that acts as the role and picks the row's way.
fn template(row: &Row) -> String {
    let mut bucket = json!({
        "BucketName": {"Fn::Sub": "${NamePrefix}-data"},
        "BucketEncryption": {"ServerSideEncryptionConfiguration": [
            {"ServerSideEncryptionByDefault": {"SSEAlgorithm": SSE_ALGORITHM}}
        ]},
        "Tags": [{"Key": BACKUP_TAG.0, "Value": BACKUP_TAG.1}]
    });
    if row.versioned {
        bucket["VersioningConfiguration"] = json!({"Status": VERSIONING_ENABLED});
    }

    let mut rule = json!({
        "RuleName": {"Fn::Sub": "${NamePrefix}-daily"},
        "TargetBackupVault": {"Ref": "BackupVault"},
        "ScheduleExpression": SCHEDULE_EXPRESSION
    });
    if let Some((start, completion)) = row.windows {
        rule["StartWindowMinutes"] = json!(start);
        rule["CompletionWindowMinutes"] = json!(completion);
    }

    let mut selection = json!({
        "SelectionName": {"Fn::Sub": "${NamePrefix}-selection"},
        "IamRoleArn": {"Fn::GetAtt": ["BackupRole", "Arn"]}
    });
    match row.picks {
        Picks::Tags => {
            selection["ListOfTags"] = list_of_tags();
        }
        Picks::BucketArn => {
            selection["Resources"] = json!([{"Fn::GetAtt": ["DataBucket", "Arn"]}]);
        }
        Picks::TagsExceptLogs => {
            selection["ListOfTags"] = list_of_tags();
            selection["NotResources"] = json!([{"Fn::Sub": "arn:aws:s3:::${NamePrefix}-logs"}]);
        }
    }

    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "an AWS Backup estate whose service role is granted by published managed policies",
        "Parameters": {"NamePrefix": {"Type": "String"}},
        "Resources": {
            "DataBucket": {"Type": "AWS::S3::Bucket", "Properties": bucket},
            "BackupVault": {"Type": "AWS::Backup::BackupVault", "Properties": {
                "BackupVaultName": {"Fn::Sub": "${NamePrefix}-vault"}
            }},
            "BackupRole": {"Type": "AWS::IAM::Role", "Properties": {
                "RoleName": {"Fn::Sub": "${NamePrefix}-role"},
                "AssumeRolePolicyDocument": {"Version": "2012-10-17", "Statement": [{
                    "Effect": "Allow",
                    "Principal": {"Service": "backup.amazonaws.com"},
                    "Action": "sts:AssumeRole"
                }]},
                "ManagedPolicyArns": row.managed_policies
            }},
            "BackupPlan": {"Type": "AWS::Backup::BackupPlan", "Properties": {
                "BackupPlan": {
                    "BackupPlanName": {"Fn::Sub": "${NamePrefix}-plan"},
                    "BackupPlanRule": [rule]
                }
            }},
            "BackupSelection": {"Type": "AWS::Backup::BackupSelection", "Properties": {
                "BackupPlanId": {"Ref": "BackupPlan"},
                "BackupSelection": selection
            }}
        },
        "Outputs": {
            "BucketName": {"Value": {"Ref": "DataBucket"}},
            "BackupVaultName": {"Value": {"Ref": "BackupVault"}},
            "BackupPlanId": {"Value": {"Ref": "BackupPlan"}},
            "RuleName": {"Value": {"Fn::Sub": "${NamePrefix}-daily"}},
            "BackupRoleArn": {"Value": {"Fn::GetAtt": ["BackupRole", "Arn"]}},
            "SelectionId": {"Value": {"Ref": "BackupSelection"}}
        }
    })
    .to_string()
}

/// Deploy one row's estate and answer the `DescribeStacks` body of the TERMINAL status it
/// settled at, with that status.
async fn deploy(router: &MultiServiceRouter, row: &Row) -> (String, String) {
    let case = row.case;
    cloudformation(
        router,
        case,
        "CreateStack",
        &[
            ("StackName", row.stack.to_string()),
            ("TemplateBody", template(row)),
            ("Parameters.member.1.ParameterKey", "NamePrefix".to_string()),
            ("Parameters.member.1.ParameterValue", row.prefix.to_string()),
            // The declaration names the role it creates, which is what this capability
            // covers.
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM".to_string()),
        ],
    )
    .await;

    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = cloudformation(
            router,
            case,
            "DescribeStacks",
            &[("StackName", row.stack.to_string())],
        )
        .await;
        let status = opt_element(&described, "StackStatus").unwrap_or_default();
        if !status.ends_with(IN_PROGRESS) || Instant::now() >= giving_up_at {
            return (status, described);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One stack `Output`, or the case's failure.
fn output(case: &str, described: &str, key: &str) -> String {
    outputs_of(described)
        .get(key)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the stack must publish {key}, got {described}"))
}

/// A JSON member as a string, or `"<unset>"` when it is absent — so an assertion reports a
/// missing member rather than panicking on it.
fn text(body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or("<unset>")
        .to_string()
}

/// The friendly name a published policy ARN spells: the segment after its path.
fn policy_name_of(arn: &str) -> String {
    arn.rsplit('/')
        .next()
        .expect("a managed policy ARN carries a name")
        .to_string()
}

/// RULE: a role whose `ManagedPolicyArns` name policies of AWS's published namespace is
/// provisioned carrying exactly them, so the estate deploys, publishes every declared
/// output, and each resource resolves in the service that owns it under the identifier that
/// service minted.
#[tokio::test]
async fn a_backup_estate_granted_by_published_policies_deploys_and_resolves() {
    // ONE assembled emulator for the whole table: each row names its own stack and its own
    // resources, so no row can see another's.
    let router = build_router();

    for row in ROWS {
        let case = row.case;
        let (status, described) = deploy(&router, row).await;
        let events = cloudformation(
            &router,
            case,
            "DescribeStackEvents",
            &[("StackName", row.stack.to_string())],
        )
        .await;
        assert_eq!(
            status, CREATE_COMPLETE,
            "case {case:?}: the estate must reach {CREATE_COMPLETE}, got {status} with \
             {described}; events {events}"
        );

        // IAM is the only side that can say what the role carries: exactly the published
        // policies the declaration named, each under the friendly name its ARN spells.
        let role = named(row, "role");
        let (http_status, listed) = iam(
            &router,
            "ListAttachedRolePolicies",
            &[("RoleName", role.clone())],
        )
        .await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: ListAttachedRolePolicies must answer 200, got {http_status} {listed}"
        );
        let expected: BTreeMap<String, String> = row
            .managed_policies
            .iter()
            .map(|arn| ((*arn).to_string(), policy_name_of(arn)))
            .collect();
        let reported = pairs_of(&listed, "PolicyArn", "PolicyName");
        assert_eq!(
            reported, expected,
            "case {case:?}: IAM must report the published attachments the declaration named, \
             got {reported:?}"
        );

        let (http_status, fetched) = iam(&router, "GetRole", &[("RoleName", role.clone())]).await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: GetRole must answer 200, got {http_status} {fetched}"
        );
        let role_arn = opt_element(&fetched, "Arn").unwrap_or_else(|| {
            panic!("case {case:?}: GetRole must report the role's ARN, got {fetched}")
        });
        assert_eq!(
            output(case, &described, "BackupRoleArn"),
            role_arn,
            "case {case:?}: the stack must publish the ARN IAM minted for the role, got \
             {described}"
        );

        // The estate's own outputs, each read back from the service that owns the resource.
        let bucket = named(row, "data");
        let vault = named(row, "vault");
        let rule_name = named(row, "daily");
        assert_eq!(
            (
                output(case, &described, "BucketName"),
                output(case, &described, "BackupVaultName"),
                output(case, &described, "RuleName"),
            ),
            (bucket.clone(), vault.clone(), rule_name.clone()),
            "case {case:?}: the stack must publish the names its declaration resolved to, got \
             {described}"
        );

        // AWS Backup holds the plan the stack published, with the one rule the template
        // declared and the windows in force for it.
        let plan_id = output(case, &described, "BackupPlanId");
        let plan = backup(&router, case, &format!("/backup/plans/{plan_id}")).await;
        assert_eq!(
            text(&plan, "BackupPlanId"),
            plan_id,
            "case {case:?}: GetBackupPlan must resolve the id the stack published, got {plan}"
        );
        let body = &plan["BackupPlan"];
        assert_eq!(
            text(body, "BackupPlanName"),
            named(row, "plan"),
            "case {case:?}: the plan must carry the name the template declared, got {plan}"
        );
        let rules = body["Rules"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            rules.len(),
            1,
            "case {case:?}: the plan must carry exactly the one declared rule, got {plan}"
        );
        let rule = &rules[0];
        assert_eq!(
            (
                text(rule, "RuleName"),
                text(rule, "TargetBackupVaultName"),
                text(rule, "ScheduleExpression"),
            ),
            (
                rule_name.clone(),
                vault.clone(),
                SCHEDULE_EXPRESSION.to_string(),
            ),
            "case {case:?}: the rule must carry what the template declared, got {plan}"
        );
        let expected_windows = row.windows.unwrap_or(DEFAULT_WINDOWS);
        assert_eq!(
            (
                rule["StartWindowMinutes"].as_i64(),
                rule["CompletionWindowMinutes"].as_i64(),
            ),
            (Some(expected_windows.0), Some(expected_windows.1)),
            "case {case:?}: the rule must carry the windows in force ({expected_windows:?}), \
             got {plan}"
        );

        // The selection AWS Backup holds for that plan acts as the role IAM minted — a
        // selection naming a role that does not exist is refused by that service, so this is
        // what says the dependency resolved to a real role.
        let selection_id = output(case, &described, "SelectionId");
        let listed = backup(&router, case, &format!("/backup/plans/{plan_id}/selections")).await;
        let ids: Vec<String> = listed["BackupSelectionsList"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|entry| text(entry, "SelectionId"))
            .collect();
        assert_eq!(
            ids,
            vec![selection_id.clone()],
            "case {case:?}: ListBackupSelections must report exactly the selection the stack \
             published, got {listed}"
        );
        let selection = backup(
            &router,
            case,
            &format!("/backup/plans/{plan_id}/selections/{selection_id}"),
        )
        .await;
        let declared = &selection["BackupSelection"];
        assert_eq!(
            (text(declared, "SelectionName"), text(declared, "IamRoleArn")),
            (named(row, "selection"), role_arn.clone()),
            "case {case:?}: the selection must act as the role the stack minted, got {selection}"
        );

        // AWS Backup holds the vault the plan targets, encrypted under a KMS key of this
        // Region.
        let described_vault = backup(&router, case, &format!("/backup-vaults/{vault}")).await;
        assert_eq!(
            text(&described_vault, "BackupVaultName"),
            vault,
            "case {case:?}: DescribeBackupVault must resolve the vault the stack published, \
             got {described_vault}"
        );
        let key = text(&described_vault, "EncryptionKeyArn");
        assert!(
            key.starts_with(&format!("arn:aws:kms:{REGION}:")),
            "case {case:?}: the vault must publish a KMS key ARN of {REGION}, got \
             {described_vault}"
        );

        // Amazon S3 holds the bucket the estate protects, with the configuration the
        // declaration asked for.
        let (http_status, body) = s3(&router, "HEAD", &format!("/{bucket}")).await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: HeadBucket on the stack's bucket must answer 200, got {http_status} \
             {body}"
        );
        let (http_status, versioning) = s3(&router, "GET", &format!("/{bucket}?versioning")).await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: GetBucketVersioning must answer 200, got {http_status} {versioning}"
        );
        assert_eq!(
            opt_element(&versioning, "Status").as_deref(),
            row.versioned.then_some(VERSIONING_ENABLED),
            "case {case:?}: the declared versioning must be the one S3 reports, got {versioning}"
        );
        let (http_status, encryption) = s3(&router, "GET", &format!("/{bucket}?encryption")).await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: GetBucketEncryption must answer 200, got {http_status} {encryption}"
        );
        assert_eq!(
            opt_element(&encryption, "SSEAlgorithm").as_deref(),
            Some(SSE_ALGORITHM),
            "case {case:?}: the declared default encryption must have reached S3, got \
             {encryption}"
        );
        let (http_status, tagging) = s3(&router, "GET", &format!("/{bucket}?tagging")).await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: GetBucketTagging must answer 200, got {http_status} {tagging}"
        );
        let tags = tag_set_of(&tagging);
        assert_eq!(
            tags.get(BACKUP_TAG.0).map(String::as_str),
            Some(BACKUP_TAG.1),
            "case {case:?}: the declared tag must have reached S3, got {tags:?}"
        );
    }
}

/// RULE: the refusal is reserved for an ARN that resolves to NO policy — so the same estate
/// whose role names one of those does not deploy, and the reason the stack reports names
/// that ARN with IAM's own sentence.
#[tokio::test]
async fn an_estate_role_naming_a_policy_that_resolves_to_nothing_rolls_back() {
    let router = build_router();
    let row = &UNRESOLVED_ROW;
    let case = row.case;

    let (status, described) = deploy(&router, row).await;
    assert_eq!(
        status, ROLLBACK_COMPLETE,
        "case {case:?}: a declaration naming no policy must not deploy, got {status} with \
         {described}"
    );
    assert_eq!(
        outputs_of(&described),
        BTreeMap::new(),
        "case {case:?}: a rolled-back stack publishes no outputs, got {described}"
    );

    let events = cloudformation(
        &router,
        case,
        "DescribeStackEvents",
        &[("StackName", row.stack.to_string())],
    )
    .await;
    assert!(
        events.contains(UNRESOLVED_POLICY) && events.contains(NOT_ATTACHABLE),
        "case {case:?}: the failed resource's reason must carry IAM's refusal of \
         {UNRESOLVED_POLICY:?}, got {events}"
    );
    // The published ARN the same declaration names is NOT what failed: the refusal is the
    // account's own ARN, and nothing in AWS's namespace appears in a reason at all.
    assert!(
        !events.contains(&format!("Policy {FOR_BACKUP} {NOT_ATTACHABLE}")),
        "case {case:?}: the published policy must not be reported as unresolvable, got {events}"
    );
}
