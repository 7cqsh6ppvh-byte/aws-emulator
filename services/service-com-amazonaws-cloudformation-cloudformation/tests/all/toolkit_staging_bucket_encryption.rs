// SPDX-License-Identifier: CC0-1.0

//! The DEFAULT ENCRYPTION a toolkit bootstrap's staging bucket carries, as the bucket the
//! deployment created reports it and as the writes that inherit it are stored under.
//!
//! RULE: the `BucketEncryption` an `AWS::S3::Bucket` declaration RESOLVED to is the bucket's
//! whole default-encryption configuration in Amazon S3 — the `SSEAlgorithm` and the
//! `KMSMasterKeyID` each as the value the template's intrinsics left, a member that resolved
//! away left out, and the rule's own `BucketKeyEnabled` materialised at its documented off state
//! — so the bucket reports exactly that rule and a later write that names no encryption of its
//! own is stored under it. Nothing about the SPELLING changes it: a member written as a literal,
//! a member chosen by an `Fn::If` NESTED inside another `Fn::If`, the JSON and the YAML spelling
//! of the same declaration, and a deployment made through a change set rather than `CreateStack`
//! all install the same configuration.
//!
//! That is the declaration `cdk bootstrap` gives its staging bucket: the algorithm is named as a
//! literal and the key as a conditional over two conditions whose default branch resolves to
//! `AWS::NoValue` ("removes the corresponding resource property"), so the bucket is encrypted
//! under the Amazon Web Services managed key — and the toolkit states the bucket's other
//! sub-resource configurations beside it, which is why every row also asserts that a sibling
//! configuration reached Amazon S3 rather than only the encryption.
//!
//! The rows differ along what the rule generalises over: WHICH algorithm the declaration names
//! (SSE-KMS, dual-layer SSE-KMS, and nothing at all), which branch the nested conditional takes
//! (the member resolved away, or the ARN of the key the SAME stack created), the template
//! SPELLING (JSON and YAML), the deployment path (`CreateStack` and a change set), and whether
//! the declaration states the toolkit's other sub-resources beside the encryption.
//!
//! Every expected value is computed from what the row declares, except the created key's
//! identity, which is KMS's to mint and which the stack publishes as an output.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_lifecycle::{create_change_set, describe_change_set, execute_change_set};
use crate::stack_lifecycle::{
    create_stack, member, router, settled_stack, wait_for_the_transition, xml_blocks, xml_text,
    ACCOUNT_ID, REGION,
};
use crate::stack_resource_provisioning::{output_value, s3};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The header Amazon S3 reports an object's server-side encryption in.
const SSE_HEADER: &str = "x-amz-server-side-encryption";

/// The `ServerSideEncryption` value a bucket with no SSE-KMS default of its own stores an object
/// under: "by default, all buckets have a default encryption configuration that uses server-side
/// encryption with Amazon S3 managed keys (SSE-S3)" (`GetBucketEncryption`).
const AES256: &str = "AES256";

/// The two SSE-KMS algorithms a declaration may name.
const KMS: &str = "aws:kms";
const DUAL_LAYER_KMS: &str = "aws:kms:dsse";

/// One default-encryption rule as `GetBucketEncryption` reports it, in the members a declaration
/// can state plus the rule's own Bucket Key switch.
#[derive(Debug, PartialEq, Eq)]
struct ReportedRule {
    algorithm: Option<String>,
    kms_key: Option<String>,
    bucket_key: Option<String>,
}

/// The rules one `GetBucketEncryption` body reports, in document order.
fn reported_rules(body: &str) -> Vec<ReportedRule> {
    xml_blocks(body, "Rule")
        .iter()
        .map(|rule| ReportedRule {
            algorithm: xml_text(rule, "SSEAlgorithm"),
            kms_key: xml_text(rule, "KMSMasterKeyID"),
            bucket_key: xml_text(rule, "BucketKeyEnabled"),
        })
        .collect()
}

/// The rule a row EXPECTS: the algorithm and key its declaration resolved to, with
/// `BucketKeyEnabled` materialised at the state a rule that names none is in force with
/// ("General purpose buckets - By default, S3 Bucket Key is not enabled",
/// `ServerSideEncryptionRule$BucketKeyEnabled`).
fn rule(algorithm: &str, kms_key: Option<&str>) -> ReportedRule {
    ReportedRule {
        algorithm: Some(algorithm.to_string()),
        kms_key: kms_key.map(str::to_string),
        bucket_key: Some("false".to_string()),
    }
}

/// The key policy the declaration gives the key it creates: the account's own identities may use
/// it, which is what lets a publishing caller write under it.
fn key_policy() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "Default",
            "Effect": "Allow",
            "Principal": {"AWS": {"Ref": "AWS::AccountId"}},
            "Action": "kms:*",
            "Resource": "*",
        }],
    })
}

/// The staging bucket's declaration as a toolkit bootstrap writes it: the algorithm named as a
/// LITERAL and the key as an `Fn::If` whose else-branch is another `Fn::If`, beside the other
/// sub-resource configurations the toolkit states for the bucket.
fn staging_bucket_properties(algorithm: &str, siblings: bool) -> Value {
    let mut properties = json!({
        "BucketName": {
            "Fn::If": [
                "HasCustomFileAssetsBucketName",
                {"Fn::Sub": "${FileAssetsBucketName}"},
                {"Fn::Sub": "cdk-${Qualifier}-assets-${AWS::AccountId}-${AWS::Region}"},
            ],
        },
        "BucketEncryption": {
            "ServerSideEncryptionConfiguration": [{
                "ServerSideEncryptionByDefault": {
                    "SSEAlgorithm": algorithm,
                    "KMSMasterKeyID": {
                        "Fn::If": [
                            "CreateNewKey",
                            {"Fn::Sub": "${FileAssetsBucketEncryptionKey.Arn}"},
                            {"Fn::If": [
                                "UseAwsManagedKey",
                                {"Ref": "AWS::NoValue"},
                                {"Fn::Sub": "${FileAssetsBucketKmsKeyId}"},
                            ]},
                        ],
                    },
                },
            }],
        },
    });
    if siblings {
        properties["AccessControl"] = json!("Private");
        properties["PublicAccessBlockConfiguration"] = json!({
            "BlockPublicAcls": true,
            "BlockPublicPolicy": true,
            "IgnorePublicAcls": true,
            "RestrictPublicBuckets": true,
        });
        properties["VersioningConfiguration"] = json!({"Status": "Enabled"});
        properties["LifecycleConfiguration"] = json!({
            "Rules": [{
                "Id": "CleanupOldVersions",
                "Status": "Enabled",
                "NoncurrentVersionExpiration": {"NoncurrentDays": 30},
            }],
        });
    }
    properties
}

/// The whole toolkit template, in JSON: the conditions the declared key is chosen by, the key
/// resource one of those branches refers to, and the staging bucket itself.
fn json_template(algorithm: &str, siblings: bool, declares_encryption: bool) -> String {
    let mut bucket = json!({
        "Type": "AWS::S3::Bucket",
        "UpdateReplacePolicy": "Retain",
        "DeletionPolicy": "Retain",
        "Properties": staging_bucket_properties(algorithm, siblings),
    });
    if !declares_encryption {
        bucket["Properties"]
            .as_object_mut()
            .expect("the declared properties are an object")
            .remove("BucketEncryption");
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "The toolkit stack a bootstrap installs",
        "Parameters": {
            "Qualifier": {"Type": "String", "Default": "hnb659fds"},
            "FileAssetsBucketName": {"Type": "String", "Default": ""},
            "FileAssetsBucketKmsKeyId": {"Type": "String", "Default": "AWS_MANAGED_KEY"},
        },
        "Conditions": {
            "HasCustomFileAssetsBucketName": {
                "Fn::Not": [{"Fn::Equals": [{"Ref": "FileAssetsBucketName"}, ""]}],
            },
            "CreateNewKey": {"Fn::Equals": [{"Ref": "FileAssetsBucketKmsKeyId"}, ""]},
            "UseAwsManagedKey": {
                "Fn::Equals": [{"Ref": "FileAssetsBucketKmsKeyId"}, "AWS_MANAGED_KEY"],
            },
        },
        "Resources": {
            "FileAssetsBucketEncryptionKey": {
                "Type": "AWS::KMS::Key",
                "Condition": "CreateNewKey",
                "Properties": {"KeyPolicy": key_policy()},
            },
            "StagingBucket": bucket,
        },
        "Outputs": {
            "BucketName": {"Value": {"Ref": "StagingBucket"}},
            "KeyArn": {
                "Condition": "CreateNewKey",
                "Value": {"Fn::GetAtt": ["FileAssetsBucketEncryptionKey", "Arn"]},
            },
        },
    })
    .to_string()
}

/// The same declaration in the YAML spelling a toolkit's own template file is written in, with
/// the nested conditional in block form.
const YAML_TEMPLATE: &str = concat!(
    "AWSTemplateFormatVersion: '2010-09-09'\n",
    "Description: The toolkit stack a bootstrap installs\n",
    "Parameters:\n",
    "  Qualifier:\n",
    "    Type: String\n",
    "    Default: hnb659fds\n",
    "  FileAssetsBucketKmsKeyId:\n",
    "    Type: String\n",
    "    Default: AWS_MANAGED_KEY\n",
    "Conditions:\n",
    "  CreateNewKey:\n",
    "    Fn::Equals:\n",
    "      - Ref: FileAssetsBucketKmsKeyId\n",
    "      - ''\n",
    "  UseAwsManagedKey:\n",
    "    Fn::Equals:\n",
    "      - Ref: FileAssetsBucketKmsKeyId\n",
    "      - AWS_MANAGED_KEY\n",
    "Resources:\n",
    "  FileAssetsBucketEncryptionKey:\n",
    "    Type: AWS::KMS::Key\n",
    "    Condition: CreateNewKey\n",
    "    Properties:\n",
    "      KeyPolicy:\n",
    "        Version: '2012-10-17'\n",
    "        Statement:\n",
    "          - Sid: Default\n",
    "            Effect: Allow\n",
    "            Principal:\n",
    "              AWS:\n",
    "                Ref: AWS::AccountId\n",
    "            Action: 'kms:*'\n",
    "            Resource: '*'\n",
    "  StagingBucket:\n",
    "    Type: AWS::S3::Bucket\n",
    "    UpdateReplacePolicy: Retain\n",
    "    DeletionPolicy: Retain\n",
    "    Properties:\n",
    "      BucketName:\n",
    "        Fn::Sub: cdk-${Qualifier}-assets-${AWS::AccountId}-${AWS::Region}\n",
    "      BucketEncryption:\n",
    "        ServerSideEncryptionConfiguration:\n",
    "          - ServerSideEncryptionByDefault:\n",
    "              SSEAlgorithm: 'aws:kms'\n",
    "              KMSMasterKeyID:\n",
    "                Fn::If:\n",
    "                  - CreateNewKey\n",
    "                  - Fn::Sub: '${FileAssetsBucketEncryptionKey.Arn}'\n",
    "                  - Fn::If:\n",
    "                      - UseAwsManagedKey\n",
    "                      - Ref: AWS::NoValue\n",
    "                      - Fn::Sub: '${FileAssetsBucketKmsKeyId}'\n",
    "      VersioningConfiguration:\n",
    "        Status: Enabled\n",
    "Outputs:\n",
    "  BucketName:\n",
    "    Value:\n",
    "      Ref: StagingBucket\n",
);

/// How the deployment reaches CloudFormation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deployment {
    CreateStack,
    ChangeSet,
}

/// Which key the deployment points the staging bucket at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeclaredKey {
    /// The managed key, so the nested conditional resolves the member away.
    AwsManaged,
    /// A key the stack itself creates, so the conditional resolves to the ARN KMS minted.
    CreatedByTheStack,
}

impl DeclaredKey {
    /// The `FileAssetsBucketKmsKeyId` value each branch is taken by: the sentinel the toolkit's
    /// own template compares against, and the empty value that asks the stack to create a key.
    fn parameter_value(self) -> &'static str {
        match self {
            Self::AwsManaged => "AWS_MANAGED_KEY",
            Self::CreatedByTheStack => "",
        }
    }
}

/// One row: the case, the stack, the qualifier its bucket name is composed from, what it
/// declares, which key it names and how it is deployed.
struct Row {
    case: &'static str,
    stack: &'static str,
    qualifier: &'static str,
    algorithm: &'static str,
    declares_encryption: bool,
    siblings: bool,
    yaml: bool,
    key: DeclaredKey,
    deployment: Deployment,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the toolkit declaration, whose conditional key resolves away",
            stack: "toolkit-sse-managed",
            qualifier: "hnb659fds",
            algorithm: KMS,
            declares_encryption: true,
            siblings: true,
            yaml: false,
            key: DeclaredKey::AwsManaged,
            deployment: Deployment::CreateStack,
        },
        Row {
            case: "the same declaration deployed through a change set",
            stack: "toolkit-sse-change-set",
            qualifier: "changeset",
            algorithm: KMS,
            declares_encryption: true,
            siblings: true,
            yaml: false,
            key: DeclaredKey::AwsManaged,
            deployment: Deployment::ChangeSet,
        },
        Row {
            case: "the same declaration in the YAML spelling",
            stack: "toolkit-sse-yaml",
            qualifier: "yamlspelling",
            algorithm: KMS,
            declares_encryption: true,
            siblings: false,
            yaml: true,
            key: DeclaredKey::AwsManaged,
            deployment: Deployment::CreateStack,
        },
        Row {
            case: "a dual-layer SSE-KMS default over the managed key",
            stack: "toolkit-sse-dual-layer",
            qualifier: "dsse",
            algorithm: DUAL_LAYER_KMS,
            declares_encryption: true,
            siblings: true,
            yaml: false,
            key: DeclaredKey::AwsManaged,
            deployment: Deployment::CreateStack,
        },
        Row {
            case: "a key the stack creates, so the nested conditional resolves to its ARN",
            stack: "toolkit-sse-created-key",
            qualifier: "createdkey",
            algorithm: KMS,
            declares_encryption: true,
            siblings: true,
            yaml: false,
            key: DeclaredKey::CreatedByTheStack,
            deployment: Deployment::CreateStack,
        },
        Row {
            case: "no BucketEncryption declared at all, so the bucket's own default stands",
            stack: "toolkit-sse-plain",
            qualifier: "plain",
            algorithm: KMS,
            declares_encryption: false,
            siblings: true,
            yaml: false,
            key: DeclaredKey::AwsManaged,
            deployment: Deployment::CreateStack,
        },
    ]
}

/// The staging bucket's name, which the template composes from the qualifier and the account and
/// Region pseudo parameters.
fn staging_bucket(row: &Row) -> String {
    format!("cdk-{}-assets-{ACCOUNT_ID}-{REGION}", row.qualifier)
}

/// Deploy the row's template and answer the settled `DescribeStacks` body.
async fn deploy(router: &MultiServiceRouter, row: &Row, template: &str) -> String {
    let case = row.case;
    let parameters = [
        member("Parameters.member.1.ParameterKey", "Qualifier"),
        member("Parameters.member.1.ParameterValue", row.qualifier),
        member(
            "Parameters.member.2.ParameterKey",
            "FileAssetsBucketKmsKeyId",
        ),
        member(
            "Parameters.member.2.ParameterValue",
            row.key.parameter_value(),
        ),
    ];

    match row.deployment {
        Deployment::CreateStack => {
            let (http_status, created) =
                create_stack(router, row.stack, template, &parameters).await;
            assert_eq!(
                http_status, 200,
                "case {case:?}: CreateStack must answer 200, got {http_status} {created}"
            );
        }
        Deployment::ChangeSet => {
            let change_set = "toolkit-deploy";
            let mut members = vec![
                member("ChangeSetType", "CREATE"),
                member("TemplateBody", template),
            ];
            members.extend_from_slice(&parameters);
            let (http_status, created) =
                create_change_set(router, row.stack, change_set, &members).await;
            assert_eq!(
                http_status, 200,
                "case {case:?}: CreateChangeSet must answer 200, got {http_status} {created}"
            );
            wait_for_the_transition().await;
            let (http_status, described) =
                describe_change_set(router, change_set, Some(row.stack)).await;
            assert_eq!(
                http_status, 200,
                "case {case:?}: DescribeChangeSet must answer 200, got {http_status} {described}"
            );
            let (http_status, executed) =
                execute_change_set(router, change_set, Some(row.stack)).await;
            assert_eq!(
                http_status, 200,
                "case {case:?}: ExecuteChangeSet must answer 200, got {http_status} {executed}; \
                 the change set was {described}"
            );
        }
    }

    let described = settled_stack(router, case, row.stack).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {case:?}: the stack must reach CREATE_COMPLETE, got {described}"
    );
    described
}

#[tokio::test]
async fn a_toolkit_staging_bucket_reports_the_default_encryption_its_template_declared() {
    let router = router();

    for row in rows() {
        let case = row.case;
        let template = match row.yaml {
            true => YAML_TEMPLATE.to_string(),
            false => json_template(row.algorithm, row.siblings, row.declares_encryption),
        };
        let described = deploy(&router, &row, &template).await;

        let bucket = output_value(&described, "BucketName");
        assert_eq!(
            bucket,
            staging_bucket(&row),
            "case {case:?}: the stack must publish the bucket name it composed, got {described}"
        );

        // What the DECLARATION resolved to: the algorithm it named (or the bucket's own SSE-S3
        // default, for the row that declared no encryption at all) and the key its nested
        // conditional chose — the ARN the stack published for the key it created, or nothing at
        // all for the managed-key branch, which resolves the member away.
        let created_key = output_value(&described, "KeyArn");
        let expected = match (row.declares_encryption, row.key) {
            (false, _) => rule(AES256, None),
            (true, DeclaredKey::AwsManaged) => rule(row.algorithm, None),
            (true, DeclaredKey::CreatedByTheStack) => {
                assert!(
                    !created_key.is_empty(),
                    "case {case:?}: the stack must publish the ARN of the key it created, got \
                     {described}"
                );
                rule(row.algorithm, Some(&created_key))
            }
        };

        let answer = s3(&router, "GET", &format!("/{bucket}?encryption"), b"").await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: s3:GetBucketEncryption({bucket:?}) must answer 200, got {} {}",
            answer.status, answer.body
        );
        let reported = reported_rules(&answer.body);
        assert_eq!(
            reported,
            vec![expected],
            "case {case:?}: {bucket:?} must report the rule its declaration resolved to, got \
             {reported:?} ({})",
            answer.body
        );

        // And the declared configuration is the one IN FORCE rather than a record nothing
        // applies: a write that names no encryption of its own is stored under it, and reads
        // back under it.
        let expected_algorithm = match row.declares_encryption {
            true => row.algorithm,
            false => AES256,
        };
        let key = "assets/0123456789abcdef.zip";
        let written = s3(&router, "PUT", &format!("/{bucket}/{key}"), b"an asset").await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the write into {bucket:?} must answer 200, got {} {}",
            written.status, written.body
        );
        assert_eq!(
            written.header(SSE_HEADER).as_deref(),
            Some(expected_algorithm),
            "case {case:?}: the write must report {expected_algorithm:?}, got {:?}",
            written.header(SSE_HEADER)
        );
        let read = s3(&router, "HEAD", &format!("/{bucket}/{key}"), b"").await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the object must read back, got {} {}",
            read.status, read.body
        );
        assert_eq!(
            read.header(SSE_HEADER).as_deref(),
            Some(expected_algorithm),
            "case {case:?}: a read of the object must report {expected_algorithm:?}, got {:?}",
            read.header(SSE_HEADER)
        );

        // The sub-resource the declaration states BESIDE the encryption reached Amazon S3 too,
        // so what the assertions above pin is one configuration of a whole declaration that
        // deployed rather than the only one that did.
        let versioning = s3(&router, "GET", &format!("/{bucket}?versioning"), b"").await;
        assert_eq!(
            xml_text(&versioning.body, "Status").as_deref(),
            Some("Enabled"),
            "case {case:?}: the declared versioning must be in force on {bucket:?}, got {}",
            versioning.body
        );
    }
}
