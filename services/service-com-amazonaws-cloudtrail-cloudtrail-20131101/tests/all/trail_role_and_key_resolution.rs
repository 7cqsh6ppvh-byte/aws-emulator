// SPDX-License-Identifier: CC0-1.0

//! The two REFERENCED IDENTITIES a trail's delivery needs, resolved in the services that
//! own them: the role CloudTrail writes a CloudWatch Logs stream as, and the KMS key it
//! encrypts a log file under.
//!
//! Both are the same rule as the destination bucket's: a trail is a delivery pipeline, so
//! a resource its settings name has to EXIST in the service that owns it and let CloudTrail
//! use it before the configuration is accepted — and whether it does is asked wherever a
//! trail's delivery is written, not only where the member is first set.
//!
//! * the role half of a CloudWatch Logs configuration is resolved in IAM — the account
//!   holds the role the ARN names, and its trust policy lets CloudTrail assume it — and it
//!   is resolved BEFORE the log-group half, so a pair whose role and log group are both
//!   wrong is reported as the ROLE's modelled error;
//! * the trail's `KmsKeyId` is resolved in KMS — the key exists and its key policy lets
//!   CloudTrail generate a data key for this trail and describe the key — on every
//!   operation that writes the trail's delivery, `PutInsightSelectors` among them.
//!
//! Every table spans its class: each way an identity fails (absent, held under another
//! path, trusting nobody, trusting another service, denied outright, granting only one of
//! the two actions, granted for another trail) beside the rows where it holds. The
//! refusal sentences are written out here rather than read from the handler for the role
//! half, so this suite pins the wording.

use serde_json::{json, Value};

use service_com_amazonaws_cloudtrail_cloudtrail_20131101::state::referenced_resources as referenced;

use super::emulator::{
    account_root_key_policy, cloudtrail_key_policy, Emulator, HOME_REGION,
};

/// This account's id, as every ARN in this suite carries it.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The refusal text CloudTrail answers a `CloudWatchLogsRoleArn` naming a role it cannot
/// take on with, written out here rather than read from the code under test.
const UNASSUMABLE_ROLE: &str =
    "Access denied. Verify in IAM that the role has adequate trust relationships.";

/// The refusal text for a log-group ARN naming a log group that does not exist — the leg
/// that isolates the ordering of the two halves.
const LOG_GROUP_ABSENT: &str = "You must specify an existing log group.";

/// The ARN of the IAM role called `name` in this account, at the root path.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{}:role/{name}", account())
}

/// The ARN of the log group called `name` in this account and [`HOME_REGION`], as a
/// `CloudWatchLogsLogGroupArn` spells one.
fn log_group_arn(name: &str) -> String {
    format!(
        "arn:aws:logs:{HOME_REGION}:{}:log-group:/aws/cloudtrail/{name}:*",
        account()
    )
}

/// The ARN of the trail called `name` in this account and [`HOME_REGION`], as this service
/// mints one.
fn trail_arn(name: &str) -> String {
    format!("arn:aws:cloudtrail:{HOME_REGION}:{}:trail/{name}", account())
}

/// A trust policy with one statement: `effect` on `sts:AssumeRole` for the service
/// principal `principal`.
fn trust(effect: &str, principal: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": effect,
            "Principal": {"Service": principal},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// What the account's IAM holds for the role ARN a row sends.
#[derive(Debug, Clone, Copy)]
enum Role {
    /// IAM holds no role of that name at all.
    Absent,
    /// IAM holds the role at ANOTHER path, so the ARN the request sent names none of the
    /// roles it holds.
    HeldAtAnotherPath,
    /// The role is held and its trust policy lets CloudTrail assume it.
    Trusting,
    /// The role is held and its trust policy names another service.
    TrustingAnotherService,
    /// The role is held and its trust policy denies CloudTrail outright.
    DenyingCloudTrail,
    /// The role is held and carries no trust document at all — nothing IAM answered
    /// about the trust relationship.
    WithoutTrustDocument,
    /// The role is held and its trust document cannot be read as a policy — again
    /// nothing IAM answered.
    WithUnreadableTrustDocument,
}

impl Role {
    /// Record what this row's IAM holds for the role `arn`, as `iam:CreateRole` records
    /// a role.
    fn apply(self, emulator: &Emulator, arn: &str, name: &str) {
        match self {
            Role::Absent => {}
            Role::HeldAtAnotherPath => emulator.provision_role(&format!(
                "arn:aws:iam::{}:role/service-role/{name}",
                account()
            )),
            Role::Trusting => emulator.provision_role(arn),
            Role::TrustingAnotherService => emulator
                .provision_role_with_trust(arn, Some(&trust("Allow", "logs.amazonaws.com"))),
            Role::DenyingCloudTrail => emulator
                .provision_role_with_trust(arn, Some(&trust("Deny", "cloudtrail.amazonaws.com"))),
            Role::WithoutTrustDocument => emulator.provision_role_with_trust(arn, None),
            Role::WithUnreadableTrustDocument => {
                emulator.provision_role_with_trust(arn, Some("not a policy document"));
            }
        }
    }
}

/// What a row expects of the CloudWatch Logs pair it sends.
#[derive(Debug, Clone, Copy)]
enum Expected {
    /// The pair is accepted and read back off the trail.
    Accepted,
    /// Refused with this error code and this refusal text.
    Refused(&'static str, &'static str),
}

/// The role half of a trail's CloudWatch Logs configuration is resolved in IAM — the
/// account has to hold the role the ARN names and the role has to trust CloudTrail — and
/// it is resolved BEFORE the log-group half, on `CreateTrail` and on `UpdateTrail` alike.
#[tokio::test]
async fn the_role_half_is_resolved_in_iam_before_the_log_group_half() {
    use Expected::{Accepted, Refused};
    use Role::{
        Absent, DenyingCloudTrail, HeldAtAnotherPath, Trusting, TrustingAnotherService,
        WithUnreadableTrustDocument, WithoutTrustDocument,
    };

    const ROLE_CODE: &str = "InvalidCloudWatchLogsRoleArnException";
    const LOG_GROUP_CODE: &str = "InvalidCloudWatchLogsLogGroupArnException";

    // (case, what IAM holds for the role, whether the log group exists, expected)
    let rows: Vec<(&str, Role, bool, Expected)> = vec![
        (
            "a role IAM does not hold, beside a log group that does not exist either",
            Absent,
            false,
            Refused(ROLE_CODE, UNASSUMABLE_ROLE),
        ),
        (
            "a role IAM does not hold, beside a log group that does",
            Absent,
            true,
            Refused(ROLE_CODE, UNASSUMABLE_ROLE),
        ),
        (
            "a role IAM holds at another path",
            HeldAtAnotherPath,
            true,
            Refused(ROLE_CODE, UNASSUMABLE_ROLE),
        ),
        (
            "a role whose trust policy names another service",
            TrustingAnotherService,
            true,
            Refused(ROLE_CODE, UNASSUMABLE_ROLE),
        ),
        (
            "a role whose trust policy denies CloudTrail outright",
            DenyingCloudTrail,
            true,
            Refused(ROLE_CODE, UNASSUMABLE_ROLE),
        ),
        (
            "a role CloudTrail may assume, beside a log group that does not exist",
            Trusting,
            false,
            Refused(LOG_GROUP_CODE, LOG_GROUP_ABSENT),
        ),
        (
            "a role CloudTrail may assume, beside a log group that does",
            Trusting,
            true,
            Accepted,
        ),
        (
            "a role IAM holds with no trust document to read",
            WithoutTrustDocument,
            true,
            Accepted,
        ),
        (
            "a role IAM holds whose trust document is not a policy",
            WithUnreadableTrustDocument,
            true,
            Accepted,
        ),
    ];

    for (index, (case, role, log_group_held, expected)) in rows.into_iter().enumerate() {
        for operation in ["CreateTrail", "UpdateTrail"] {
            let case = format!("{operation} with {case}");
            // One emulator per row, so the identities one row records say nothing about
            // the next, and nothing but the harness's own provisioning is in force.
            let emulator = Emulator::without_provisioned_destinations();
            let bucket = format!("role-resolution-bucket-{index}");
            emulator.provision_bucket(&bucket, HOME_REGION);
            let base = format!("role-resolution-trail-{index}");
            emulator
                .call(
                    "CreateTrail",
                    &json!({"Name": base, "S3BucketName": bucket}),
                )
                .await
                .expect_ok(&format!("{case}: the trail the row configures"));

            let role_name = format!("cwl-role-{index}");
            let role = {
                let arn = role_arn(&role_name);
                role.apply(&emulator, &arn, &role_name);
                arn
            };
            let group = log_group_arn(&format!("role-resolution-{index}"));
            if log_group_held {
                emulator.provision_log_group(&group);
            }

            let mut request = if operation == "CreateTrail" {
                json!({"Name": format!("{base}-created"), "S3BucketName": bucket})
            } else {
                json!({"Name": base})
            };
            request["CloudWatchLogsLogGroupArn"] = json!(group);
            request["CloudWatchLogsRoleArn"] = json!(role);
            let reply = emulator.call(operation, &request).await;

            match expected {
                Accepted => {
                    let body = reply.expect_ok(&case).clone();
                    for (member, want) in [
                        ("CloudWatchLogsLogGroupArn", group.as_str()),
                        ("CloudWatchLogsRoleArn", role.as_str()),
                    ] {
                        assert_eq!(
                            body.get(member).and_then(Value::as_str),
                            Some(want),
                            "case {case}: expected {member} = {want}, got {body:?}"
                        );
                    }
                    // The round trip: the pair is read back through the implemented
                    // reader, off the trail the call configured.
                    let name = body
                        .get("Name")
                        .and_then(Value::as_str)
                        .expect("the reply names the trail");
                    let read = emulator.call("GetTrail", &json!({"Name": name})).await;
                    let trail = read.expect_ok(&case)["Trail"].clone();
                    assert_eq!(
                        trail.get("CloudWatchLogsRoleArn").and_then(Value::as_str),
                        Some(role.as_str()),
                        "case {case}: expected GetTrail to report the role {role}, got \
                         {trail:?}"
                    );
                }
                Refused(code, message) => {
                    reply.expect_error(&case, 400, code);
                    assert_eq!(
                        reply.message(),
                        message,
                        "case {case}: expected the sentence that says which half is \
                         wrong, got {:?}",
                        reply.body
                    );
                    // A refused configuration leaves the trail without either half.
                    let read = emulator.call("GetTrail", &json!({"Name": base})).await;
                    let trail = read.expect_ok(&case)["Trail"].clone();
                    for member in ["CloudWatchLogsLogGroupArn", "CloudWatchLogsRoleArn"] {
                        assert_eq!(
                            trail.get(member).and_then(Value::as_str),
                            None,
                            "case {case}: a refused configuration must leave {member} \
                             unset, got {trail:?}"
                        );
                    }
                }
            }
        }
    }
}

/// What a row's key policy grants, and whether a delivery under the key is permitted by
/// it.
#[derive(Debug, Clone, Copy)]
enum KeyPolicy {
    /// The documented CloudTrail key policy: both actions a delivery performs.
    CloudTrail,
    /// The account-root statement alone, which is what revoking every CloudTrail grant
    /// leaves behind.
    AccountRootOnly,
    /// Only `kms:GenerateDataKey*`, so the delivery may not read the key.
    GenerateDataKeyOnly,
    /// Only `kms:DescribeKey`, so the delivery may not ask for a data key.
    DescribeKeyOnly,
    /// Both actions, granted to another service principal.
    AnotherServicePrincipal,
    /// Both actions, granted and then denied outright.
    DeniedOutright,
    /// Both actions, granted only for ANOTHER trail of this account.
    ForAnotherTrail,
}

impl KeyPolicy {
    /// The document this row attaches to the key.
    fn document(self) -> String {
        match self {
            KeyPolicy::CloudTrail => cloudtrail_key_policy(),
            KeyPolicy::AccountRootOnly => account_root_key_policy(),
            KeyPolicy::GenerateDataKeyOnly => {
                key_policy(vec![grant("Allow", "cloudtrail.amazonaws.com", "kms:GenerateDataKey*")])
            }
            KeyPolicy::DescribeKeyOnly => {
                key_policy(vec![grant("Allow", "cloudtrail.amazonaws.com", "kms:DescribeKey")])
            }
            KeyPolicy::AnotherServicePrincipal => key_policy(vec![
                grant("Allow", "logs.amazonaws.com", "kms:GenerateDataKey*"),
                grant("Allow", "logs.amazonaws.com", "kms:DescribeKey"),
            ]),
            KeyPolicy::DeniedOutright => key_policy(vec![
                grant("Allow", "cloudtrail.amazonaws.com", "kms:GenerateDataKey*"),
                grant("Allow", "cloudtrail.amazonaws.com", "kms:DescribeKey"),
                grant("Deny", "cloudtrail.amazonaws.com", "kms:*"),
            ]),
            KeyPolicy::ForAnotherTrail => {
                let mut statements = vec![
                    grant("Allow", "cloudtrail.amazonaws.com", "kms:GenerateDataKey*"),
                    grant("Allow", "cloudtrail.amazonaws.com", "kms:DescribeKey"),
                ];
                for statement in &mut statements {
                    statement["Condition"] = json!({
                        "StringEquals": {"aws:SourceArn": trail_arn("some-other-trail")},
                    });
                }
                key_policy(statements)
            }
        }
    }

    /// Whether a log-file delivery is permitted under this policy.
    fn admits_delivery(self) -> bool {
        matches!(self, KeyPolicy::CloudTrail)
    }
}

/// One key-policy statement: `effect` on `action` for the service principal `principal`,
/// over the key the policy is attached to.
fn grant(effect: &str, principal: &str, action: &str) -> Value {
    json!({
        "Sid": "Statement",
        "Effect": effect,
        "Principal": {"Service": principal},
        "Action": action,
        "Resource": "*",
    })
}

/// A key policy carrying the account-root statement every key keeps plus `statements`.
fn key_policy(statements: Vec<Value>) -> String {
    let mut document: Value = serde_json::from_str(&account_root_key_policy())
        .expect("the account-root key policy is a document");
    let list = document["Statement"]
        .as_array_mut()
        .expect("a policy's Statement is a list");
    list.extend(statements);
    document.to_string()
}

/// A trail is accepted against a `KmsKeyId` only when the KEY POLICY lets CloudTrail
/// encrypt that trail's log files under it — on `CreateTrail` and on `UpdateTrail`, each
/// refusal naming the trail's destination bucket and the fully specified key ARN.
#[tokio::test]
async fn a_key_is_accepted_only_when_its_policy_permits_the_delivery() {
    let rows = [
        ("the documented CloudTrail key policy", KeyPolicy::CloudTrail),
        ("the account-root statement alone", KeyPolicy::AccountRootOnly),
        ("a policy granting only the data key", KeyPolicy::GenerateDataKeyOnly),
        ("a policy granting only the key description", KeyPolicy::DescribeKeyOnly),
        ("a policy granting another service", KeyPolicy::AnotherServicePrincipal),
        ("a policy that denies CloudTrail outright", KeyPolicy::DeniedOutright),
        ("a policy granting the delivery for another trail", KeyPolicy::ForAnotherTrail),
    ];

    for (index, (case, policy)) in rows.into_iter().enumerate() {
        for operation in ["CreateTrail", "UpdateTrail"] {
            let case = format!("{operation} with {case}");
            let emulator = Emulator::without_provisioned_destinations();
            let bucket = format!("key-policy-bucket-{index}");
            emulator.provision_bucket(&bucket, HOME_REGION);
            let key_id = format!("{index:08x}-2222-4333-8444-555555555555");
            emulator.provision_kms_key_with_policy(&key_id, HOME_REGION, &policy.document());
            let key_arn = emulator
                .kms_key_arn(HOME_REGION, &key_id)
                .expect("the row's key is held");

            let name = format!("key-policy-trail-{index}");
            let reply = if operation == "CreateTrail" {
                emulator
                    .call(
                        "CreateTrail",
                        &json!({"Name": name, "S3BucketName": bucket, "KmsKeyId": key_id}),
                    )
                    .await
            } else {
                emulator
                    .call(
                        "CreateTrail",
                        &json!({"Name": name, "S3BucketName": bucket}),
                    )
                    .await
                    .expect_ok(&format!("{case}: the trail the row updates"));
                emulator
                    .call("UpdateTrail", &json!({"Name": name, "KmsKeyId": key_id}))
                    .await
            };

            if policy.admits_delivery() {
                let body = reply.expect_ok(&case).clone();
                assert_eq!(
                    body.get("KmsKeyId").and_then(Value::as_str),
                    Some(key_arn.as_str()),
                    "case {case}: expected the trail to report the key ARN {key_arn}, got \
                     {body:?}"
                );
                let read = emulator.call("GetTrail", &json!({"Name": name})).await;
                let trail = read.expect_ok(&case)["Trail"].clone();
                assert_eq!(
                    trail.get("KmsKeyId").and_then(Value::as_str),
                    Some(key_arn.as_str()),
                    "case {case}: expected GetTrail to report {key_arn}, got {trail:?}"
                );
            } else {
                reply.expect_error(&case, 400, "InsufficientEncryptionPolicyException");
                assert_eq!(
                    reply.message(),
                    referenced::insufficient_encryption_policy_message(&bucket, &key_arn),
                    "case {case}: expected the refusal to name the bucket and the key \
                     ARN, got {:?}",
                    reply.body
                );
                let read = emulator.call("GetTrail", &json!({"Name": name})).await;
                if operation == "CreateTrail" {
                    // A refused create persists no trail at all.
                    read.expect_error(&case, 400, "TrailNotFoundException");
                } else {
                    assert_eq!(
                        read.expect_ok(&case)["Trail"].get("KmsKeyId"),
                        None,
                        "case {case}: a refused update must leave the trail without a \
                         key, got {:?}",
                        read.body
                    );
                }
            }
        }
    }
}

/// The Insights configuration `GetInsightSelectors` reports for the types `types`: the
/// documented default category ("If EventCategories is not provided, the specified
/// Insights types are enabled on management API calls by default") is filled in for a
/// selector that states none.
fn stored(types: &[&str]) -> Value {
    Value::Array(
        types
            .iter()
            .map(|insight| json!({"InsightType": insight, "EventCategories": ["Management"]}))
            .collect(),
    )
}

/// `PutInsightSelectors` asks the key-policy question again, every time: a key policy
/// rewritten after the trail was created refuses the next call, naming the bucket and the
/// key ARN and leaving the selectors as they were — and restoring the policy makes the
/// identical call succeed.
#[tokio::test]
async fn put_insight_selectors_re_resolves_the_trail_key_policy() {
    let emulator = Emulator::without_provisioned_destinations();
    const NAME: &str = "insights-key-trail";
    const BUCKET: &str = "insights-key-bucket";
    let key_id = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";

    emulator.provision_bucket(BUCKET, HOME_REGION);
    emulator.provision_kms_key(key_id, HOME_REGION);
    let key_arn = emulator
        .kms_key_arn(HOME_REGION, key_id)
        .expect("the fixture key is held");
    emulator
        .call(
            "CreateTrail",
            &json!({"Name": NAME, "S3BucketName": BUCKET, "KmsKeyId": key_id}),
        )
        .await
        .expect_ok("CreateTrail under the key");

    let one = json!({"TrailName": NAME, "InsightSelectors": [{"InsightType": "ApiCallRateInsight"}]});
    let two = json!({
        "TrailName": NAME,
        "InsightSelectors": [
            {"InsightType": "ApiCallRateInsight"},
            {"InsightType": "ApiErrorRateInsight"},
        ],
    });

    emulator
        .call("PutInsightSelectors", &one)
        .await
        .expect_ok("the first enable, under a key policy that permits the delivery");

    // Every way the key policy can stop permitting the delivery refuses the NEXT call,
    // and none of them changes what was stored.
    for (case, policy) in [
        ("the account-root statement alone", KeyPolicy::AccountRootOnly),
        ("a policy granting only the data key", KeyPolicy::GenerateDataKeyOnly),
        ("a policy granting only the key description", KeyPolicy::DescribeKeyOnly),
        ("a policy that denies CloudTrail outright", KeyPolicy::DeniedOutright),
    ] {
        assert!(
            emulator.put_kms_key_policy(key_id, HOME_REGION, &policy.document()),
            "case {case}: expected the fixture key to take the policy"
        );
        let reply = emulator.call("PutInsightSelectors", &two).await;
        reply.expect_error(case, 400, "InsufficientEncryptionPolicyException");
        assert_eq!(
            reply.message(),
            referenced::insufficient_encryption_policy_message(BUCKET, &key_arn),
            "case {case}: expected the refusal to name the bucket and the key ARN, got \
             {:?}",
            reply.body
        );
        let read = emulator
            .call("GetInsightSelectors", &json!({"TrailName": NAME}))
            .await;
        assert_eq!(
            read.expect_ok(case)["InsightSelectors"],
            stored(&["ApiCallRateInsight"]),
            "case {case}: a refused call must leave the selectors as they were, got {:?}",
            read.body
        );
    }

    // A key the account no longer holds at all is the same refusal: this operation models
    // only the encryption-policy error for its key.
    assert!(
        emulator.delete_kms_key(key_id, HOME_REGION),
        "case a key the account no longer holds: expected the fixture key to be removed"
    );
    let reply = emulator.call("PutInsightSelectors", &two).await;
    reply.expect_error(
        "a key the account no longer holds",
        400,
        "InsufficientEncryptionPolicyException",
    );
    assert_eq!(
        reply.message(),
        referenced::insufficient_encryption_policy_message(BUCKET, &key_arn),
        "case a key the account no longer holds: expected the refusal to name the bucket \
         and the key ARN, got {:?}",
        reply.body
    );

    // The remedy: the identical call succeeds once the key and its policy are back, and
    // the read reports both Insights types.
    emulator.provision_kms_key(key_id, HOME_REGION);
    let accepted = emulator.call("PutInsightSelectors", &two).await;
    assert_eq!(
        accepted.expect_ok("the enable once the key policy is back")["InsightSelectors"],
        stored(&["ApiCallRateInsight", "ApiErrorRateInsight"]),
        "case the remedied enable: expected both Insights types, got {:?}",
        accepted.body
    );
    let read = emulator
        .call("GetInsightSelectors", &json!({"TrailName": NAME}))
        .await;
    assert_eq!(
        read.expect_ok("the remedied enable")["InsightSelectors"],
        stored(&["ApiCallRateInsight", "ApiErrorRateInsight"]),
        "case the remedied enable: expected GetInsightSelectors to report both types, \
         got {:?}",
        read.body
    );
}

/// The boundary of the key rule: a trail that encrypts under no customer key has no key
/// policy to ask about, so `PutInsightSelectors` is accepted whatever any key's policy
/// says.
#[tokio::test]
async fn a_trail_without_a_key_is_not_held_to_a_key_policy() {
    let emulator = Emulator::without_provisioned_destinations();
    const NAME: &str = "insights-keyless-trail";
    const BUCKET: &str = "insights-keyless-bucket";
    let key_id = "ffffffff-bbbb-4ccc-8ddd-eeeeeeeeeeee";

    emulator.provision_bucket(BUCKET, HOME_REGION);
    // A key the account holds whose policy grants CloudTrail nothing: the trail names it
    // nowhere, so it decides nothing about the call.
    emulator.provision_kms_key_with_policy(key_id, HOME_REGION, &account_root_key_policy());
    emulator
        .call(
            "CreateTrail",
            &json!({"Name": NAME, "S3BucketName": BUCKET}),
        )
        .await
        .expect_ok("CreateTrail with no KmsKeyId");

    emulator
        .call(
            "PutInsightSelectors",
            &json!({
                "TrailName": NAME,
                "InsightSelectors": [{"InsightType": "ApiCallRateInsight"}],
            }),
        )
        .await
        .expect_ok("PutInsightSelectors on a trail that encrypts under no customer key");
}
