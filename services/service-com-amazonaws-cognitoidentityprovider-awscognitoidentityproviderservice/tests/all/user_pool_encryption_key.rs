// SPDX-License-Identifier: CC0-1.0

//! The customer managed key a user pool is encrypted at rest under, over the wire,
//! driven through the router exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`) against the key service
//! mounted beside this one on one shared engine — so every key below is a key that
//! service really holds, with the key policy it really stores.
//!
//! The rule under test: a user-pool write whose `KeyConfiguration` names a
//! `KmsKeyArn` — "the Amazon Resource Name (ARN) of the KMS key used for
//! encryption" (`KeyConfigurationType.KmsKeyArn`) — is admitted only when the key
//! service holds, in the Region the pool lives in, a SYMMETRIC encryption key that
//! identifier names and whose own key policy does not withhold `kms:DescribeKey`
//! from Amazon Cognito; otherwise the write is refused `400
//! InvalidParameterException`, with a sentence of its own for each way the key
//! fails, and nothing is stored. The same question is asked by both operations that
//! write a pool's key configuration, `CreateUserPool` and `UpdateUserPool`.
//!
//! The create table's rows differ along what the rule generalises over: the FORM of
//! the identifier (a key ARN, an alias ARN, no key at all), the key's SPEC
//! (symmetric, RSA, HMAC, elliptic-curve) and whether it is single- or
//! multi-Region, the REGION that holds it (this pool's, another one's, none), and
//! what its key POLICY says about this service (names it, names it under a
//! condition this read settles, names it under a condition this read cannot settle,
//! denies it, says nothing about it). Every assertion names the case and reports
//! the actual value.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

/// The Region the pools below live in.
const REGION: &str = "us-east-1";

/// A Region that is NOT the pools' own, for the key a pool's endpoint does not hold.
const OTHER_REGION: &str = "us-west-2";

/// The local name of this service's Smithy shape, which is the `X-Amz-Target` prefix.
const COGNITO_TARGET_PREFIX: &str = "AWSCognitoIdentityProviderService";

/// The `X-Amz-Target` prefix of the key service.
const KMS_TARGET_PREFIX: &str = "TrentService";

/// The service principal Amazon Cognito calls the key service as, which a key
/// policy written for this service names.
const COGNITO_SERVICE_PRINCIPAL: &str = "cognito-idp.amazonaws.com";

/// The key spec of the one kind of key a pool's data is sealed under (the key
/// service's `KeySpec` enumeration,
/// `smithy_query(query="shape",shape="KeySpec")` of that service's model).
const SYMMETRIC_DEFAULT: &str = "SYMMETRIC_DEFAULT";

/// The error class every refusal below travels in
/// (`smithy_query(query="operation",operation="CreateUserPool")`).
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// Cognito and the key service over ONE shared engine, as `core/router/src/lib.rs`
/// mounts them: the key a pool names is resolved where that service holds it.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(cognito_idp::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// A SigV4 `Authorization` whose credential scope names `service` in `region`,
/// which is what routes the request and names the Region it is signed for. The
/// signature is never checked here.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One `awsJson` call to the service whose signing name is `service`, addressed by
/// `X-Amz-Target`, as its status and parsed body.
async fn json_call(
    router: &MultiServiceRouter,
    service: &str,
    region: &str,
    target: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", target)
        .header("authorization", authorization(service, region))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Cognito call in `REGION`, as its status and parsed body.
async fn cognito(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    json_call(
        router,
        "cognito-idp",
        REGION,
        &format!("{COGNITO_TARGET_PREFIX}.{operation}"),
        body,
    )
    .await
}

/// A Cognito call that must answer 200, with its response body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = cognito(router, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// One key-service call in `region` that must answer 200.
async fn kms(router: &MultiServiceRouter, region: &str, operation: &str, body: &Value) -> Value {
    let (status, payload) =
        json_call(router, "kms", region, &format!("{KMS_TARGET_PREFIX}.{operation}"), body).await;
    assert_eq!(
        status, 200,
        "KMS {operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// The wire error code of an error body (`__type`), without its namespace.
fn error_code(body: &Value) -> String {
    body["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The sentence an error body carries.
fn error_message(body: &Value) -> String {
    body["message"]
        .as_str()
        .or_else(|| body["Message"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// The statement the key service writes into the key policy of a key created
/// without one, which gives the account that owns the key permission to use it (the
/// key service's `CreateKeyRequest.Policy`). Every document below carries it, as a
/// real key policy does: a document leaving the caller no path to a later
/// `PutKeyPolicy` is one the key service refuses outright.
fn account_statement() -> Value {
    json!({
        "Sid": "Enable IAM User Permissions",
        "Effect": "Allow",
        "Principal": { "AWS": engine::emulator_arn("iam", "", "root") },
        "Action": "kms:*",
        "Resource": "*"
    })
}

/// A statement granting Amazon Cognito the operations a pool's encryption at rest
/// needs, under `condition` when one is given.
fn cognito_statement(condition: Option<Value>) -> Value {
    let mut statement = json!({
        "Sid": "AllowCognitoToUseTheKey",
        "Effect": "Allow",
        "Principal": { "Service": COGNITO_SERVICE_PRINCIPAL },
        "Action": ["kms:DescribeKey", "kms:GenerateDataKey*", "kms:Encrypt", "kms:Decrypt"],
        "Resource": "*"
    });
    if let Some(condition) = condition {
        statement["Condition"] = condition;
    }
    statement
}

/// A statement denying Amazon Cognito the read a pool write performs on the key.
fn deny_cognito_statement() -> Value {
    json!({
        "Sid": "DenyCognitoTheKey",
        "Effect": "Deny",
        "Principal": { "Service": COGNITO_SERVICE_PRINCIPAL },
        "Action": "kms:DescribeKey",
        "Resource": "*"
    })
}

/// One key policy document carrying `statements`.
fn key_policy(statements: Vec<Value>) -> String {
    json!({ "Version": "2012-10-17", "Id": "key-policy-under-test", "Statement": statements })
        .to_string()
}

/// Create a key in `region` from `request` and return the ARN the key service
/// minted for it.
async fn created_key(router: &MultiServiceRouter, region: &str, request: &Value) -> String {
    let created = kms(router, region, "CreateKey", request).await;
    created["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateKey must mint a key ARN, got {created}"))
        .to_string()
}

/// A symmetric encryption key in `REGION` whose policy carries `statements`.
async fn symmetric_key(router: &MultiServiceRouter, statements: Vec<Value>) -> String {
    created_key(
        router,
        REGION,
        &json!({ "KeySpec": SYMMETRIC_DEFAULT, "Policy": key_policy(statements) }),
    )
    .await
}

/// The alias ARN of an alias the key service holds for the key `key_arn` names: the
/// key's own ARN with the alias naming it in place of the key's resource, which is
/// the ARN form the key service mints an alias under.
async fn alias_arn_for(router: &MultiServiceRouter, key_arn: &str, alias_name: &str) -> String {
    kms(
        router,
        REGION,
        "CreateAlias",
        &json!({ "AliasName": alias_name, "TargetKeyId": key_arn }),
    )
    .await;
    let (prefix, _) = key_arn
        .split_once(":key/")
        .unwrap_or_else(|| panic!("a key ARN names its key under key/, got {key_arn:?}"));
    format!("{prefix}:{alias_name}")
}

/// The sentence a write naming an ALIAS is refused with.
fn alias_message(identifier: &str) -> String {
    format!("KMS key {identifier} is an alias. Specify the ARN of the KMS key instead.")
}

/// The sentence a write naming a key this Region does not hold is refused with.
fn absent_message(identifier: &str) -> String {
    format!("KMS Key {identifier} does not exist")
}

/// The sentence a write whose key the key policy withholds from this service is
/// refused with.
fn not_authorized_message(identifier: &str) -> String {
    format!(
        "Cognito is not authorized to perform: kms:DescribeKey on KMS Key {identifier} because \
         the resource does not exist in this Region, no resource-based policies allow access, or \
         a resource-based policy explicitly denies access"
    )
}

/// The sentence a write naming a key that is not a symmetric encryption key is
/// refused with.
fn key_spec_message(identifier: &str) -> String {
    format!("KMS Key {identifier} does not meet expected KeySpec:{SYMMETRIC_DEFAULT}.")
}

/// What a row expects of the write it drives.
#[derive(Debug, Clone)]
enum Expected {
    /// The pool is created and reports the key configuration the request named.
    Served,
    /// The write is refused `400 InvalidParameterException` with this sentence, and
    /// nothing is stored.
    Refused(String),
}

/// Whether any pool this account holds carries `pool_name`.
async fn pool_exists(router: &MultiServiceRouter, pool_name: &str) -> bool {
    // `QueryLimitType`'s range maximum, the most pools one page serves
    // (`smithy_query(query="operation",operation="ListUserPools")`).
    let listed = ok(router, "ListUserPools", &json!({ "MaxResults": 60 })).await;
    listed["UserPools"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .any(|pool| pool["Name"].as_str() == Some(pool_name))
}

/// The `KeyConfiguration` the pool `user_pool_id` names holds, as
/// `DescribeUserPool` renders it.
async fn described_key_configuration(router: &MultiServiceRouter, user_pool_id: &str) -> Value {
    ok(
        router,
        "DescribeUserPool",
        &json!({ "UserPoolId": user_pool_id }),
    )
    .await["UserPool"]["KeyConfiguration"]
        .clone()
}

/// RULE: a `CreateUserPool` whose `KeyConfiguration` names a key is served only when
/// the key service holds, in the pool's own Region, a symmetric encryption key that
/// identifier names and whose key policy does not withhold `kms:DescribeKey` from
/// Amazon Cognito; every other key is refused `400 InvalidParameterException` with
/// the sentence of its own defect, and no pool is created.
#[tokio::test]
async fn create_user_pool_admits_only_a_symmetric_key_this_region_holds_and_cognito_may_read() {
    let router = router();
    // The key every "served" row names: a symmetric encryption key whose policy
    // names this service's principal.
    let admitted = symmetric_key(&router, vec![account_statement(), cognito_statement(None)]).await;
    // The same grant, narrowed by the condition keys the read really carries — the
    // pool it is made for and the account that owns it — which is how such a policy
    // is written in practice.
    let scoped = symmetric_key(
        &router,
        vec![
            account_statement(),
            cognito_statement(Some(json!({
                "StringEquals": { "aws:SourceAccount": engine::emulator_account_id() },
                "ArnLike": {
                    "aws:SourceArn": format!(
                        "arn:aws:cognito-idp:{REGION}:{}:userpool/*",
                        engine::emulator_account_id()
                    )
                }
            }))),
        ],
    )
    .await;
    // The same grant under a condition key this read carries no value for, which
    // decides nothing: a statement this evaluation cannot settle withholds nothing.
    let unsettled = symmetric_key(
        &router,
        vec![
            account_statement(),
            cognito_statement(Some(
                json!({ "StringEquals": { "kms:EncryptionContext:tenant": "acme" } }),
            )),
        ],
    )
    .await;
    // A multi-Region key of the same spec, whose key id carries the `mrk-` form.
    let multi_region = created_key(
        &router,
        REGION,
        &json!({
            "KeySpec": SYMMETRIC_DEFAULT,
            "MultiRegion": true,
            "Policy": key_policy(vec![account_statement(), cognito_statement(None)]),
        }),
    )
    .await;
    // The key policies that withhold the read: one that says nothing about this
    // service (the document the key service writes for a key created without one)
    // and one that denies it outright.
    let silent = created_key(&router, REGION, &json!({ "KeySpec": SYMMETRIC_DEFAULT })).await;
    let denied = symmetric_key(
        &router,
        vec![
            account_statement(),
            cognito_statement(None),
            deny_cognito_statement(),
        ],
    )
    .await;
    // Keys of every other spec the key service mints, each with the key usage that
    // spec supports, and each granted to this service so the spec is what refuses
    // them (`smithy_query(query="shape",shape="KeySpec")` of that service's model).
    let asymmetric_specs = [
        ("an RSA key", "RSA_2048", "ENCRYPT_DECRYPT"),
        ("an HMAC key", "HMAC_256", "GENERATE_VERIFY_MAC"),
        ("an elliptic-curve key", "ECC_NIST_P256", "SIGN_VERIFY"),
    ];
    let mut rows: Vec<(&str, Value, Expected)> = Vec::new();
    for (case, key_spec, key_usage) in asymmetric_specs {
        let key_arn = created_key(
            &router,
            REGION,
            &json!({
                "KeySpec": key_spec,
                "KeyUsage": key_usage,
                "Policy": key_policy(vec![account_statement(), cognito_statement(None)]),
            }),
        )
        .await;
        rows.push((
            case,
            json!({ "KeyType": "CUSTOMER_MANAGED_KEY", "KmsKeyArn": key_arn.clone() }),
            Expected::Refused(key_spec_message(&key_arn)),
        ));
    }
    // A key of another Region: a KMS key is a regional resource, so this pool's
    // endpoint holds no key its ARN names.
    let elsewhere = created_key(
        &router,
        OTHER_REGION,
        &json!({
            "KeySpec": SYMMETRIC_DEFAULT,
            "Policy": key_policy(vec![account_statement(), cognito_statement(None)]),
        }),
    )
    .await;
    // An alias of the admitted key, which names a key without being one.
    let alias = alias_arn_for(&router, &admitted, "alias/pool-encryption").await;
    // A well-formed key ARN the key service minted for nobody.
    let unminted = format!(
        "arn:aws:kms:{REGION}:{}:key/9b1c7e2a-55d4-4f1b-8f9e-2a6c4d8e0f31",
        engine::emulator_account_id()
    );
    rows.extend([
        (
            "no key configuration at all, which is the Amazon Web Services owned key",
            Value::Null,
            Expected::Served,
        ),
        (
            "a key type naming no key",
            json!({ "KeyType": "AWS_OWNED_KEY" }),
            Expected::Served,
        ),
        (
            "a symmetric key whose policy names this service",
            json!({ "KeyType": "CUSTOMER_MANAGED_KEY", "KmsKeyArn": admitted.clone() }),
            Expected::Served,
        ),
        (
            "a symmetric key whose grant is scoped to this account's pools",
            json!({ "KeyType": "CUSTOMER_MANAGED_KEY", "KmsKeyArn": scoped }),
            Expected::Served,
        ),
        (
            "a symmetric key whose grant hinges on a condition this read cannot settle",
            json!({ "KeyType": "CUSTOMER_MANAGED_KEY", "KmsKeyArn": unsettled }),
            Expected::Served,
        ),
        (
            "a multi-Region symmetric key whose policy names this service",
            json!({ "KeyType": "CUSTOMER_MANAGED_KEY", "KmsKeyArn": multi_region }),
            Expected::Served,
        ),
        (
            "a symmetric key whose policy says nothing about this service",
            json!({ "KeyType": "CUSTOMER_MANAGED_KEY", "KmsKeyArn": silent.clone() }),
            Expected::Refused(not_authorized_message(&silent)),
        ),
        (
            "a symmetric key whose policy denies this service the read",
            json!({ "KeyType": "CUSTOMER_MANAGED_KEY", "KmsKeyArn": denied.clone() }),
            Expected::Refused(not_authorized_message(&denied)),
        ),
        (
            "a symmetric key of another Region",
            json!({ "KeyType": "CUSTOMER_MANAGED_KEY", "KmsKeyArn": elsewhere.clone() }),
            Expected::Refused(absent_message(&elsewhere)),
        ),
        (
            "a key ARN no key was ever minted for",
            json!({ "KeyType": "CUSTOMER_MANAGED_KEY", "KmsKeyArn": unminted.clone() }),
            Expected::Refused(absent_message(&unminted)),
        ),
        (
            "the alias ARN of an admitted key",
            json!({ "KeyType": "CUSTOMER_MANAGED_KEY", "KmsKeyArn": alias.clone() }),
            Expected::Refused(alias_message(&alias)),
        ),
    ]);

    for (index, (case, configuration, expected)) in rows.iter().enumerate() {
        let pool_name = format!("encryption-key-row-{index}");
        let mut request = json!({ "PoolName": pool_name.clone() });
        if !configuration.is_null() {
            request["KeyConfiguration"] = configuration.clone();
        }
        let (status, payload) = cognito(&router, "CreateUserPool", &request).await;
        match expected {
            Expected::Served => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the pool to be created, got {status} with {payload}"
                );
                let user_pool_id = payload["UserPool"]["Id"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: a created pool carries an id, got {payload}"))
                    .to_string();
                let stored = described_key_configuration(&router, &user_pool_id).await;
                assert_eq!(
                    stored["KmsKeyArn"],
                    configuration["KmsKeyArn"],
                    "case {case:?}: expected the stored pool to report the key the request \
                     named, got {stored}"
                );
            }
            Expected::Refused(message) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected the write to be refused 400, got {status} with \
                     {payload}"
                );
                let code = error_code(&payload);
                assert_eq!(
                    code, INVALID_PARAMETER,
                    "case {case:?}: expected {INVALID_PARAMETER}, got {code:?} with {payload}"
                );
                let actual = error_message(&payload);
                assert_eq!(
                    &actual, message,
                    "case {case:?}: expected {message:?}, got {actual:?}"
                );
                let stored = pool_exists(&router, &pool_name).await;
                assert!(
                    !stored,
                    "case {case:?}: a refused create must store no pool, yet {pool_name:?} exists"
                );
            }
        }
    }
}

/// RULE: the same question, asked by the other operation that writes a pool's key
/// configuration — an `UpdateUserPool` naming a key the rule refuses is refused
/// with the same sentence and leaves the pool's stored configuration untouched,
/// while one naming an admitted key is served and the pool reports it.
#[tokio::test]
async fn update_user_pool_judges_the_key_it_would_leave_the_pool_with() {
    let router = router();
    let first = symmetric_key(&router, vec![account_statement(), cognito_statement(None)]).await;
    let second = symmetric_key(&router, vec![account_statement(), cognito_statement(None)]).await;
    let withheld = created_key(&router, REGION, &json!({ "KeySpec": SYMMETRIC_DEFAULT })).await;
    let created = ok(
        &router,
        "CreateUserPool",
        &json!({
            "PoolName": "encryption-key-update",
            "KeyConfiguration": { "KeyType": "CUSTOMER_MANAGED_KEY", "KmsKeyArn": first.clone() },
        }),
    )
    .await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("a created pool carries an id, got {created}"))
        .to_string();

    let case = "an update naming a key whose policy withholds the read";
    let (status, payload) = cognito(
        &router,
        "UpdateUserPool",
        &json!({
            "UserPoolId": user_pool_id.clone(),
            "KeyConfiguration": {
                "KeyType": "CUSTOMER_MANAGED_KEY",
                "KmsKeyArn": withheld.clone(),
            },
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the update to be refused 400, got {status} with {payload}"
    );
    let actual = error_message(&payload);
    let expected = not_authorized_message(&withheld);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected {expected:?}, got {actual:?}"
    );
    let stored = described_key_configuration(&router, &user_pool_id).await;
    assert_eq!(
        stored["KmsKeyArn"],
        json!(first.clone()),
        "case {case:?}: a refused update must leave the stored key configuration alone, got \
         {stored}"
    );

    let case = "an update naming an admitted key";
    ok(
        &router,
        "UpdateUserPool",
        &json!({
            "UserPoolId": user_pool_id.clone(),
            "KeyConfiguration": { "KeyType": "CUSTOMER_MANAGED_KEY", "KmsKeyArn": second.clone() },
        }),
    )
    .await;
    let stored = described_key_configuration(&router, &user_pool_id).await;
    assert_eq!(
        stored["KmsKeyArn"],
        json!(second),
        "case {case:?}: expected the pool to report the key the update named, got {stored}"
    );
}
