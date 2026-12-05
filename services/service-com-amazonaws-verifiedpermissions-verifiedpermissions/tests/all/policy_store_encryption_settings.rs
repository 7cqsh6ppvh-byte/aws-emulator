// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for `CreatePolicyStoreInput$encryptionSettings`: the request
//! member that selects which key a policy store and its child resources are
//! encrypted with.
//!
//! The rule under test: the encryption a create configures is the encryption the
//! store HOLDS — the request's union arm, with the key and the context it names,
//! is persisted and reported by a later read; the service's own default (an AWS
//! owned key) stands in only for a request that named no arm. The KEY inside that
//! arm is the key the identifier NAMES rather than the spelling it arrived in: the
//! member documents that a full key ARN, an alias or a key id "will be mapped to
//! the full KMS key ARN after policy store creation", which is the subject of
//! [`every_key_form_a_create_names_is_mapped_to_the_key_it_names`] below. An
//! identifier the key service resolves no key for keeps the fullest form it names
//! by itself, since there is no key whose identity could be reported instead.
//!
//! Every assertion goes over the wire through the same `MultiServiceRouter` the
//! emulator binary serves, over ONE shared engine, reusing the harness in
//! [`crate::harness`] — so a value is only visible to the later read if it really
//! reached state.

use serde_json::{json, Value};
use service_com_amazonaws_verifiedpermissions_verifiedpermissions as service;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, error_code, fault_message, kms, kms_in, ok, router, router_with_engine, SIGNING_REGION,
};

/// `KmsKey`'s `@pattern`, as the model writes it — anchors included
/// (`smithy_query(query="shape", shape="KmsKey")`).
const KMS_KEY_PATTERN: &str = r"^[a-zA-Z0-9:/_-]+$";

/// A customer-managed KMS key ARN in the one account this emulator presents.
fn key_arn(key_id: &str) -> String {
    key_arn_in(SIGNING_REGION, key_id)
}

/// The same, in `region`: a KMS key is a regional resource, so its ARN names the
/// Region holding it.
fn key_arn_in(region: &str, key_id: &str) -> String {
    ::engine::emulator_arn("kms", region, &format!("key/{key_id}"))
}

/// The ARN of the alias `alias_name` in `region`, which is one of the four
/// spellings a KMS key identifier takes.
fn alias_arn_in(region: &str, alias_name: &str) -> String {
    ::engine::emulator_arn("kms", region, alias_name)
}

/// A customer-managed KMS key of the account in `region`, created through the
/// service that OWNS keys and answered as `(key id, key ARN)` — the two values KMS
/// itself reports for it. `multi_region` picks which of the two shapes KMS mints a
/// key id in.
async fn given_key(router: &MultiServiceRouter, region: &str, multi_region: bool) -> (String, String) {
    let created = kms_in(
        router,
        region,
        "CreateKey",
        &json!({
            "Description": "a key a policy store is encrypted under",
            "MultiRegion": multi_region,
        }),
    )
    .await;
    let metadata = &created["KeyMetadata"];
    (
        metadata["KeyId"]
            .as_str()
            .unwrap_or_else(|| panic!("KMS CreateKey reports a key id: {created}"))
            .to_string(),
        metadata["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("KMS CreateKey reports a key ARN: {created}"))
            .to_string(),
    )
}

/// An alias of the account in `region` for `key_id`, answered as the alias name.
async fn given_alias(
    router: &MultiServiceRouter,
    region: &str,
    alias_name: &str,
    key_id: &str,
) -> String {
    kms_in(
        router,
        region,
        "CreateAlias",
        &json!({ "AliasName": alias_name, "TargetKeyId": key_id }),
    )
    .await;
    alias_name.to_string()
}

/// The `kmsEncryptionState.key` `GetPolicyStore` reports for `store_id`.
async fn reported_key(router: &MultiServiceRouter, store_id: &str) -> String {
    encryption_state(router, store_id).await["kmsEncryptionState"]["key"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Create a store encrypted with the key `key` names, and return its
/// `policyStoreId`.
async fn store_on_key(router: &MultiServiceRouter, key: &str) -> String {
    create(
        router,
        &create_request(Some(&json!({ "kmsEncryptionSettings": { "key": key } }))),
    )
    .await
}

/// Create a store from `request` and return its `policyStoreId`.
async fn create(router: &MultiServiceRouter, request: &Value) -> String {
    ok(router, "CreatePolicyStore", request).await["policyStoreId"]
        .as_str()
        .expect("policyStoreId is required on the CreatePolicyStore response")
        .to_string()
}

/// The `encryptionState` `GetPolicyStore` reports for `store_id`.
async fn encryption_state(router: &MultiServiceRouter, store_id: &str) -> Value {
    ok(router, "GetPolicyStore", &json!({ "policyStoreId": store_id })).await["encryptionState"]
        .clone()
}

/// A `CreatePolicyStore` request body carrying `settings` as its
/// `encryptionSettings`, or omitting the member entirely when there are none.
fn create_request(settings: Option<&Value>) -> Value {
    let mut request = json!({ "validationSettings": { "mode": "OFF" } });
    if let Some(settings) = settings {
        request["encryptionSettings"] = settings.clone();
    }
    request
}

/// RULE: a create's `encryptionSettings` arm is persisted and reported back by
/// `GetPolicyStore` as the matching `encryptionState` arm; a create that names no
/// arm gets the service's default, an AWS owned key.
///
/// The rows span both arms of the union, the three forms the model's `key` doc
/// names (ARN, alias, bare id), and the size of the encryption context (member
/// absent, explicitly empty, one entry, several). The keys here name nothing the key
/// service holds, so each one keeps the fullest form it names by itself — which key
/// each of the four spellings is MAPPED to is the subject of
/// [`every_key_form_a_create_names_is_mapped_to_the_key_it_names`].
#[tokio::test]
async fn create_policy_store_persists_the_encryption_settings_it_was_given() {
    // The key forms come from `KmsEncryptionSettings$key`: "The customer-managed
    // KMS key Amazon Resource Name (ARN), alias or ID to be used for encryption
    // processes. Users can provide the full KMS key ARN, a KMS key alias, or a KMS
    // key ID, but it will be mapped to the full KMS key ARN after policy store
    // creation" (`smithy_query(query="doc", shape="KmsEncryptionSettings",
    // member="key")`).
    let key_id = "1234abcd-12ab-34cd-56ef-1234567890ab";
    let arn = key_arn(key_id);
    let second_key_id = "0fedcba9-8765-4321-0fed-cba987654321";
    let second_arn = key_arn("abcdef01-2345-6789-abcd-ef0123456789");

    // (case, the request's `encryptionSettings`, the `encryptionState` expected)
    let cases: Vec<(&str, Option<Value>, Value)> = vec![
        ("no encryptionSettings member", None, json!({ "default": {} })),
        (
            "the default arm, explicitly",
            Some(json!({ "default": {} })),
            json!({ "default": {} }),
        ),
        (
            "a key ARN and one context entry",
            Some(json!({ "kmsEncryptionSettings": {
                "key": arn,
                "encryptionContext": { "team": "photos" },
            }})),
            json!({ "kmsEncryptionState": {
                "key": arn,
                "encryptionContext": { "team": "photos" },
            }}),
        ),
        (
            // No context member at all: the store is configured with an EMPTY
            // context, which the read reports as the empty map that
            // `KmsEncryptionState$encryptionContext`, being `@required`, must
            // carry. The key id names the key's account and Region nowhere, so the
            // key it is mapped to is that key's ARN here.
            "a bare key id and no context member",
            Some(json!({ "kmsEncryptionSettings": {
                "key": key_id,
            }})),
            json!({ "kmsEncryptionState": {
                "key": key_arn(key_id),
                "encryptionContext": {},
            }}),
        ),
        (
            "a bare key id and an explicitly empty context",
            Some(json!({ "kmsEncryptionSettings": {
                "key": second_key_id,
                "encryptionContext": {},
            }})),
            json!({ "kmsEncryptionState": {
                "key": key_arn(second_key_id),
                "encryptionContext": {},
            }}),
        ),
        (
            // An alias the key service holds no key for: the key an alias stands
            // for is the alias's own, so there is nothing to map this to and the
            // store keeps the value as configured.
            "an alias and several context entries",
            Some(json!({ "kmsEncryptionSettings": {
                "key": "alias/photo-app",
                "encryptionContext": { "team": "photos", "tier": "gold", "zone": "a" },
            }})),
            json!({ "kmsEncryptionState": {
                "key": "alias/photo-app",
                "encryptionContext": { "team": "photos", "tier": "gold", "zone": "a" },
            }}),
        ),
        (
            // A second ARN, so the reported key follows the request rather than
            // the first key any store was created with.
            "another key ARN",
            Some(json!({ "kmsEncryptionSettings": { "key": second_arn }})),
            json!({ "kmsEncryptionState": {
                "key": second_arn,
                "encryptionContext": {},
            }}),
        ),
    ];

    let router = router();
    for (case, settings, expected) in &cases {
        let store_id = create(&router, &create_request(settings.as_ref())).await;

        let created = encryption_state(&router, &store_id).await;
        assert_eq!(
            created, *expected,
            "case {case:?}: expected encryptionState {expected}, got {created}"
        );

        // The configuration no later request changes stays where it is: an
        // update of the store's mutable settings reports the same arm.
        ok(
            &router,
            "UpdatePolicyStore",
            &json!({ "policyStoreId": store_id, "validationSettings": { "mode": "OFF" },
                     "description": "updated" }),
        )
        .await;
        let after_update = encryption_state(&router, &store_id).await;
        assert_eq!(
            after_update, *expected,
            "case {case:?}: an update must not change encryptionState, got {after_update}"
        );
    }

    // Two stores created in the same service hold their OWN configuration: the
    // read is per record, not a service-wide setting.
    let with_key = create(
        &router,
        &create_request(Some(&json!({ "kmsEncryptionSettings": { "key": arn }}))),
    )
    .await;
    let without_key = create(&router, &create_request(None)).await;
    let first = encryption_state(&router, &with_key).await;
    let second = encryption_state(&router, &without_key).await;
    assert_ne!(
        first, second,
        "two stores configured differently must report different encryptionState, got {first} and {second}"
    );
}

/// RULE: an `encryptionSettings` value the model refuses is refused at the
/// boundary with a 400 `ValidationException`, before any store is created.
///
/// The rows span the constraint classes reachable inside the arm: the `@pattern`
/// on `key` (broken by a disallowed character, and by the empty string the `+`
/// quantifier excludes) and the absence of that `@required` member.
#[tokio::test]
async fn an_encryption_settings_value_the_model_refuses_creates_no_store() {
    // (case, the request's `encryptionSettings`, a fragment the message states)
    let cases: Vec<(&str, Value, String)> = vec![
        (
            "a key breaking the pattern",
            json!({ "kmsEncryptionSettings": { "key": "not a key!" } }),
            format!(
                "Value at '/encryptionSettings/kmsEncryptionSettings/key' failed to satisfy \
                 constraint: Member must satisfy regular expression pattern: {KMS_KEY_PATTERN}"
            ),
        ),
        (
            "an empty key",
            json!({ "kmsEncryptionSettings": { "key": "" } }),
            format!(
                "Value at '/encryptionSettings/kmsEncryptionSettings/key' failed to satisfy \
                 constraint: Member must satisfy regular expression pattern: {KMS_KEY_PATTERN}"
            ),
        ),
        (
            "the required key absent",
            json!({ "kmsEncryptionSettings": { "encryptionContext": { "team": "photos" } } }),
            "Value at '/encryptionSettings/kmsEncryptionSettings/key' failed to satisfy \
             constraint: Member must not be null"
                .to_string(),
        ),
    ];

    // The store count comes from state rather than from a list response: the
    // point of the assertion is that the refused create left NOTHING behind, so
    // it is read where a store would have been written.
    let (router, engine) = router_with_engine();
    let stored_count = || {
        let state =
            engine.state::<service::ComAmazonawsVerifiedpermissionsVerifiedpermissionsState>();
        let state = state.lock();
        state.policy_stores.len()
    };
    let before = stored_count();

    for (case, settings, fragment) in &cases {
        let (status, body) = call(
            &router,
            "CreatePolicyStore",
            &create_request(Some(settings)),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected a 400 refusal, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {body}"
        );
        let message = fault_message(&body);
        assert!(
            message.contains(fragment.as_str()),
            "case {case:?}: expected a message stating {fragment:?}, got {message:?}"
        );
    }

    let after = stored_count();
    assert_eq!(
        after, before,
        "a refused create must not create a store: the store count moved from {before} to {after}"
    );
}

/// RULE: `encryptionSettings` is one of the parameters an `@idempotencyToken`
/// replay must repeat — the same token with the same settings answers with the
/// store the first call created, and the same token with different settings is a
/// 409 `ConflictException`.
///
/// The rows span the ways two settings differ: a different arm, a different key,
/// a different context value, an added context entry, and a dropped context.
#[tokio::test]
async fn a_replay_that_changes_the_encryption_settings_conflicts() {
    let arn = key_arn("1234abcd-12ab-34cd-56ef-1234567890ab");
    let kms = |key: &str, context: Value| {
        json!({ "kmsEncryptionSettings": { "key": key, "encryptionContext": context } })
    };

    // (case, the first call's settings, the replay's settings, whether the two
    //  are the same request)
    let cases: Vec<(&str, Option<Value>, Option<Value>, bool)> = vec![
        (
            "the same key and context",
            Some(kms(&arn, json!({ "team": "photos" }))),
            Some(kms(&arn, json!({ "team": "photos" }))),
            true,
        ),
        (
            "both absent",
            None,
            None,
            true,
        ),
        (
            "absent, then the default arm",
            None,
            Some(json!({ "default": {} })),
            false,
        ),
        (
            "the default arm, then a key",
            Some(json!({ "default": {} })),
            Some(kms(&arn, json!({}))),
            false,
        ),
        (
            "a different key",
            Some(kms(&arn, json!({}))),
            Some(kms(&key_arn("ffffffff-0000-1111-2222-333344445555"), json!({}))),
            false,
        ),
        (
            "a different context value",
            Some(kms(&arn, json!({ "team": "photos" }))),
            Some(kms(&arn, json!({ "team": "videos" }))),
            false,
        ),
        (
            "an added context entry",
            Some(kms(&arn, json!({ "team": "photos" }))),
            Some(kms(&arn, json!({ "team": "photos", "tier": "gold" }))),
            false,
        ),
        (
            "a dropped context",
            Some(kms(&arn, json!({ "team": "photos" }))),
            Some(kms(&arn, json!({}))),
            false,
        ),
    ];

    let router = router();
    for (index, (case, first, replay, same_request)) in cases.iter().enumerate() {
        let token = format!("token-{index}");
        let mut first_request = create_request(first.as_ref());
        first_request["clientToken"] = json!(token);
        let store_id = create(&router, &first_request).await;

        let mut replay_request = create_request(replay.as_ref());
        replay_request["clientToken"] = json!(token);
        let (status, body) = call(&router, "CreatePolicyStore", &replay_request).await;

        if *same_request {
            assert_eq!(
                status, 200,
                "case {case:?}: a replay of the same request must succeed, got {status} {body}"
            );
            assert_eq!(
                body["policyStoreId"].as_str().unwrap_or_default(),
                store_id,
                "case {case:?}: a replay must answer with the first store, got {body}"
            );
        } else {
            assert_eq!(
                status, 409,
                "case {case:?}: a replay with different settings must conflict, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                "ConflictException",
                "case {case:?}: expected a ConflictException, got {body}"
            );
        }
    }
}

/// RULE: `KmsEncryptionSettings$key` names a key in any of the spellings a KMS key
/// identifier takes, and the store holds the KEY it names: "users can provide the
/// full KMS key ARN, a KMS key alias, or a KMS key ID, but it will be mapped to the
/// full KMS key ARN after policy store creation"
/// (`smithy_query(query="doc", shape="KmsEncryptionSettings", member="key")`), so a
/// read reports that key's own ARN whichever spelling created the store. An
/// identifier the key service resolves no key for keeps the fullest form it names by
/// itself: a bare key id names its account and Region nowhere, so it becomes that
/// key's ARN, while an alias stands for a key only the key service can name.
///
/// The rows span what the rule generalises over: every spelling of an identifier
/// (key id, key ARN, alias name, alias ARN), both shapes KMS mints a key id in
/// (single- and multi-Region), the Region the identifier is resolved in (the
/// request's own, and the one an ARN carries), and keys the key service does and does
/// not hold.
#[tokio::test]
async fn every_key_form_a_create_names_is_mapped_to_the_key_it_names() {
    let router = router();

    // The keys and aliases are the key service's own: each one is created through
    // KMS over the same router, so the ARN expected below is the ARN KMS reports for
    // the key rather than a value this suite shaped.
    let (key_id, key) = given_key(&router, SIGNING_REGION, false).await;
    let alias = given_alias(&router, SIGNING_REGION, "alias/photo-app-store", &key_id).await;
    let (multi_region_key_id, multi_region_key) = given_key(&router, SIGNING_REGION, true).await;
    let multi_region_alias =
        given_alias(&router, SIGNING_REGION, "alias/photo-app-multi", &multi_region_key_id).await;
    // Another Region's key, named by an ARN: an identifier carrying a Region of its
    // own names the endpoint holding the key, which is not the one the request was
    // signed for.
    const OTHER_REGION: &str = "us-west-2";
    let (other_region_key_id, other_region_key) = given_key(&router, OTHER_REGION, false).await;
    let other_region_alias =
        given_alias(&router, OTHER_REGION, "alias/photo-app-west", &other_region_key_id).await;
    // A key id and an alias KMS holds nothing for: the key is the caller's own, in an
    // account or a key store this emulator does not keep.
    let unheld_key_id = "7c1f0b6e-4d2a-4f88-9c3b-5e6a7b8c9d01";
    let unheld_alias = "alias/photo-app-elsewhere";

    // (case, the `key` the create names, the key the store must report)
    let cases: Vec<(&str, String, String)> = vec![
        ("a bare key id", key_id.clone(), key.clone()),
        ("the key's own ARN", key.clone(), key.clone()),
        ("an alias name", alias.clone(), key.clone()),
        (
            "an alias ARN",
            alias_arn_in(SIGNING_REGION, &alias),
            key.clone(),
        ),
        (
            "the multi-Region shape of a key id",
            multi_region_key_id.clone(),
            multi_region_key.clone(),
        ),
        (
            "an alias of a multi-Region key",
            multi_region_alias.clone(),
            multi_region_key.clone(),
        ),
        (
            "the ARN of a key in another Region",
            other_region_key.clone(),
            other_region_key.clone(),
        ),
        (
            "an alias ARN in another Region",
            alias_arn_in(OTHER_REGION, &other_region_alias),
            other_region_key.clone(),
        ),
        (
            "a key id KMS holds no key for",
            unheld_key_id.to_string(),
            key_arn(unheld_key_id),
        ),
        (
            "an alias KMS holds no key for",
            unheld_alias.to_string(),
            unheld_alias.to_string(),
        ),
    ];

    for (case, named, expected) in &cases {
        let store_id = store_on_key(&router, named).await;
        let reported = reported_key(&router, &store_id).await;
        assert_eq!(
            &reported, expected,
            "case {case:?}: a store created with key {named:?} must report the key it names, got \
             {reported:?}"
        );

        // Reading it again reports the same key: the mapping was persisted by the
        // create, not computed afresh per read.
        let read_again = reported_key(&router, &store_id).await;
        assert_eq!(
            &read_again, expected,
            "case {case:?}: a second read must report the same key, got {read_again:?}"
        );
    }

    // One key, four spellings: the stores created by each of them report ONE key, and
    // a store on another key reports that other one.
    let same: Vec<String> = vec![
        key_id.clone(),
        key.clone(),
        alias.clone(),
        alias_arn_in(SIGNING_REGION, &alias),
    ];
    for named in &same {
        let store_id = store_on_key(&router, named).await;
        let reported = reported_key(&router, &store_id).await;
        assert_eq!(
            reported, key,
            "a store created with key {named:?} must report the one key {key:?}, got {reported:?}"
        );
    }
    let other_store = store_on_key(&router, &multi_region_key_id).await;
    let other_reported = reported_key(&router, &other_store).await;
    assert_ne!(
        other_reported, key,
        "a store on another key must report that other key, got {other_reported:?}"
    );
}

/// RULE: the identifier is mapped to the key it names AT CREATION — "after policy
/// store creation" the store holds that key — so a later change to what the
/// identifier resolves to leaves the store reporting the key it was created with, and
/// a read never re-resolves.
#[tokio::test]
async fn the_key_a_store_holds_is_the_one_its_create_resolved() {
    let router = router();

    let (key_id, key) = given_key(&router, SIGNING_REGION, false).await;
    let (other_key_id, other_key) = given_key(&router, SIGNING_REGION, false).await;
    let alias = given_alias(&router, SIGNING_REGION, "alias/photo-app-moving", &key_id).await;

    let store_id = store_on_key(&router, &alias).await;
    let created = reported_key(&router, &store_id).await;
    assert_eq!(
        created, key,
        "a store created with alias {alias:?} must report the key it named, got {created:?}"
    );

    // The alias is pointed at another key through the service that OWNS aliases.
    kms(
        &router,
        "UpdateAlias",
        &json!({ "AliasName": alias, "TargetKeyId": other_key_id }),
    )
    .await;
    let after = reported_key(&router, &store_id).await;
    assert_eq!(
        after, key,
        "a store holds the key its create resolved, not whatever the alias names later; got \
         {after:?}"
    );
    assert_ne!(
        after, other_key,
        "repointing an alias must not move an existing store onto another key, got {after:?}"
    );

    // A store created NOW resolves the alias as it stands now, which is the other key.
    let later_store = store_on_key(&router, &alias).await;
    let later = reported_key(&router, &later_store).await;
    assert_eq!(
        later, other_key,
        "a store created after the alias moved must report the key it names now, got {later:?}"
    );
}
