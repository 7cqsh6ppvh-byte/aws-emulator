// SPDX-License-Identifier: CC0-1.0

//! Attribute-based access control over Secrets Manager: three services, one decision.
//!
//! RULE: the authorization context of a request names the tags the CALLING PRINCIPAL holds
//! under the global condition-key family `aws:PrincipalTag/<key>` — the session tags its
//! mint attached ("you can … use session tags … to control access to resources",
//! `AssumeRoleRequest$Tags`) together with the tags of the IAM identity behind it, the
//! session's value winning where both name one tag — so a statement written over that
//! family decides the call, whether it compares the family directly or substitutes it as the
//! policy variable `${aws:PrincipalTag/<key>}` into another clause's value. One document
//! therefore serves every tenant: a grant comparing the ADDRESSED secret's tag against the
//! caller's own serves the secrets whose tag matches the caller and refuses the rest, and
//! a grant comparing a REQUEST tag against it admits only a write carrying the caller's own
//! value. A refused call is the AWS common `AccessDeniedException` (HTTP 400, the status
//! awsJson1_1 carries a client fault with), worded from the request: the session the
//! credential speaks for, the action and the identifier the request supplied.
//!
//! Three services have to agree for that to hold — IAM holds the role, its tags and its
//! policies, STS mints the tagged session credential and records what it carries, and
//! Secrets Manager takes the decision — so this is the suite that can pin it; a test inside
//! one crate can only ever reach one of them.
//!
//! The rows span what the rule generalises over: where the caller's tag comes from (the
//! mint's session tags, the role's own tags, and a session tag shadowing a role tag of the
//! same key), the tag value (two tenants, and a session carrying no such tag at all), how
//! the clause reads the family (as the compared key, as a policy variable in another
//! clause's value), the operator (`StringEquals`, `StringLike`, `StringNotEquals`, `Null`),
//! the document the clause lives in (the role's identity-based policy and the secret's own
//! resource-based one), the tag the addressed secret carries (the caller's value, another
//! value, no such key) and the operation deciding it (a value read, a metadata read, a
//! batched read of several secrets at once, and a create whose own request tags are
//! compared).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The account every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The Region every request here signs for.
const REGION: &str = "us-east-1";

/// The long-term key every emulator publishes, which is the ambient identity's: the account's
/// own credential, which this service's gate serves, so it is what seeds the secrets.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The tag key the attribute-based documents below are written over.
const TAG_KEY: &str = "squad";

/// The two tag values one document serves apart, and a third nobody carries.
const FIRST_TEAM: &str = "red";
const SECOND_TEAM: &str = "blue";
const THIRD_TEAM: &str = "green";

/// The value every seeded secret holds, so a SERVED read is asserted on the material it
/// answers with rather than on its status alone.
const SECRET_VALUE: &str = "the-stored-credential";

/// The shortest `ClientRequestToken` the modelled version id admits
/// (`SecretVersionIdType` is `@length` 32..64), which is the length the tokens below are
/// padded to.
const TOKEN_MIN_LEN: usize = 32;

/// How many tokens this suite has minted, so no two writes stake one version id: "a
/// `ClientRequestToken` already in use for a different secret" is its own refusal.
static TOKENS: AtomicU64 = AtomicU64::new(0);

/// A `ClientRequestToken` no other write of this binary names: a value-storing write names
/// the version it creates, so every create below carries one.
fn fresh_token() -> String {
    let unique = TOKENS.fetch_add(1, Ordering::Relaxed);
    let mut token = format!("abac-token-{unique}-");
    while token.len() < TOKEN_MIN_LEN {
        token.push('x');
    }
    token
}

/// The error code the AWS "Common Errors" table names an authorization refusal by, and the
/// status awsJson1_1 carries a client fault with.
const ACCESS_DENIED: &str = "AccessDeniedException";
const ACCESS_DENIED_STATUS: u16 = 400;

/// A trust policy letting the account root assume a role AND carry session tags into the
/// session: "to pass session tags … the role's trust policy must allow the `sts:TagSession`
/// action" (`AssumeRoleRequest$Tags`).
const TAGGING_TRUST_POLICY: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Principal":{"AWS":"arn:aws:iam::000000000000:root"},"#,
    r#""Action":["sts:AssumeRole","sts:TagSession"]}]}"#
);

/// The three services this rule spans, over ONE engine, as `core/router/src/lib.rs` mounts
/// them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` and whose
/// credential is `access_key_id` — the key a service reads the caller's identity from.
fn authorization(access_key_id: &str, signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Post one awsQuery form body to a service as the ambient identity.
async fn query(router: &MultiServiceRouter, signing_name: &str, body: String) -> (u16, String) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(AMBIENT_KEY, signing_name))
        .body(Bytes::from(body))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Send one Secrets Manager operation signed with `access_key_id` and answer `(status, body)`.
async fn secrets(
    router: &MultiServiceRouter,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("secretsmanager.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("secretsmanager.{operation}"))
        .header("authorization", authorization(access_key_id, "secretsmanager"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The wire error code (`__type`) of a refusal, without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', '/'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// The `message`/`Message` member of a refusal, whichever casing it carries.
fn message_of(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// Create an IAM role whose trust policy admits a TAGGED assume, carrying `tags` as the
/// role's OWN tags, and answer its ARN.
async fn given_role(router: &MultiServiceRouter, role_name: &str, tags: &[(&str, &str)]) -> String {
    let mut form = format!(
        "Action=CreateRole&Version=2010-05-08&RoleName={role_name}\
         &AssumeRolePolicyDocument={}",
        form_encode(TAGGING_TRUST_POLICY)
    );
    for (position, (key, value)) in tags.iter().enumerate() {
        let index = position + 1;
        form.push_str(&format!(
            "&Tags.member.{index}.Key={}&Tags.member.{index}.Value={}",
            form_encode(key),
            form_encode(value)
        ));
    }
    let (status, body) = query(router, "iam", form).await;
    assert_eq!(
        status, 200,
        "case {role_name:?}: expected CreateRole to be served, got {status} {body}"
    );
    element(&body, "Arn")
}

/// Put `document` in force as the role's inline policy, which is what `iam:PutRolePolicy`
/// does: the next request the role's sessions make is judged by it.
async fn given_role_policy(router: &MultiServiceRouter, role_name: &str, document: &Value) {
    let (status, body) = query(
        router,
        "iam",
        format!(
            "Action=PutRolePolicy&Version=2010-05-08&RoleName={role_name}\
             &PolicyName=abac&PolicyDocument={}",
            form_encode(&document.to_string())
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {role_name:?}: expected PutRolePolicy to be served, got {status} {body}"
    );
}

/// Assume `role_arn` under `session_name`, carrying `tags` as the session's tags, and answer
/// the access key id of the credential STS minted for it.
async fn assume_role_tagged(
    router: &MultiServiceRouter,
    role_arn: &str,
    session_name: &str,
    tags: &[(&str, &str)],
) -> String {
    let mut form = format!(
        "Action=AssumeRole&Version=2011-06-15&RoleArn={}&RoleSessionName={session_name}",
        form_encode(role_arn)
    );
    for (position, (key, value)) in tags.iter().enumerate() {
        let index = position + 1;
        form.push_str(&format!(
            "&Tags.member.{index}.Key={}&Tags.member.{index}.Value={}",
            form_encode(key),
            form_encode(value)
        ));
    }
    let (status, body) = query(router, "sts", form).await;
    assert_eq!(
        status, 200,
        "case {session_name:?} {tags:?}: expected AssumeRole to be served, got {status} {body}"
    );
    element(&body, "AccessKeyId")
}

/// The ARN the session `session_name` of `role_name` speaks for, which is what a refusal of
/// its request names as the principal.
fn session_arn(role_name: &str, session_name: &str) -> String {
    format!("arn:aws:sts::{ACCOUNT}:assumed-role/{role_name}/{session_name}")
}

/// Create one secret as the account's own credential, tagged `tags`, and answer the ARN the
/// account holds it under — whose six trailing characters only the create reports.
async fn given_secret(router: &MultiServiceRouter, name: &str, tags: &[(&str, &str)]) -> String {
    let mut body = json!({
        "Name": name,
        "SecretString": SECRET_VALUE,
        "ClientRequestToken": fresh_token(),
    });
    if !tags.is_empty() {
        body["Tags"] = Value::Array(
            tags.iter()
                .map(|(key, value)| json!({"Key": key, "Value": value}))
                .collect(),
        );
    }
    let (status, created) = secrets(router, AMBIENT_KEY, "CreateSecret", &body).await;
    assert_eq!(
        status, 200,
        "case {name:?}: expected the account's own credential to be served the create, got \
         {status} {created}"
    );
    created["ARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no ARN in {created}"))
        .to_string()
}

/// IAM's refusal sentence for `operation` on the identifier `supplied`, as a caller whose
/// documents allow nothing about that request reads it.
fn no_grant_refusal(session: &str, operation: &str, supplied: &str) -> String {
    format!(
        "User: {session} is not authorized to perform: secretsmanager:{operation} on resource: \
         {supplied} because no identity-based policy allows the secretsmanager:{operation} action"
    )
}

/// An identity-based document allowing `actions` on every resource, qualified by `condition`.
fn allow_if(actions: Value, condition: Value) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": actions,
            "Resource": "*",
            "Condition": condition,
        }],
    })
}

/// The clause an attribute-based grant is written with: the ADDRESSED secret's tag compared
/// against the CALLER's own, through the policy variable that stands for it.
fn resource_tag_matches_the_caller() -> Value {
    json!({
        "StringEquals": {
            format!("aws:ResourceTag/{TAG_KEY}"): format!("${{aws:PrincipalTag/{TAG_KEY}}}"),
        },
    })
}

/// RULE: one grant comparing the addressed secret's tag against the caller's own serves the
/// secrets whose tag matches the calling session and refuses every other, so the same
/// document serves each tenant its own secrets — and a session carrying no such tag is
/// served none of them.
#[tokio::test]
async fn one_abac_grant_serves_each_session_the_secrets_its_own_tag_names() {
    let router = build_router();
    let first = given_secret(&router, "abac/first-team", &[(TAG_KEY, FIRST_TEAM)]).await;
    let second = given_secret(&router, "abac/second-team", &[(TAG_KEY, SECOND_TEAM)]).await;
    let untagged = given_secret(&router, "abac/untagged", &[("owner", "platform")]).await;

    // ONE role, ONE statement: every session of it is admitted to the secrets its own tag
    // names.
    let role = "secrets-abac-reader";
    let role_arn = given_role(&router, role, &[]).await;
    given_role_policy(
        &router,
        role,
        &allow_if(
            json!(["secretsmanager:GetSecretValue", "secretsmanager:DescribeSecret"]),
            resource_tag_matches_the_caller(),
        ),
    )
    .await;

    let first_session = "first-reader";
    let second_session = "second-reader";
    let bare_session = "bare-reader";
    let first_key = assume_role_tagged(
        &router,
        &role_arn,
        first_session,
        &[(TAG_KEY, FIRST_TEAM)],
    )
    .await;
    let second_key = assume_role_tagged(
        &router,
        &role_arn,
        second_session,
        &[(TAG_KEY, SECOND_TEAM)],
    )
    .await;
    let bare_key = assume_role_tagged(&router, &role_arn, bare_session, &[]).await;

    // (case, the session's key, the session name, the secret it addresses, the operation,
    //  whether the call is served)
    let rows: Vec<(&str, &str, &str, &String, &str, bool)> = vec![
        (
            "the secret tagged for the session's own team",
            &first_key,
            first_session,
            &first,
            "GetSecretValue",
            true,
        ),
        (
            "the secret tagged for another team",
            &first_key,
            first_session,
            &second,
            "GetSecretValue",
            false,
        ),
        (
            "a secret carrying no tag of that key at all",
            &first_key,
            first_session,
            &untagged,
            "GetSecretValue",
            false,
        ),
        (
            "a metadata read of the session's own secret",
            &first_key,
            first_session,
            &first,
            "DescribeSecret",
            true,
        ),
        (
            "a metadata read of another team's secret",
            &first_key,
            first_session,
            &second,
            "DescribeSecret",
            false,
        ),
        (
            "the other team's session, reading ITS own secret",
            &second_key,
            second_session,
            &second,
            "GetSecretValue",
            true,
        ),
        (
            "the other team's session, reading the first team's secret",
            &second_key,
            second_session,
            &first,
            "GetSecretValue",
            false,
        ),
        (
            "a session of the same role carrying no tag at all",
            &bare_key,
            bare_session,
            &first,
            "GetSecretValue",
            false,
        ),
        (
            "that untagged session, on the other team's secret",
            &bare_key,
            bare_session,
            &second,
            "GetSecretValue",
            false,
        ),
    ];

    for (case, key, session_name, secret, operation, served) in rows {
        let (status, answered) =
            secrets(&router, key, operation, &json!({"SecretId": secret})).await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the {operation} to be served, got {status} {answered}"
            );
            if operation == "GetSecretValue" {
                assert_eq!(
                    answered.get("SecretString").and_then(Value::as_str),
                    Some(SECRET_VALUE),
                    "case {case:?}: expected the stored value, got {answered}"
                );
            }
            continue;
        }
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (ACCESS_DENIED_STATUS, ACCESS_DENIED),
            "case {case:?}: expected the {operation} to be refused, got {status} {answered}"
        );
        assert_eq!(
            message_of(&answered),
            no_grant_refusal(&session_arn(role, session_name), operation, secret),
            "case {case:?}: expected IAM's own sentence, got {answered}"
        );
        assert!(
            !answered.to_string().contains(SECRET_VALUE),
            "case {case:?}: a refused read must disclose no material, got {answered}"
        );
    }
}

/// RULE: a batched read is authorized per secret, so an attribute-based grant answers 200
/// with the secrets the caller's own tag names in `SecretValues` and reports each secret it
/// does not name as one `Errors` entry carrying the refusal that secret's single read would
/// have been answered with — the batch itself is not refused.
#[tokio::test]
async fn a_batched_read_reports_each_tag_mismatched_secret_as_an_error_entry() {
    let router = build_router();
    let first = given_secret(&router, "abac/batch-first", &[(TAG_KEY, FIRST_TEAM)]).await;
    let second = given_secret(&router, "abac/batch-second", &[(TAG_KEY, SECOND_TEAM)]).await;
    let untagged = given_secret(&router, "abac/batch-untagged", &[]).await;

    let role = "secrets-abac-batch-reader";
    let role_arn = given_role(&router, role, &[]).await;
    // The batch itself is granted outright; each secret it answers for needs the read, which
    // is what the attribute-based clause decides.
    given_role_policy(
        &router,
        role,
        &json!({
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Effect": "Allow",
                    "Action": "secretsmanager:BatchGetSecretValue",
                    "Resource": "*",
                },
                {
                    "Effect": "Allow",
                    "Action": "secretsmanager:GetSecretValue",
                    "Resource": "*",
                    "Condition": resource_tag_matches_the_caller(),
                },
            ],
        }),
    )
    .await;
    let session_name = "batch-reader";
    let key = assume_role_tagged(&router, &role_arn, session_name, &[(TAG_KEY, FIRST_TEAM)]).await;

    // (case, the ids the batch names, the ids it must answer with values for, the ids it must
    //  report as errors)
    type BatchRow<'a> = (&'a str, Vec<&'a String>, Vec<&'a String>, Vec<&'a String>);
    let rows: Vec<BatchRow<'_>> = vec![
        (
            "one matching secret alone",
            vec![&first],
            vec![&first],
            vec![],
        ),
        (
            "one mismatching secret alone",
            vec![&second],
            vec![],
            vec![&second],
        ),
        (
            "a matching and a mismatching secret",
            vec![&first, &second],
            vec![&first],
            vec![&second],
        ),
        (
            "a matching secret beside two the grant does not name",
            vec![&second, &first, &untagged],
            vec![&first],
            vec![&second, &untagged],
        ),
    ];

    for (case, named, served, refused) in rows {
        let (status, answered) = secrets(
            &router,
            &key,
            "BatchGetSecretValue",
            &json!({"SecretIdList": named}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the batch itself to be served, got {status} {answered}"
        );
        let values: Vec<String> = answered
            .get("SecretValues")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: no SecretValues in {answered}"))
            .iter()
            .map(|entry| entry["ARN"].as_str().unwrap_or_default().to_string())
            .collect();
        let expected_values: Vec<String> = served.iter().map(|arn| (*arn).clone()).collect();
        assert_eq!(
            values, expected_values,
            "case {case:?}: expected the matching secrets' values, got {answered}"
        );
        for entry in answered
            .get("SecretValues")
            .and_then(Value::as_array)
            .unwrap_or(&Vec::new())
        {
            assert_eq!(
                entry.get("SecretString").and_then(Value::as_str),
                Some(SECRET_VALUE),
                "case {case:?}: expected the stored value in each served entry, got {answered}"
            );
        }
        let errors: Vec<(String, String, String)> = answered
            .get("Errors")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: no Errors in {answered}"))
            .iter()
            .map(|entry| {
                (
                    entry["SecretId"].as_str().unwrap_or_default().to_string(),
                    entry["ErrorCode"].as_str().unwrap_or_default().to_string(),
                    entry["Message"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let expected_errors: Vec<(String, String, String)> = refused
            .iter()
            .map(|arn| {
                (
                    (*arn).clone(),
                    ACCESS_DENIED.to_string(),
                    no_grant_refusal(
                        &session_arn(role, session_name),
                        "GetSecretValue",
                        arn.as_str(),
                    ),
                )
            })
            .collect();
        assert_eq!(
            errors, expected_errors,
            "case {case:?}: expected one AccessDeniedException entry per refused secret, got \
             {answered}"
        );
    }
}

/// RULE: a grant conditioned on the caller's own tag decides a WRITE by the tags the request
/// carries, so a create tagged with the caller's own value is served — and really creates the
/// secret, tagged as asked — while one tagged for another value, or carrying no such tag, is
/// refused and creates nothing.
#[tokio::test]
async fn a_create_conditioned_on_the_callers_tag_admits_only_its_own_value() {
    let router = build_router();
    let role = "secrets-abac-writer";
    let role_arn = given_role(&router, role, &[]).await;
    given_role_policy(
        &router,
        role,
        &json!({
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Effect": "Allow",
                    "Action": "secretsmanager:CreateSecret",
                    "Resource": "*",
                    "Condition": {
                        "StringEquals": {
                            format!("aws:RequestTag/{TAG_KEY}"):
                                format!("${{aws:PrincipalTag/{TAG_KEY}}}"),
                        },
                    },
                },
                {
                    "Effect": "Allow",
                    "Action": "secretsmanager:DescribeSecret",
                    "Resource": "*",
                },
            ],
        }),
    )
    .await;
    let session_name = "unit-writer";
    let key = assume_role_tagged(&router, &role_arn, session_name, &[(TAG_KEY, FIRST_TEAM)]).await;

    // (case, the secret's name, the tags the create carries, whether it is served)
    let rows: Vec<(&str, &str, Vec<Value>, bool)> = vec![
        (
            "tagged with the session's own value",
            "abac/write-own",
            vec![json!({"Key": TAG_KEY, "Value": FIRST_TEAM})],
            true,
        ),
        (
            "tagged for another value",
            "abac/write-other",
            vec![json!({"Key": TAG_KEY, "Value": SECOND_TEAM})],
            false,
        ),
        (
            "carrying no tag of that key",
            "abac/write-untagged",
            vec![json!({"Key": "owner", "Value": "platform"})],
            false,
        ),
        (
            "carrying no tags at all",
            "abac/write-bare",
            Vec::new(),
            false,
        ),
    ];

    for (case, name, tags, served) in rows {
        let mut body = json!({
            "Name": name,
            "SecretString": SECRET_VALUE,
            "ClientRequestToken": fresh_token(),
        });
        if !tags.is_empty() {
            body["Tags"] = Value::Array(tags);
        }
        let (status, answered) = secrets(&router, &key, "CreateSecret", &body).await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the create to be served, got {status} {answered}"
            );
            // Backed by real state: the created secret reads back through this service's own
            // metadata read, carrying the tag the create asked for.
            let (status, described) =
                secrets(&router, &key, "DescribeSecret", &json!({"SecretId": name})).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the created secret to read back, got {status} \
                 {described}"
            );
            let held: Vec<(String, String)> = described
                .get("Tags")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("case {case:?}: no Tags in {described}"))
                .iter()
                .map(|tag| {
                    (
                        tag["Key"].as_str().unwrap_or_default().to_string(),
                        tag["Value"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect();
            assert_eq!(
                held,
                vec![(TAG_KEY.to_string(), FIRST_TEAM.to_string())],
                "case {case:?}: expected the secret to carry the tag the create asked for, got \
                 {described}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (ACCESS_DENIED_STATUS, ACCESS_DENIED),
            "case {case:?}: expected the create to be refused, got {status} {answered}"
        );
        assert_eq!(
            message_of(&answered),
            no_grant_refusal(&session_arn(role, session_name), "CreateSecret", name),
            "case {case:?}: expected IAM's own sentence naming the supplied name, got {answered}"
        );
        // A refused create performs nothing, so the secret it named does not exist — which
        // the account's own credential, served either way, is what shows.
        let (status, described) = secrets(
            &router,
            AMBIENT_KEY,
            "DescribeSecret",
            &json!({"SecretId": name}),
        )
        .await;
        assert_eq!(
            (status, error_code(&described).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: expected the refused create to have stored nothing, got {status} \
             {described}"
        );
    }
}

/// RULE: the caller's tags are the session tags its mint attached TOGETHER WITH the tags of
/// the IAM identity behind it — a session of a tagged role carries the role's tags — and
/// where both name one tag the session's value is the one in force.
#[tokio::test]
async fn the_callers_tags_are_the_sessions_and_the_roles_together() {
    let router = build_router();
    let first = given_secret(&router, "abac/role-first", &[(TAG_KEY, FIRST_TEAM)]).await;
    let third = given_secret(&router, "abac/role-third", &[(TAG_KEY, THIRD_TEAM)]).await;

    // The ROLE itself carries the tag; its sessions inherit it unless their own mint names it.
    let role = "secrets-abac-tagged-role";
    let role_arn = given_role(&router, role, &[(TAG_KEY, THIRD_TEAM)]).await;
    given_role_policy(
        &router,
        role,
        &allow_if(
            json!("secretsmanager:GetSecretValue"),
            resource_tag_matches_the_caller(),
        ),
    )
    .await;
    let inheriting = "inheriting-reader";
    let shadowing = "shadowing-reader";
    let inheriting_key = assume_role_tagged(&router, &role_arn, inheriting, &[]).await;
    let shadowing_key = assume_role_tagged(
        &router,
        &role_arn,
        shadowing,
        // The same key in another spelling: a principal's "tag key–value pairs are not case
        // sensitive, but case is preserved" (`AssumeRoleRequest$Tags`), so this is the SAME
        // tag as the role's and the session's value is the one in force.
        &[("SQUAD", FIRST_TEAM)],
    )
    .await;

    // (case, the session's key, its name, the secret, whether the read is served)
    let rows: Vec<(&str, &str, &str, &String, bool)> = vec![
        (
            "a session with no tags of its own, on the secret the ROLE's tag names",
            &inheriting_key,
            inheriting,
            &third,
            true,
        ),
        (
            "that same session, on a secret the role's tag does not name",
            &inheriting_key,
            inheriting,
            &first,
            false,
        ),
        (
            "a session whose own tag shadows the role's, on the secret its tag names",
            &shadowing_key,
            shadowing,
            &first,
            true,
        ),
        (
            "that same session, on the secret the role's own tag named",
            &shadowing_key,
            shadowing,
            &third,
            false,
        ),
    ];

    for (case, key, session_name, secret, served) in rows {
        let (status, answered) =
            secrets(&router, key, "GetSecretValue", &json!({"SecretId": secret})).await;
        if served {
            assert_eq!(
                (status, answered.get("SecretString").and_then(Value::as_str)),
                (200, Some(SECRET_VALUE)),
                "case {case:?}: expected the stored value, got {status} {answered}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (ACCESS_DENIED_STATUS, ACCESS_DENIED),
            "case {case:?}: expected the read to be refused, got {status} {answered}"
        );
        assert_eq!(
            message_of(&answered),
            no_grant_refusal(&session_arn(role, session_name), "GetSecretValue", secret),
            "case {case:?}: expected IAM's own sentence, got {answered}"
        );
    }
}

/// RULE: a clause over the caller's own tag family is decided under each of IAM's operators
/// and in either kind of document — the caller's identity-based policy and the addressed
/// secret's own resource-based one — because the family is answered for whether or not the
/// caller carries the key: a positive comparison over a tag it does not hold cannot hold,
/// and `Null` reports the difference.
#[tokio::test]
async fn a_clause_over_the_callers_tag_is_decided_under_every_operator() {
    let router = build_router();
    let secret = given_secret(&router, "abac/operators", &[(TAG_KEY, FIRST_TEAM)]).await;

    let role = "secrets-abac-operators";
    let role_arn = given_role(&router, role, &[]).await;
    let session_name = "operator-reader";
    let key = assume_role_tagged(&router, &role_arn, session_name, &[(TAG_KEY, FIRST_TEAM)]).await;

    // Everything the resource-policy rows need: an unconditioned identity grant, so what each
    // of those rows decides is the clause in the SECRET's own document.
    let unconditioned = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": "secretsmanager:GetSecretValue",
            "Resource": "*",
        }],
    });

    // (case, the clause, whether it lives in the secret's own policy as a Deny, whether the
    //  read is served)
    let rows: Vec<(&str, Value, bool, bool)> = vec![
        (
            "an identity grant naming the tag's own value",
            json!({"StringEquals": {format!("aws:PrincipalTag/{TAG_KEY}"): FIRST_TEAM}}),
            false,
            true,
        ),
        (
            "an identity grant naming another value",
            json!({"StringEquals": {format!("aws:PrincipalTag/{TAG_KEY}"): SECOND_TEAM}}),
            false,
            false,
        ),
        (
            "an identity grant matching the value by pattern",
            json!({"StringLike": {format!("aws:PrincipalTag/{TAG_KEY}"): "r*"}}),
            false,
            true,
        ),
        (
            "an identity grant excluding another value",
            json!({"StringNotEquals": {format!("aws:PrincipalTag/{TAG_KEY}"): SECOND_TEAM}}),
            false,
            true,
        ),
        (
            "an identity grant over a tag key the caller does not hold",
            json!({"StringEquals": {"aws:PrincipalTag/project": FIRST_TEAM}}),
            false,
            false,
        ),
        (
            "an identity grant requiring the tag to be present",
            json!({"Null": {format!("aws:PrincipalTag/{TAG_KEY}"): "false"}}),
            false,
            true,
        ),
        (
            "an identity grant requiring a tag key the caller does not hold to be absent",
            json!({"Null": {"aws:PrincipalTag/project": "true"}}),
            false,
            true,
        ),
        (
            "an identity grant requiring the tag it holds to be absent",
            json!({"Null": {format!("aws:PrincipalTag/{TAG_KEY}"): "true"}}),
            false,
            false,
        ),
        (
            "a resource-policy deny of the caller's own tag value",
            json!({"StringEquals": {format!("aws:PrincipalTag/{TAG_KEY}"): FIRST_TEAM}}),
            true,
            false,
        ),
        (
            "a resource-policy deny of another tag value",
            json!({"StringEquals": {format!("aws:PrincipalTag/{TAG_KEY}"): SECOND_TEAM}}),
            true,
            true,
        ),
        (
            "a resource-policy deny of everything but the caller's own tag value",
            json!({"StringNotEquals": {format!("aws:PrincipalTag/{TAG_KEY}"): FIRST_TEAM}}),
            true,
            true,
        ),
    ];

    for (case, clause, in_resource_policy, served) in rows {
        let document = if in_resource_policy {
            unconditioned.clone()
        } else {
            allow_if(json!("secretsmanager:GetSecretValue"), clause.clone())
        };
        given_role_policy(&router, role, &document).await;
        let attached = if in_resource_policy {
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Sid": "DeniedByTheCallersTag",
                    "Effect": "Deny",
                    "Principal": "*",
                    "Action": "secretsmanager:GetSecretValue",
                    "Resource": "*",
                    "Condition": clause.clone(),
                }],
            })
        } else {
            // Nothing in the secret's own document, so each identity row decides on its own.
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Sid": "SaysNothing",
                    "Effect": "Allow",
                    "Principal": "*",
                    "Action": "secretsmanager:TagResource",
                    "Resource": "*",
                }],
            })
        };
        let (status, written) = secrets(
            &router,
            AMBIENT_KEY,
            "PutResourcePolicy",
            &json!({"SecretId": &secret, "ResourcePolicy": attached.to_string()}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the policy to attach, got {status} {written}"
        );

        let (status, answered) = secrets(
            &router,
            &key,
            "GetSecretValue",
            &json!({"SecretId": &secret}),
        )
        .await;
        if served {
            assert_eq!(
                (status, answered.get("SecretString").and_then(Value::as_str)),
                (200, Some(SECRET_VALUE)),
                "case {case:?}: expected the stored value, got {status} {answered}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (ACCESS_DENIED_STATUS, ACCESS_DENIED),
            "case {case:?}: expected the read to be refused, got {status} {answered}"
        );
        assert!(
            message_of(&answered).starts_with(&format!(
                "User: {} is not authorized to perform: secretsmanager:GetSecretValue",
                session_arn(role, session_name)
            )),
            "case {case:?}: expected the refusal to name the session and the action, got {:?}",
            message_of(&answered)
        );
    }
}
