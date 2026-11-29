// SPDX-License-Identifier: CC0-1.0

//! The Data Catalog's encryption-at-rest setting when the write that turns it on names no
//! key of its own.
//!
//! The rule under test: a `CatalogEncryptionMode` that encrypts the catalog's objects under
//! a KMS key is asking to have them encrypted under SOME key, so a write that selects such a
//! mode and supplies no `SseAwsKmsKeyId` is served by the account's AWS MANAGED key for this
//! service — the key the predefined `alias/aws/glue` alias names — and the stored record then
//! names that key, so a read of the settings reports WHICH key protects the catalog rather
//! than no key at all, and catalog objects written afterwards are readable. A write that
//! names a key keeps the one it named, and a mode that encrypts under no key fills in
//! nothing.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: which
//! published `CatalogEncryptionMode` the write selects, whether it names a key, what form it
//! names it in, and whether a service role comes with it.
//!
//! Glue and KMS are mounted on ONE engine, the way `core/router/src/lib.rs` mounts them, so
//! the key the catalog resolves is a key KMS really holds: the alias the setting names is
//! read back through KMS's own `DescribeKey`, never written out here.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{ok, REGION};

/// The predefined alias that names the account's AWS managed key for this service.
///
/// Source: the `alias/aws/<service-name>` form the KMS model documents for a predefined
/// Amazon Web Services alias (`smithy_query(query="doc",shape="DescribeKeyRequest",
/// member="KeyId")` on that service's model), with this service's own name.
const MANAGED_GLUE_KEY_ALIAS: &str = "alias/aws/glue";

/// The published values of the modelled `CatalogEncryptionMode` enum.
///
/// Source: `smithy_query(query="shape", shape="CatalogEncryptionMode")` on this crate's
/// model, whose `values` are exactly these three. The two that encrypt under a key are the
/// subject of this suite; `DISABLED` is the one that names no key.
const PUBLISHED_ENCRYPTION_MODES: [&str; 3] = ["DISABLED", "SSE-KMS", "SSE-KMS-WITH-SERVICE-ROLE"];

/// An IAM role ARN matching the modelled `IAMRoleArn` pattern, which is what
/// `EncryptionAtRest$CatalogEncryptionServiceRole` targets.
const SERVICE_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/GlueCatalogEncryption";

/// An emulator with Glue AND KMS mounted on one shared engine, with request authentication
/// off (these tests send no real signature).
fn emulator_with_kms() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_glue_awsglue::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
        engine,
    ));
    router
}

/// One KMS call that must succeed, through the mounted KMS.
async fn kms_ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential=AKIDGLUETEST/20260101/{REGION}/kms/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=0000000000000000000000000000000000000000000\
         000000000000000000000"
    );
    let request = smithy_server_runtime::http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("TrentService.{operation}"))
        .header("authorization", authorization)
        .body(bytes::Bytes::from(body.to_string()))
        .expect("build the KMS request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "KMS {operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// The `(KeyId, Arn)` KMS reports for the account's AWS managed key for this service, read
/// through KMS's own `DescribeKey` rather than written out here.
async fn managed_glue_key(router: &MultiServiceRouter) -> (String, String) {
    let described = kms_ok(
        router,
        "DescribeKey",
        &json!({ "KeyId": MANAGED_GLUE_KEY_ALIAS }),
    )
    .await;
    let metadata = &described["KeyMetadata"];
    (
        metadata["KeyId"]
            .as_str()
            .expect("DescribeKey reports a KeyId")
            .to_string(),
        metadata["Arn"]
            .as_str()
            .expect("DescribeKey reports the key ARN")
            .to_string(),
    )
}

/// Write `at_rest` as the catalog's `EncryptionAtRest`, asserting the modelled empty answer.
async fn put_at_rest(router: &MultiServiceRouter, case: &str, at_rest: &Value) {
    let answer = ok(
        router,
        "PutDataCatalogEncryptionSettings",
        &json!({ "DataCatalogEncryptionSettings": { "EncryptionAtRest": at_rest } }),
    )
    .await;
    assert!(
        answer.is_null() || answer == json!({}),
        "case {case}: the write reports no members, got {answer}"
    );
}

/// The `EncryptionAtRest` a read of the catalog's settings reports.
async fn read_at_rest(router: &MultiServiceRouter) -> Value {
    ok(router, "GetDataCatalogEncryptionSettings", &json!({})).await
        ["DataCatalogEncryptionSettings"]["EncryptionAtRest"]
        .clone()
}

/// A keyed mode selected with NO key of the caller's reads back naming the account's AWS
/// managed key for this service, and the catalog objects written afterwards are readable.
///
/// The rows differ along which keyed mode the write selects and whether a service role comes
/// with it — the two axes the mode has — and each row reads the key reference back through
/// KMS, so what is asserted is that the setting names the key KMS holds behind the service's
/// predefined alias.
#[tokio::test]
async fn a_keyed_mode_with_no_key_resolves_to_the_service_managed_key() {
    // (case, the EncryptionAtRest the write carries)
    let cases: Vec<(&str, Value)> = vec![
        (
            // The recorded shape: encryption enforced with no key named.
            "SSE-KMS with no key",
            json!({ "CatalogEncryptionMode": "SSE-KMS" }),
        ),
        (
            "SSE-KMS with a service role and no key",
            json!({
                "CatalogEncryptionMode": "SSE-KMS-WITH-SERVICE-ROLE",
                "CatalogEncryptionServiceRole": SERVICE_ROLE_ARN
            }),
        ),
        (
            "SSE-KMS-WITH-SERVICE-ROLE with neither key nor role",
            json!({ "CatalogEncryptionMode": "SSE-KMS-WITH-SERVICE-ROLE" }),
        ),
    ];

    for (case, at_rest) in &cases {
        let router = emulator_with_kms();
        put_at_rest(&router, case, at_rest).await;

        let reported = read_at_rest(&router).await;
        let (managed_key_id, managed_key_arn) = managed_glue_key(&router).await;
        let named = reported["SseAwsKmsKeyId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case}: the read must name the key the catalog is encrypted under, got {reported}")
            })
            .to_string();
        assert!(
            [
                MANAGED_GLUE_KEY_ALIAS.to_string(),
                managed_key_id.clone(),
                managed_key_arn.clone()
            ]
            .contains(&named),
            "case {case}: expected the setting to name the service's managed key \
             ({MANAGED_GLUE_KEY_ALIAS}, {managed_key_id} or {managed_key_arn}), got {named:?}"
        );
        // The mode the write selected settled too, and the role it named with it.
        assert_eq!(
            reported["CatalogEncryptionMode"],
            at_rest["CatalogEncryptionMode"],
            "case {case}: the selected mode must read back, got {reported}"
        );
        assert_eq!(
            reported["CatalogEncryptionServiceRole"],
            at_rest["CatalogEncryptionServiceRole"],
            "case {case}: the service role must read back as sent, got {reported}"
        );

        // Stored, not computed per call: a second read answers the same record.
        let again = read_at_rest(&router).await;
        assert_eq!(
            again, reported,
            "case {case}: two reads of one catalog must agree; got {reported} then {again}"
        );

        // And the catalog still takes writes under that key: a database and a table created
        // after the setting is in force are readable.
        ok(
            &router,
            "CreateDatabase",
            &json!({ "DatabaseInput": { "Name": "managed_key_db" } }),
        )
        .await;
        ok(
            &router,
            "CreateTable",
            &json!({
                "DatabaseName": "managed_key_db",
                "TableInput": { "Name": "managed_key_tbl" }
            }),
        )
        .await;
        let table = ok(
            &router,
            "GetTable",
            &json!({ "DatabaseName": "managed_key_db", "Name": "managed_key_tbl" }),
        )
        .await;
        assert_eq!(
            table["Table"]["Name"].as_str(),
            Some("managed_key_tbl"),
            "case {case}: a table written under the managed key must read back, got {table}"
        );
    }
}

/// A write that NAMES a key keeps the one it named, in the form it named it in, and a mode
/// that encrypts under no key fills in nothing: the managed key is the answer to "no key
/// supplied for a keyed mode" and to nothing else.
///
/// The rows differ along the mode selected and the form the key is named by — a key id, a
/// key ARN and a customer alias — plus the mode that names no key at all, written with and
/// without a key beside it.
#[tokio::test]
async fn a_named_key_is_kept_and_an_unkeyed_mode_fills_in_nothing() {
    let router = emulator_with_kms();
    let created = kms_ok(
        &router,
        "CreateKey",
        &json!({ "Description": "the customer managed key the catalog names" }),
    )
    .await;
    let key_id = created["KeyMetadata"]["KeyId"]
        .as_str()
        .expect("CreateKey reports a KeyId")
        .to_string();
    let key_arn = created["KeyMetadata"]["Arn"]
        .as_str()
        .expect("CreateKey reports the key ARN")
        .to_string();
    kms_ok(
        &router,
        "CreateAlias",
        &json!({ "AliasName": "alias/catalog-key", "TargetKeyId": &key_id }),
    )
    .await;

    // (case, the EncryptionAtRest the write carries, the SseAwsKmsKeyId the read must report)
    let cases: Vec<(&str, Value, Option<String>)> = vec![
        (
            "SSE-KMS naming the key by id",
            json!({ "CatalogEncryptionMode": "SSE-KMS", "SseAwsKmsKeyId": &key_id }),
            Some(key_id.clone()),
        ),
        (
            "SSE-KMS naming the key by ARN",
            json!({ "CatalogEncryptionMode": "SSE-KMS", "SseAwsKmsKeyId": &key_arn }),
            Some(key_arn.clone()),
        ),
        (
            "SSE-KMS naming the key by a customer alias",
            json!({ "CatalogEncryptionMode": "SSE-KMS", "SseAwsKmsKeyId": "alias/catalog-key" }),
            Some("alias/catalog-key".to_string()),
        ),
        (
            "a service-role mode naming the key by ARN",
            json!({
                "CatalogEncryptionMode": "SSE-KMS-WITH-SERVICE-ROLE",
                "SseAwsKmsKeyId": &key_arn,
                "CatalogEncryptionServiceRole": SERVICE_ROLE_ARN
            }),
            Some(key_arn.clone()),
        ),
        (
            "encryption turned off, naming no key",
            json!({ "CatalogEncryptionMode": "DISABLED" }),
            None,
        ),
        (
            "encryption turned off, naming a key anyway",
            json!({ "CatalogEncryptionMode": "DISABLED", "SseAwsKmsKeyId": &key_id }),
            Some(key_id.clone()),
        ),
    ];

    for (case, at_rest, expected) in &cases {
        put_at_rest(&router, case, at_rest).await;
        let reported = read_at_rest(&router).await;
        match expected {
            Some(key) => assert_eq!(
                reported["SseAwsKmsKeyId"].as_str(),
                Some(key.as_str()),
                "case {case}: the key the write named must read back as named, got {reported}"
            ),
            None => assert!(
                reported.get("SseAwsKmsKeyId").is_none(),
                "case {case}: a mode that encrypts under no key must name none, got {reported}"
            ),
        }
    }

    // Every published mode is covered by the two suites together: the keyed ones by the
    // suite above and the rows here, and the unkeyed one by the rows above.
    for mode in PUBLISHED_ENCRYPTION_MODES {
        put_at_rest(
            &router,
            mode,
            &json!({ "CatalogEncryptionMode": mode }),
        )
        .await;
        let reported = read_at_rest(&router).await;
        assert_eq!(
            reported["CatalogEncryptionMode"].as_str(),
            Some(mode),
            "case {mode}: the selected mode must read back, got {reported}"
        );
        let keyed = mode != "DISABLED";
        assert_eq!(
            reported.get("SseAwsKmsKeyId").is_some(),
            keyed,
            "case {mode}: a mode that encrypts under a key must name one and a mode that \
             does not must name none, got {reported}"
        );
    }
}
