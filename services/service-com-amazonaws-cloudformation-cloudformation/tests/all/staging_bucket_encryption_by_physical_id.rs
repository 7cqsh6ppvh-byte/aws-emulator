// SPDX-License-Identifier: CC0-1.0

//! The DEFAULT ENCRYPTION of a bucket a stack provisions WITHOUT naming it, read back through
//! the handle the stack publishes for it in its RESOURCES.
//!
//! RULE: a bucket CloudFormation provisions carries, in Amazon S3, exactly the
//! default-encryption configuration its declaration resolved to — the `SSEAlgorithm` the
//! declaration names, a `KMSMasterKeyID` only where it states one, and the rule's own
//! `BucketKeyEnabled` — so a read of that bucket reports one such rule and every later write
//! that names no encryption of its own is stored under it. Where the bucket's NAME comes from
//! changes nothing: a name CloudFormation minted for an unnamed declaration is the bucket the
//! declaration configured, and the `PhysicalResourceId` the stack reports for the resource is
//! the handle that names it.
//!
//! That is the path an asset-publishing toolkit takes: its template leaves the staging bucket
//! unnamed (or composes the name itself), so the only way to reach the bucket is the physical
//! resource id the deployed stack reports — and the encryption a checker then reads must be the
//! one the toolkit's template declared, not the base default every bucket has.
//!
//! The template nests the rules one level differently from the API and renames nothing else:
//! `BucketEncryption.ServerSideEncryptionConfiguration` is the LIST
//! `PutBucketEncryption`/`GetBucketEncryption` carry as `ServerSideEncryptionConfiguration.Rules`
//! (`smithy_query(query="shape",shape="ServerSideEncryptionRule")`), and each entry states a
//! `ServerSideEncryptionByDefault` naming the `SSEAlgorithm` and, for the SSE-KMS algorithms,
//! the `KMSMasterKeyID`, beside the rule's own `BucketKeyEnabled`.
//!
//! The rows differ along what the rule generalises over: WHICH algorithm the declaration names
//! (SSE-KMS with no key, SSE-KMS naming a key, dual-layer SSE-KMS, SSE-S3, and nothing at all),
//! whether an S3 Bucket Key is declared, and whether the declared key is a CONDITIONAL that
//! resolves to `AWS::NoValue` or to the key the deployment's parameter names. Every bucket here
//! is unnamed, so every row is reached by the physical resource id alone.
//!
//! Every expected value is computed from what the row declares, never read back out of the
//! answer under test.

use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{create_stack, member, router, settled_stack, xml_blocks, xml_text};
use crate::stack_resource_provisioning::{physical_id, s3};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The header an object's server-side encryption is reported in.
const SSE_HEADER: &str = "x-amz-server-side-encryption";

/// The `ServerSideEncryption` a bucket with no SSE-KMS default of its own stores an object
/// under: "by default, all buckets have a default encryption configuration that uses
/// server-side encryption with Amazon S3 managed keys (SSE-S3)" (`GetBucketEncryption`).
const AES256: &str = "AES256";

/// The key reference one row's declaration resolves to, as the deployment's parameter names it:
/// the predefined Amazon Web Services alias of this account's managed key for Amazon S3 — one
/// of the three forms `KMSMasterKeyID` documents ("you can specify the key ID, key alias, or the
/// Amazon Resource Name (ARN) of the KMS key"), which S3 stores and echoes verbatim.
const DECLARED_KEY_REFERENCE: &str = "alias/aws/s3";

/// The value of the key parameter that makes the declaration's condition ask for the managed
/// key, which is what leaves the declared `KMSMasterKeyID` resolved away.
const AWS_MANAGED_KEY: &str = "AWS_MANAGED_KEY";

/// One default-encryption rule as `GetBucketEncryption` reports it.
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

/// The one rule a row EXPECTS, in the same shape [`reported_rules`] reads one into.
fn rule(algorithm: &str, kms_key: Option<&str>, bucket_key: bool) -> Vec<ReportedRule> {
    vec![ReportedRule {
        algorithm: Some(algorithm.to_string()),
        kms_key: kms_key.map(str::to_string),
        // A `ServerSideEncryptionRule`'s own `BucketKeyEnabled` is a SETTING with a documented
        // off state ("General purpose buckets - By default, S3 Bucket Key is not enabled"), so a
        // rule stored without it reads back with it explicitly off.
        bucket_key: Some(bucket_key.to_string()),
    }]
}

/// The template both stacks deploy: four buckets, NONE of which states a `BucketName`, so every
/// name is the one CloudFormation mints and every bucket is reached by its physical resource id.
///
/// The staging bucket's declaration is the shape a toolkit bootstrap uses: an SSE-KMS default
/// whose `KMSMasterKeyID` is a CONDITIONAL — one branch resolves to `AWS::NoValue`, which
/// "removes the corresponding resource property", and the other to the key the deployment was
/// parameterised with.
const TEMPLATE: &str = r#"{
     "Parameters":{
       "FileAssetsBucketKmsKeyId":{"Type":"String","Default":"AWS_MANAGED_KEY"}},
     "Conditions":{
       "UseAwsManagedKey":{"Fn::Equals":[
         {"Ref":"FileAssetsBucketKmsKeyId"},"AWS_MANAGED_KEY"]}},
     "Resources":{
       "StagingBucket":{"Type":"AWS::S3::Bucket","Properties":{
         "BucketEncryption":{"ServerSideEncryptionConfiguration":[
           {"ServerSideEncryptionByDefault":{
              "SSEAlgorithm":"aws:kms",
              "KMSMasterKeyID":{"Fn::If":["UseAwsManagedKey",
                {"Ref":"AWS::NoValue"},
                {"Ref":"FileAssetsBucketKmsKeyId"}]}}}]}}},
       "ArchiveBucket":{"Type":"AWS::S3::Bucket","Properties":{
         "BucketEncryption":{"ServerSideEncryptionConfiguration":[
           {"ServerSideEncryptionByDefault":{"SSEAlgorithm":"aws:kms:dsse"},
            "BucketKeyEnabled":true}]}}},
       "LogsBucket":{"Type":"AWS::S3::Bucket","Properties":{
         "BucketEncryption":{"ServerSideEncryptionConfiguration":[
           {"ServerSideEncryptionByDefault":{"SSEAlgorithm":"AES256"}}]}}},
       "PlainBucket":{"Type":"AWS::S3::Bucket"}}}"#;

/// The key the one write into each bucket is made under, and its bytes.
const SEEDED_KEY: &str = "assets/handler.zip";
const SEEDED_BODY: &[u8] = b"PK\x03\x04staged-asset";

/// One row: the resource whose bucket is read, the rule its `GetBucketEncryption` must report,
/// and the `ServerSideEncryption` a write that names none of its own must then be stored under.
struct Row {
    case: &'static str,
    logical_id: &'static str,
    rules: Vec<ReportedRule>,
    stored_under: &'static str,
}

/// Deploy `TEMPLATE` under `stack`, with the key parameter set to `key_parameter`, and wait for
/// the stack to settle on `CREATE_COMPLETE`.
async fn deploy(router: &MultiServiceRouter, case: &str, stack: &str, key_parameter: &str) {
    let (http_status, created) = create_stack(
        router,
        stack,
        TEMPLATE,
        &[
            member(
                "Parameters.member.1.ParameterKey",
                "FileAssetsBucketKmsKeyId",
            ),
            member("Parameters.member.1.ParameterValue", key_parameter),
        ],
    )
    .await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: CreateStack must answer 200, got {http_status} {created}"
    );
    let settled = settled_stack(router, case, stack).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {case:?}: the stack must reach CREATE_COMPLETE, got {settled}"
    );
}

#[tokio::test]
async fn an_unnamed_bucket_carries_the_default_encryption_its_declaration_resolved_to() {
    let router = router();

    // The two deployments differ along which branch the declaration's condition takes: the
    // managed key, which leaves the declared `KMSMasterKeyID` resolved away, and a key the
    // deployment names.
    let managed = "toolkit-managed-key";
    let parameterised = "toolkit-named-key";
    deploy(
        &router,
        "the managed key, so the declared KMSMasterKeyID resolves away",
        managed,
        AWS_MANAGED_KEY,
    )
    .await;
    deploy(
        &router,
        "a key the deployment names, so the declared KMSMasterKeyID is that key",
        parameterised,
        DECLARED_KEY_REFERENCE,
    )
    .await;

    let rows: Vec<(&str, Row)> = vec![
        (
            managed,
            Row {
                case: "an SSE-KMS default whose conditional key resolved away",
                logical_id: "StagingBucket",
                rules: rule("aws:kms", None, false),
                stored_under: "aws:kms",
            },
        ),
        (
            managed,
            Row {
                case: "a dual-layer SSE-KMS default with an S3 Bucket Key",
                logical_id: "ArchiveBucket",
                rules: rule("aws:kms:dsse", None, true),
                stored_under: "aws:kms:dsse",
            },
        ),
        (
            managed,
            Row {
                case: "an SSE-S3 default, named explicitly",
                logical_id: "LogsBucket",
                rules: rule(AES256, None, false),
                stored_under: AES256,
            },
        ),
        (
            managed,
            Row {
                case: "no BucketEncryption at all, so the base default stands",
                logical_id: "PlainBucket",
                rules: rule(AES256, None, false),
                stored_under: AES256,
            },
        ),
        (
            parameterised,
            Row {
                case: "an SSE-KMS default whose conditional key resolved to the named key",
                logical_id: "StagingBucket",
                rules: rule("aws:kms", Some(DECLARED_KEY_REFERENCE), false),
                stored_under: "aws:kms",
            },
        ),
    ];

    for (stack, row) in &rows {
        let Row {
            case,
            logical_id,
            rules,
            stored_under,
        } = row;

        // The only handle to the bucket: the physical resource id the deployed stack reports,
        // since the declaration named no bucket.
        let bucket = physical_id(&router, stack, logical_id).await;
        assert!(
            !bucket.is_empty(),
            "case {case:?}: the stack must report a PhysicalResourceId for {logical_id}"
        );
        let held = s3(&router, "HEAD", &format!("/{bucket}"), b"").await;
        assert_eq!(
            held.status, 200,
            "case {case:?}: Amazon S3 must hold {bucket:?}, got {} {}",
            held.status, held.body
        );

        // The configuration the stack installed, read through the call S3 publishes for it.
        let answer = s3(&router, "GET", &format!("/{bucket}?encryption"), b"").await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: s3:GetBucketEncryption({bucket:?}) must answer 200, got {} {}",
            answer.status, answer.body
        );
        let reported = reported_rules(&answer.body);
        assert_eq!(
            reported, *rules,
            "case {case:?}: {bucket:?} must report {rules:?}, got {reported:?} ({})",
            answer.body
        );

        // And a write that names no encryption of its own is stored under it — which is what
        // makes the declared default the one in force rather than a record nothing applies.
        let written = s3(
            &router,
            "PUT",
            &format!("/{bucket}/{SEEDED_KEY}"),
            SEEDED_BODY,
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the seed write into {bucket:?} must answer 200, got {} {}",
            written.status, written.body
        );
        assert_eq!(
            written.header(SSE_HEADER).as_deref(),
            Some(*stored_under),
            "case {case:?}: the seed into {bucket:?} must report {stored_under:?}, got {:?}",
            written.header(SSE_HEADER)
        );
        let read = s3(&router, "HEAD", &format!("/{bucket}/{SEEDED_KEY}"), b"").await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the seeded object must read back, got {} {}",
            read.status, read.body
        );
        assert_eq!(
            read.header(SSE_HEADER).as_deref(),
            Some(*stored_under),
            "case {case:?}: a read of the seed must report the same, got {:?}",
            read.header(SSE_HEADER)
        );
    }
}
