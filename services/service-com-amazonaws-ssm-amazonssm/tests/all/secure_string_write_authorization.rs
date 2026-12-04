// SPDX-License-Identifier: CC0-1.0

//! WHO may write a `SecureString`, as far as the KMS key it is encrypted under is
//! concerned.
//!
//! The rule under test: **storing a `SecureString` encrypts its value under the named KMS
//! key AS THE CALLER, so the write is decided by the caller's permission to perform
//! `kms:Encrypt` on that key — a caller no document in force allows it is refused
//! `AccessDeniedException` in the sentence KMS words for the refusal and nothing of the put
//! is stored, and once the action is allowed the identical write is served at version 1.**
//!
//! The rows span what the rule generalises over: WHICH document withholds the action (the
//! key's own policy, and the identity-based policies of a principal a delegating key policy
//! leaves it to), the kind of credential the write is signed with (the account's own
//! published credential, an IAM user's long-term access key, an assumed-role session's
//! temporary credential), and the tier of the parameter being written — the standard tier,
//! whose value KMS encrypts directly, and the advanced tier, whose value is encrypted under
//! a data key the same key wraps.
//!
//! KMS, IAM and STS are mounted BESIDE Systems Manager on one engine, so every key, policy
//! and principal a case uses is one those services' own operations created, and the
//! sentence each refusal is asserted to carry is asked of the KMS crate rather than written
//! out here.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use ::service_com_amazonaws_kms_trentservice::state as kms_state;

use crate::parameter_store::{error_code, error_message, REGION, TARGET_PREFIX};

/// The access-key id standing for the account's own published credential: neither STS nor
/// IAM holds a record of it, so it resolves to the identity this emulator publishes that
/// credential as.
const ACCOUNT_KEY: &str = "AKIDTEST";

/// The KMS action the write performs on the key.
const ENCRYPT_ACTION: &str = "kms:Encrypt";

/// The KMS action the read that proves the round trip performs on the same key.
const DECRYPT_ACTION: &str = "kms:Decrypt";

/// The parameter write each principal below is allowed to make, so that what a row turns on
/// is the KEY's permission and not this service's own.
const ALLOW_THE_WRITE: &str = r#"{"Version":"2012-10-17","Statement":[
    {"Effect":"Allow","Action":["ssm:PutParameter","ssm:GetParameter"],"Resource":"*"}]}"#;

/// The same, with the key actions the write and the read that proves it need beside it.
const ALLOW_THE_WRITE_AND_THE_ENCRYPT: &str = r#"{"Version":"2012-10-17","Statement":[
    {"Effect":"Allow",
     "Action":["ssm:PutParameter","ssm:GetParameter","kms:Encrypt","kms:Decrypt"],
     "Resource":"*"}]}"#;

/// A principal a write is signed as: the access key id it presents, and the ARN a
/// caller-identity read reports for it.
struct Principal {
    access_key_id: String,
    arn: String,
}

/// An emulator holding Systems Manager beside the KMS, IAM and STS services the keys and
/// principals are made with, all on ONE shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite signs nothing: the `Authorization` header carries only the credential
    // scope, which is where a service reads the caller's access key id and Region from.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(engine),
    );
    router
}

/// One call to this service, signed with `access_key_id` in the credential scope.
async fn call_as(
    router: &MultiServiceRouter,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key_id}/20240101/{REGION}/ssm/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=0000"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a valid test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    (status, parsed)
}

/// One KMS call, signed with the account's own credential, that must succeed.
async fn kms_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("kms.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("TrentService.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY}/20240101/{REGION}/kms/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=0000"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a valid test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: KMS {operation} {body} must succeed, got {status} with {parsed}"
    );
    parsed
}

/// A symmetric encryption key, created with `policy` as its key policy when one is given
/// and with the service's own default policy otherwise, as `(key id, key ARN)`.
async fn key(router: &MultiServiceRouter, case: &str, policy: Option<String>) -> (String, String) {
    let mut body = json!({ "Description": case });
    if let Some(policy) = policy {
        body["Policy"] = json!(policy);
        // The policy UNDER TEST need not leave a path to a later `kms:PutKeyPolicy`, which
        // KMS's own lockout safety check otherwise requires; that check has its own tests
        // in the KMS crate.
        body["BypassPolicyLockoutSafetyCheck"] = json!(true);
    }
    let created = kms_ok(router, case, "CreateKey", &body).await;
    let metadata = &created["KeyMetadata"];
    let key_id = metadata["KeyId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateKey reports a KeyId, got {created}"))
        .to_string();
    let arn = metadata["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateKey reports an Arn, got {created}"))
        .to_string();
    (key_id, arn)
}

/// One awsQuery call to IAM or STS, signed with `access_key_id`, which must succeed.
async fn query(
    router: &MultiServiceRouter,
    access_key_id: &str,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, String)],
) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing_name}.amazonaws.com/"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key_id}/20240101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(Bytes::from(body))
        .expect("a well-formed awsQuery request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {action:?}: the call must succeed, got {status} with {text}"
    );
    text
}

/// Percent-encode one `application/x-www-form-urlencoded` component, leaving only RFC
/// 3986's unreserved characters literal — so a policy document's braces and quotes survive
/// the round trip.
fn form_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// The text of the first `<name>…</name>` element of an awsQuery response.
fn xml_element(body: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

/// The ARN `sts:GetCallerIdentity` reports for `access_key_id` — the LIVE identity of that
/// credential, which is what a refusal is expected to name.
async fn caller_identity_arn(router: &MultiServiceRouter, access_key_id: &str) -> String {
    let answered = query(
        router,
        access_key_id,
        "sts",
        "2011-06-15",
        "GetCallerIdentity",
        &[],
    )
    .await;
    xml_element(&answered, "Arn")
        .unwrap_or_else(|| panic!("GetCallerIdentity answers an Arn, got {answered}"))
}

/// The account's own published credential, as a principal.
async fn account_credential(router: &MultiServiceRouter) -> Principal {
    Principal {
        access_key_id: ACCOUNT_KEY.to_string(),
        arn: caller_identity_arn(router, ACCOUNT_KEY).await,
    }
}

/// Create an IAM user carrying `policy`, mint a long-term access key for it, and answer that
/// key beside the ARN a caller-identity read reports for it.
async fn user(router: &MultiServiceRouter, user_name: &str, policy: &str) -> Principal {
    query(
        router,
        ACCOUNT_KEY,
        "iam",
        "2010-05-08",
        "CreateUser",
        &[("UserName", user_name.to_string())],
    )
    .await;
    query(
        router,
        ACCOUNT_KEY,
        "iam",
        "2010-05-08",
        "PutUserPolicy",
        &[
            ("UserName", user_name.to_string()),
            ("PolicyName", "inline".to_string()),
            ("PolicyDocument", policy.to_string()),
        ],
    )
    .await;
    let minted = query(
        router,
        ACCOUNT_KEY,
        "iam",
        "2010-05-08",
        "CreateAccessKey",
        &[("UserName", user_name.to_string())],
    )
    .await;
    let access_key_id = xml_element(&minted, "AccessKeyId")
        .unwrap_or_else(|| panic!("CreateAccessKey answers an AccessKeyId, got {minted}"));
    let arn = caller_identity_arn(router, &access_key_id).await;
    Principal {
        access_key_id,
        arn,
    }
}

/// Create an IAM role carrying `policy`, assume it through STS, and answer the session's
/// temporary access key beside the ARN a caller-identity read reports for it.
async fn assumed_role(router: &MultiServiceRouter, role_name: &str, policy: &str) -> Principal {
    let account = engine::emulator_account_id();
    let trust = format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Principal\":{{\"AWS\":\"arn:aws:iam::{account}:root\"}},\
         \"Action\":\"sts:AssumeRole\"}}]}}"
    );
    query(
        router,
        ACCOUNT_KEY,
        "iam",
        "2010-05-08",
        "CreateRole",
        &[
            ("RoleName", role_name.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
    )
    .await;
    query(
        router,
        ACCOUNT_KEY,
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", role_name.to_string()),
            ("PolicyName", "inline".to_string()),
            ("PolicyDocument", policy.to_string()),
        ],
    )
    .await;
    let assumed = query(
        router,
        ACCOUNT_KEY,
        "sts",
        "2011-06-15",
        "AssumeRole",
        &[
            ("RoleArn", format!("arn:aws:iam::{account}:role/{role_name}")),
            ("RoleSessionName", "writer".to_string()),
        ],
    )
    .await;
    let access_key_id = xml_element(&assumed, "AccessKeyId")
        .unwrap_or_else(|| panic!("AssumeRole answers an AccessKeyId, got {assumed}"));
    let arn = caller_identity_arn(router, &access_key_id).await;
    Principal {
        access_key_id,
        arn,
    }
}

/// A `SecureString` put of `value` under `key_id` at `tier`.
fn put_body(name: &str, value: &str, key_id: &str, tier: &str) -> Value {
    json!({
        "Name": name,
        "Type": "SecureString",
        "Value": value,
        "KeyId": key_id,
        "Tier": tier,
    })
}

/// A key policy allowing `principal` nothing at all — the document that withholds the action
/// itself.
fn policy_allowing_nothing() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "NothingForAnybody",
            "Effect": "Allow",
            "Principal": {"AWS": format!("arn:aws:iam::{}:root", engine::emulator_account_id())},
            "Action": "kms:DescribeKey",
            "Resource": "*",
        }],
    })
    .to_string()
}

/// RULE: the write performs `kms:Encrypt` on the named key as the caller, so a caller the
/// documents in force do not allow it is refused in KMS's own words and nothing is stored.
#[tokio::test]
async fn a_caller_with_no_encrypt_on_the_key_cannot_store_a_securestring() {
    let router = emulator();
    let account = account_credential(&router).await;
    // A principal whose identity policy allows the parameter write and NOT the key action,
    // in both kinds of credential a caller signs with.
    let named_user = user(&router, "no-encrypt-user", ALLOW_THE_WRITE).await;
    let session = assumed_role(&router, "no-encrypt-role", ALLOW_THE_WRITE).await;

    // A key whose own policy withholds the action from everybody, and one carrying the
    // service's default policy, which delegates to the account and so leaves the action to
    // each principal's own identity-based documents.
    let (withholding_key, withholding_arn) = key(
        &router,
        "a key whose policy allows nothing",
        Some(policy_allowing_nothing()),
    )
    .await;
    let (delegating_key, delegating_arn) = key(&router, "a key delegating to the account", None).await;

    // Each row: the case, the name it writes (a parameter name is held to its own character
    // set), the principal, the key, and the sentence KMS words for the document that
    // withheld the action — asked of the KMS crate, never written out here.
    let rows: Vec<(&str, &str, &Principal, &str, String)> = vec![
        (
            "the account's own credential on a key whose policy allows nothing",
            "account-on-withholding-key",
            &account,
            withholding_key.as_str(),
            kms_state::authorization::no_resource_policy_message(
                &account.arn,
                ENCRYPT_ACTION,
                &withholding_arn,
            ),
        ),
        (
            "an IAM user whose identity policy allows no encrypt",
            "user-without-encrypt",
            &named_user,
            delegating_key.as_str(),
            kms_state::authorization::no_identity_policy_message(
                &named_user.arn,
                ENCRYPT_ACTION,
                &delegating_arn,
            ),
        ),
        (
            "an assumed-role session whose identity policy allows no encrypt",
            "session-without-encrypt",
            &session,
            delegating_key.as_str(),
            kms_state::authorization::no_identity_policy_message(
                &session.arn,
                ENCRYPT_ACTION,
                &delegating_arn,
            ),
        ),
        (
            "an IAM user on a key whose policy allows nothing",
            "user-on-withholding-key",
            &named_user,
            withholding_key.as_str(),
            kms_state::authorization::no_resource_policy_message(
                &named_user.arn,
                ENCRYPT_ACTION,
                &withholding_arn,
            ),
        ),
    ];

    for (case, slug, principal, key_id, expected) in rows {
        // Both tiers, because the advanced tier reaches the key for a data key rather than
        // for the value itself and is decided the same way.
        for tier in ["Standard", "Advanced"] {
            let name = format!("/write-denied/{tier}/{slug}");
            let row = format!("{case} at the {tier} tier");
            let (status, response) = call_as(
                &router,
                &principal.access_key_id,
                "PutParameter",
                &put_body(&name, "seal-me", key_id, tier),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {row:?}: the put must be refused, got {status} with {response}"
            );
            assert_eq!(
                error_code(&response),
                "AccessDeniedException",
                "case {row:?}: expected the denial class, got {response}"
            );
            let stated = error_message(&response);
            assert_eq!(
                stated, expected,
                "case {row:?}: expected {expected:?}, got {stated:?}"
            );
            // And nothing of the refused put is stored: the name holds no parameter.
            let (status, response) = call_as(
                &router,
                ACCOUNT_KEY,
                "GetParameter",
                &json!({ "Name": name }),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {row:?}: a refused put leaves no parameter, got {status} with {response}"
            );
            assert_eq!(
                error_code(&response),
                "ParameterNotFound",
                "case {row:?}: expected ParameterNotFound, got {response}"
            );
        }
    }
}

/// RULE, the other side of it: once the action IS allowed, the identical write is served at
/// version 1 and the value reads back — whichever document grants it and whichever tier the
/// parameter is written at.
#[tokio::test]
async fn the_same_write_is_served_once_the_encrypt_is_allowed() {
    let router = emulator();
    // The same two principals as above, each carrying the key action in its own identity
    // policy, against a key that delegates to the account.
    let named_user = user(&router, "encrypting-user", ALLOW_THE_WRITE_AND_THE_ENCRYPT).await;
    let session = assumed_role(&router, "encrypting-role", ALLOW_THE_WRITE_AND_THE_ENCRYPT).await;
    let account = account_credential(&router).await;
    let (delegating_key, _delegating_arn) =
        key(&router, "a key delegating to the account", None).await;

    // And a key whose own POLICY allows the action to a principal whose identity policy does
    // not: the two documents that can grant it, so neither alone is assumed to be the one.
    let granted_user = user(&router, "granted-user", ALLOW_THE_WRITE).await;
    let key_policy_grant = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "GrantTheEncrypt",
            "Effect": "Allow",
            "Principal": {"AWS": granted_user.arn.clone()},
            "Action": [ENCRYPT_ACTION, DECRYPT_ACTION],
            "Resource": "*",
        }],
    })
    .to_string();
    let (granting_key, _granting_arn) = key(
        &router,
        "a key whose policy grants the encrypt",
        Some(key_policy_grant),
    )
    .await;

    // Each row: the case, the name it writes, the principal, and the key its permission
    // comes from.
    let rows: Vec<(&str, &str, &Principal, &str)> = vec![
        (
            "the account's own credential on a delegating key",
            "account-on-delegating-key",
            &account,
            delegating_key.as_str(),
        ),
        (
            "an IAM user whose identity policy allows the encrypt",
            "user-with-encrypt",
            &named_user,
            delegating_key.as_str(),
        ),
        (
            "an assumed-role session whose identity policy allows the encrypt",
            "session-with-encrypt",
            &session,
            delegating_key.as_str(),
        ),
        (
            "an IAM user the key's own policy allows the encrypt",
            "user-granted-by-the-key",
            &granted_user,
            granting_key.as_str(),
        ),
    ];

    for (case, slug, principal, key_id) in rows {
        for tier in ["Standard", "Advanced"] {
            let name = format!("/write-allowed/{tier}/{slug}");
            let row = format!("{case} at the {tier} tier");
            let value = format!("the value of {name}");
            let (status, response) = call_as(
                &router,
                &principal.access_key_id,
                "PutParameter",
                &put_body(&name, &value, key_id, tier),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {row:?}: the put must succeed, got {status} with {response}"
            );
            assert_eq!(
                response["Version"].as_i64(),
                Some(1),
                "case {row:?}: expected version 1, got {response}"
            );
            let (status, read) = call_as(
                &router,
                &principal.access_key_id,
                "GetParameter",
                &json!({ "Name": name, "WithDecryption": true }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {row:?}: the read must succeed, got {status} with {read}"
            );
            assert_eq!(
                read["Parameter"]["Value"].as_str(),
                Some(value.as_str()),
                "case {row:?}: expected the stored value back, got {read}"
            );
        }
    }
}
