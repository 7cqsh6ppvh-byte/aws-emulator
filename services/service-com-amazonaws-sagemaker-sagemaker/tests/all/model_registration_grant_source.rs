// SPDX-License-Identifier: CC0-1.0

//! WHERE the grant that lets a model's execution role read its model data comes from, and what
//! a registration does with a permission set IAM cannot decide at all — driven end to end over
//! the wire with SageMaker, Amazon S3 and IAM on ONE shared engine, the way the router mounts
//! every service.
//!
//! THE RULE UNDER TEST: a hosting registration resolves the read of each container's model data
//! AS the execution role by asking IAM and Amazon S3 themselves, and refuses only what they
//! ANSWERED about it. So the grant's SOURCE is immaterial — an inline policy and an attached
//! customer-managed policy that allow the object read are both registered — a permission set IAM
//! answers says nothing about the read, or explicitly denies it, is refused with the
//! could-not-access sentence, and a permission set IAM cannot decide AT ALL — a role carrying an
//! attached AWS-managed policy whose document this emulator's catalog does not hold — withholds
//! nothing, so the registration is served HTTP 200 with the minted `ModelArn` and reads back
//! through `DescribeModel`.
//!
//! That last row is the one a client building a SageMaker execution role actually takes: it
//! attaches the published full-access policy rather than writing a document of its own, so a
//! registration made around such a role must not be refused for a grant nobody wrote down.
//!
//! The rows span what the rule generalises over: which document carries the grant (none, an
//! inline policy, an attached customer-managed policy, an attached AWS-managed policy whose
//! document is not held, and the combinations of those), the effect and the resource the
//! statement names, the action it allows, and how many containers the model registers.
//!
//! The sibling suite [`crate::model_artifact_admission`] drives the OTHER half of the same
//! question — the location itself and the artifact bucket's own policy — so its harness is
//! reused here rather than copied.

use serde_json::{json, Value};

use crate::model_artifact_admission::{error_code, message, role_arn, trust_for, Emulator};
use crate::model_artifact_admission::{ACCOUNT, REGION};

/// The service principal a SageMaker execution role's trust document admits.
const SERVICE_PRINCIPAL: &str = service_com_amazonaws_sagemaker_sagemaker::state::SERVICE_PRINCIPAL;

/// The bucket every row's model data lives in.
const BUCKET: &str = "sagemaker-grant-sources";

/// The keys the artifacts live at: the second is reached only by the pipeline row.
const ARTIFACT_KEYS: [&str; 2] = ["registered/first.tar.gz", "registered/second.tar.gz"];

/// A bucket no row's model data is in, so a grant scoped to it allows the read of nothing a
/// row names.
const OTHER_BUCKET: &str = "sagemaker-elsewhere";

/// The AWS-managed policy a client building a SageMaker execution role attaches to it. Its
/// ARN is the one IAM's own published catalog answers for that policy name
/// (`AmazonSageMakerFullAccess` in
/// `service-com-amazonaws-iam-awsidentitymanagementv20100508/src/state/managed_policy_catalog`),
/// and that catalog entry carries NO document — which is exactly the condition this suite is
/// about: a grant this emulator holds no text for.
const AWS_MANAGED_POLICY: &str = "arn:aws:iam::aws:policy/AmazonSageMakerFullAccess";

/// A second AWS-published policy of the same family, to show the rule is about an attachment
/// whose document is not held rather than about one policy name. Same catalog source.
const OTHER_AWS_MANAGED_POLICY: &str = "arn:aws:iam::aws:policy/AmazonSageMakerReadOnly";

/// One identity-based statement, built from the parts the rows vary.
fn grant(effect: &str, action: Value, resource: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": effect,
            "Action": action,
            "Resource": resource,
        }],
    })
}

/// The statement that allows the read SageMaker makes under the role: `s3:GetObject` on the
/// objects of the artifact bucket.
fn allows_the_read() -> Value {
    grant("Allow", json!("s3:GetObject"), &format!("arn:aws:s3:::{BUCKET}/*"))
}

/// A container naming the model's inference image and the location its model data lives at.
fn container(key: &str) -> Value {
    json!({
        "Image": format!("{ACCOUNT}.dkr.ecr.{REGION}.amazonaws.com/inference:1"),
        "ModelDataUrl": format!("s3://{BUCKET}/{key}"),
    })
}

/// One row: the documents the role carries, how many containers the model registers, and
/// whether the registration must be refused.
struct Row {
    case: &'static str,
    /// The document stored on the role with `PutRolePolicy`.
    inline: Option<Value>,
    /// The document created with `CreatePolicy` and attached with `AttachRolePolicy`.
    customer_managed: Option<Value>,
    /// The AWS-published policy ARNs attached to the role, whose documents the catalog holds
    /// none of.
    aws_managed: &'static [&'static str],
    /// How many of [`ARTIFACT_KEYS`] the model's containers name.
    containers: usize,
    refused: bool,
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a role carrying no permissions policy at all",
            inline: None,
            customer_managed: None,
            aws_managed: &[],
            containers: 1,
            refused: true,
        },
        Row {
            case: "an inline policy allowing the object read",
            inline: Some(allows_the_read()),
            customer_managed: None,
            aws_managed: &[],
            containers: 1,
            refused: false,
        },
        Row {
            case: "an inline policy allowing the read of another bucket only",
            inline: Some(grant(
                "Allow",
                json!("s3:GetObject"),
                &format!("arn:aws:s3:::{OTHER_BUCKET}/*"),
            )),
            customer_managed: None,
            aws_managed: &[],
            containers: 1,
            refused: true,
        },
        Row {
            case: "an inline policy explicitly denying the object read",
            inline: Some(grant(
                "Deny",
                json!("s3:GetObject"),
                &format!("arn:aws:s3:::{BUCKET}/*"),
            )),
            customer_managed: None,
            aws_managed: &[],
            containers: 1,
            refused: true,
        },
        Row {
            case: "a customer-managed policy attached, allowing the object read",
            inline: None,
            customer_managed: Some(allows_the_read()),
            aws_managed: &[],
            containers: 1,
            refused: false,
        },
        Row {
            case: "a customer-managed policy attached, allowing a write and no read",
            inline: None,
            customer_managed: Some(grant(
                "Allow",
                json!("s3:PutObject"),
                &format!("arn:aws:s3:::{BUCKET}/*"),
            )),
            aws_managed: &[],
            containers: 1,
            refused: true,
        },
        Row {
            case: "a customer-managed allow beside an inline explicit deny",
            inline: Some(grant(
                "Deny",
                json!("s3:GetObject"),
                &format!("arn:aws:s3:::{BUCKET}/*"),
            )),
            customer_managed: Some(allows_the_read()),
            aws_managed: &[],
            containers: 1,
            refused: true,
        },
        Row {
            case: "an AWS-managed policy attached whose document the catalog does not hold",
            inline: None,
            customer_managed: None,
            aws_managed: &[AWS_MANAGED_POLICY],
            containers: 1,
            refused: false,
        },
        Row {
            case: "another AWS-published policy of the same family attached",
            inline: None,
            customer_managed: None,
            aws_managed: &[OTHER_AWS_MANAGED_POLICY],
            containers: 1,
            refused: false,
        },
        Row {
            case: "two AWS-published policies attached, over a two-container pipeline",
            inline: None,
            customer_managed: None,
            aws_managed: &[AWS_MANAGED_POLICY, OTHER_AWS_MANAGED_POLICY],
            containers: 2,
            refused: false,
        },
        Row {
            case: "an inline allow beside an AWS-managed policy whose document is not held",
            inline: Some(allows_the_read()),
            customer_managed: None,
            aws_managed: &[AWS_MANAGED_POLICY],
            containers: 1,
            refused: false,
        },
    ]
}

/// SageMaker's own sentence for model data it could not read AS the execution role: the
/// location the caller named, the role the request supplied and the Region it addressed.
fn could_not_access(location: &str, role: &str) -> String {
    format!(
        "Could not access model data at {location}. Please ensure that the role \"{role}\" \
         exists and that its trust relationship policy allows the action \"sts:AssumeRole\" for \
         the service principal \"{SERVICE_PRINCIPAL}\". Also ensure that the role has \
         \"s3:GetObject\" permissions and that the object is located in {REGION}. If your Model \
         uses multiple models or uncompressed models, please ensure that the role has \
         \"s3:ListBucket\" permission."
    )
}

/// Create the customer-managed policy `name` holding `document` and attach it to `role_name`.
async fn given_attached_customer_policy(
    emulator: &Emulator,
    case: &str,
    role_name: &str,
    name: &str,
    document: &Value,
) {
    let (status, body) = emulator
        .iam(
            "CreatePolicy",
            &[
                ("PolicyName", name),
                ("PolicyDocument", &document.to_string()),
            ],
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the managed policy {name} must be created, got {status} {body}"
    );
    let arn = format!("arn:aws:iam::{ACCOUNT}:policy/{name}");
    assert!(
        body.contains(&arn),
        "case {case:?}: CreatePolicy must answer the policy's ARN {arn}, got {body}"
    );
    given_attached_policy(emulator, case, role_name, &arn).await;
}

/// Attach the managed policy `policy_arn` names to `role_name`.
async fn given_attached_policy(emulator: &Emulator, case: &str, role_name: &str, policy_arn: &str) {
    let (status, body) = emulator
        .iam(
            "AttachRolePolicy",
            &[("RoleName", role_name), ("PolicyArn", policy_arn)],
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {policy_arn} must attach to {role_name}, got {status} {body}"
    );
}

/// RULE: the registration refuses a container's model data only on what IAM and Amazon S3
/// ANSWERED about reading it as the execution role — so any document that allows the read
/// registers the model, a permission set that withholds or denies it is refused with the
/// could-not-access sentence, and one IAM cannot decide at all (an attached AWS-managed policy
/// whose document this emulator holds none of) withholds nothing.
#[tokio::test]
async fn the_grants_source_does_not_decide_a_registration() {
    let emulator = Emulator::new();
    emulator.given_bucket(BUCKET).await;
    for key in ARTIFACT_KEYS {
        emulator.given_object(BUCKET, key, "a model archive").await;
    }

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        // One role per row: the permission set under test is a property of the role, and the
        // refusal names the role the request supplied.
        let role_name = format!("grantrole{index}");
        let role = emulator
            .given_role(&role_name, &trust_for(SERVICE_PRINCIPAL))
            .await;
        assert_eq!(
            role,
            role_arn(&role_name),
            "case {case:?}: the role's ARN must be this account's, got {role}"
        );
        if let Some(document) = &row.inline {
            emulator.given_role_policy(&role_name, document).await;
        }
        if let Some(document) = &row.customer_managed {
            given_attached_customer_policy(
                &emulator,
                case,
                &role_name,
                &format!("grantpolicy{index}"),
                document,
            )
            .await;
        }
        for policy_arn in row.aws_managed {
            given_attached_policy(&emulator, case, &role_name, policy_arn).await;
        }

        let name = format!("grantmodel{index}");
        let mut body = json!({ "ModelName": name, "ExecutionRoleArn": role });
        if row.containers == 1 {
            body["PrimaryContainer"] = container(ARTIFACT_KEYS[0]);
        } else {
            body["Containers"] = json!(ARTIFACT_KEYS[..row.containers]
                .iter()
                .map(|key| container(key))
                .collect::<Vec<Value>>());
        }
        let (status, answered) = emulator.sagemaker("CreateModel", &body).await;
        let (read_status, read) = emulator
            .sagemaker("DescribeModel", &json!({ "ModelName": name }))
            .await;

        if row.refused {
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, "ValidationException"),
                "case {case:?}: a permission set IAM answers withholds the read must refuse the \
                 registration, got {status} with {answered}"
            );
            assert_eq!(
                message(&answered),
                could_not_access(&format!("s3://{BUCKET}/{}", ARTIFACT_KEYS[0]), &role),
                "case {case:?}: the refusal must name the artifact, the role and the Region, got \
                 {:?}",
                message(&answered)
            );
            assert_eq!(
                read_status, 400,
                "case {case:?}: a refused registration must store nothing, got {read_status} \
                 with {read}"
            );
            continue;
        }

        assert_eq!(
            status, 200,
            "case {case:?}: nothing IAM answered withholds the read, so the registration must \
             be served, got {status} with {answered}"
        );
        let minted = format!("arn:aws:sagemaker:{REGION}:{ACCOUNT}:model/{name}");
        assert_eq!(
            answered.get("ModelArn").and_then(Value::as_str),
            Some(minted.as_str()),
            "case {case:?}: the answer must carry the ModelArn minted from the request's Region, \
             account and ModelName, got {answered}"
        );
        assert_eq!(
            read_status, 200,
            "case {case:?}: the served registration must be readable, got {read_status} with \
             {read}"
        );
        assert_eq!(
            read.get("ModelArn").and_then(Value::as_str),
            Some(minted.as_str()),
            "case {case:?}: DescribeModel must report the same ModelArn, got {read}"
        );
        assert_eq!(
            read.get("ExecutionRoleArn").and_then(Value::as_str),
            Some(role.as_str()),
            "case {case:?}: DescribeModel must report the role the registration named, got {read}"
        );
        let registered: Vec<String> = read
            .get("Containers")
            .and_then(Value::as_array)
            .map(|containers| containers.iter().collect::<Vec<&Value>>())
            .or_else(|| read.get("PrimaryContainer").map(|one| vec![one]))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|one| one.get("ModelDataUrl").and_then(Value::as_str))
            .map(str::to_string)
            .collect();
        let named: Vec<String> = ARTIFACT_KEYS[..row.containers]
            .iter()
            .map(|key| format!("s3://{BUCKET}/{key}"))
            .collect();
        assert_eq!(
            registered, named,
            "case {case:?}: DescribeModel must report every container's model data, got {read}"
        );
    }
}
