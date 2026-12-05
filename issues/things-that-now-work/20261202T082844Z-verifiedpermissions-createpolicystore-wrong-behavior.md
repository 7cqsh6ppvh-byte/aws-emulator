Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 72fc328ae990affa33e348b2a63860b8dc00dcbf

# A customer-managed KMS key given as an alias or a bare key ID is persisted and reported verbatim, although the member documents it as mapped to the full KMS key ARN after creation

_Filed: 2026-12-02T08:28:44Z_
_Operation: CreatePolicyStore | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `72fc328ae990affa33e348b2a63860b8dc00dcbf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreatePolicyStoreInput$encryptionSettings.kmsEncryptionSettings.key` accepts three forms, and its own model documentation states what the service DOES with the two that are not already an ARN: it maps the value to the full KMS key ARN after the policy store is created, and that mapped ARN is what is referenced afterwards.

The handler does not do that mapping. It persists `kms.key` exactly as the request spelled it, and `GetPolicyStore` reports that stored string back as `encryptionState.kmsEncryptionState.key`. So a store created with `"key": "alias/photo-app"` or with a bare key id reports `alias/photo-app` / the bare id for the rest of its life, where the model says the member is mapped to the full KMS key ARN after policy store creation. A client that reads `encryptionState.kmsEncryptionState.key` to learn which key ARN the store's child resources are encrypted under gets the request's shorthand instead of the key identity the model promises, and two stores created with an alias and with the ARN that alias resolves to report two different keys for one key.

The crate's own suite pins the un-mapped forms, and the reason it states for doing so ("A key form the service never resolves is still the key the store was configured with, so the read reports exactly what was configured") is the reason the model sentence contradicts: the member is documented as NOT reported as configured. The suite's own comment quotes only the first half of that member's documentation and stops before the mapping clause. Resolving a key reference against the service that owns KMS keys is reachable from here — this emulator ships `services/service-com-amazonaws-kms-trentservice`, and this crate already resolves a cross-service reference of exactly this kind for an identity source's `userPoolArn` (`crate::state::resolve_user_pool_arn`).

## Evidence

The model sentence that states the behaviour — `smithy_query(query="doc", shape="KmsEncryptionSettings", member="key")`:

    "The customer-managed KMS key Amazon Resource Name (ARN), alias or ID to be used for
     encryption processes. Users can provide the full KMS key ARN, a KMS key alias, or a KMS
     key ID, but it will be mapped to the full KMS key ARN after policy store creation, and
     referenced when encrypting child resources."

What the handler persists — `services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/ops/create_policy_store.rs:273-283`:

            encryption: match input.encryption_settings.as_ref() {
                Some(EncryptionSettings::KmsEncryptionSettings(kms)) => {
                    crate::state::StoreEncryption::CustomerManagedKey {
                        key: kms.key.clone(),
                        encryption_context: kms
                            .encryption_context
                            .clone()
                            .unwrap_or_default()
                            .into_iter()
                            .collect(),
                    }
                }

Nothing between the request and state maps the value: `src/state.rs:441-449` stores it as a plain `String` with no mapping stated —

    /// `EncryptionState$kmsEncryptionState`: the store is encrypted with a
    /// customer-managed KMS key, under a user-defined encryption context.
    CustomerManagedKey {
        /// `KmsEncryptionState$key` — the key being used for encryption.
        key: String,

and `src/ops/get_policy_store.rs:133-142` reports that stored string straight back:

            encryption_state: Some(match &store.encryption {
                crate::state::StoreEncryption::AwsOwnedKey => EncryptionState::Default,
                crate::state::StoreEncryption::CustomerManagedKey {
                    key,
                    encryption_context,
                } => EncryptionState::KmsEncryptionState(KmsEncryptionState {
                    key: key.clone(),

Test coverage: `tests/all/policy_store_encryption_settings.rs` pins the un-mapped forms —

    (
        "a bare key id and no context member",
        Some(json!({ "kmsEncryptionSettings": {
            "key": "1234abcd-12ab-34cd-56ef-1234567890ab",
        }})),
        json!({ "kmsEncryptionState": {
            "key": "1234abcd-12ab-34cd-56ef-1234567890ab",
            "encryptionContext": {},
        }}),
    ),
    (
        "an alias and several context entries",
        Some(json!({ "kmsEncryptionSettings": {
            "key": "alias/photo-app",
            ...

(`tests/all/policy_store_encryption_settings.rs:99-129`), under the module's stated reason at `tests/all/policy_store_encryption_settings.rs:11-12`:

    //! A key form the service never resolves is still the key the store was configured with,
    //! so the read reports exactly what was configured.

and the suite's own quotation of the member stops one clause short of the mapping sentence — `tests/all/policy_store_encryption_settings.rs:69-71`:

    // The key forms come from `KmsEncryptionSettings$key`: "The customer-managed
    // KMS key Amazon Resource Name (ARN), alias or ID to be used for encryption
    // processes" (`smithy_query(query="shape", shape="KmsEncryptionSettings")`).

## Steps to Reproduce

1. CreatePolicyStore with {"validationSettings":{"mode":"OFF"},"encryptionSettings":{"kmsEncryptionSettings":{"key":"1234abcd-12ab-34cd-56ef-1234567890ab"}}} and note the policyStoreId.
2. GetPolicyStore with that policyStoreId and read encryptionState.kmsEncryptionState.key. Observe the bare key id "1234abcd-12ab-34cd-56ef-1234567890ab", where the member's own documentation says the value "will be mapped to the full KMS key ARN after policy store creation".
3. Repeat with "key":"alias/photo-app". Observe "alias/photo-app" reported back rather than the full key ARN the alias names.
4. Create a second store naming the full ARN of the same key and compare the two stores' encryptionState.kmsEncryptionState.key: two stores encrypted with one key report two different key values.
