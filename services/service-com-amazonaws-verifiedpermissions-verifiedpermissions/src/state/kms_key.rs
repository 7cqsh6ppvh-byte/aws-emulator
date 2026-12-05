// SPDX-License-Identifier: CC0-1.0

//! Which KMS key a policy store is encrypted under: the mapping of the key
//! identifier a create names to the full ARN of the key it names.
//!
//! `KmsEncryptionSettings$key` is "the customer-managed KMS key Amazon Resource
//! Name (ARN), alias or ID to be used for encryption processes", and the member's
//! own documentation states what the service DOES with it: "Users can provide the
//! full KMS key ARN, a KMS key alias, or a KMS key ID, but it will be mapped to
//! the full KMS key ARN after policy store creation, and referenced when
//! encrypting child resources"
//! (`smithy_query(query="doc", shape="KmsEncryptionSettings", member="key")`). So a
//! store holds the KEY, not the spelling the request happened to name it by, and
//! `GetPolicyStore` reports that one key identity however the create spelled it.
//!
//! An alias is a NAME for a key rather than the key, and only the service that owns
//! KMS keys can say which key it stands for, so the identifier is resolved against
//! that service's own state on the same shared engine ([`mapped_kms_key_arn`]) —
//! exactly as a user-pool reference is resolved against the service that owns user
//! pools ([`super::resolve_user_pool_arn`]). The ARN of the key found is what is
//! persisted.
//!
//! An identifier KMS resolves no key for is held in the fullest form it names BY
//! ITSELF ([`key_identity_named_by`]): of the four spellings a key identifier takes,
//! only the bare key id leaves the key's account and Region unsaid, so a key id
//! becomes that key's ARN while a value that already names a key or an alias in full
//! is kept as the caller set it. The key is then the caller's own, in an account or a
//! key store this emulator does not keep: nothing here invents another identity for
//! it, and a create AWS serves is not refused for want of it — this operation models
//! no error for a key that cannot be resolved.
//!
//! Only the WRITE maps: the create records the key it mapped the identifier to, and
//! every read projects that record, so what a later caller sees does not move when a
//! key is deleted or an alias is pointed somewhere else.

/// The full KMS key ARN the identifier `key` maps to for a policy store being
/// created in `request_region`.
///
/// `key` is a `KmsEncryptionSettings$key` value, in any of the spellings a KMS key
/// identifier takes: a key id, a key ARN, an alias name or an alias ARN. Which key
/// it names is the key service's own answer, read from that service's state on the
/// shared engine; an identifier that names no key there keeps the fullest form it
/// names by itself ([`key_identity_named_by`]).
///
/// An identifier that carries a Region of its own is resolved at THAT Region's
/// endpoint, because that is the endpoint holding the key it names; one that carries
/// none is resolved in the Region the request was signed for.
///
/// A READ of the key service: it asks which key an identifier names and writes
/// nothing there.
///
/// LOCKING: this takes the key service's state lock and no other, and nothing in
/// that service reads this service's state, so the two can never be taken in
/// opposite orders. The create asks BEFORE it takes this service's own guard, so no
/// two locks are held at once at all.
pub fn mapped_kms_key_arn<Eng: Send + Sync + 'static>(
    engine: &Eng,
    request_region: &str,
    key: &str,
) -> String {
    use ::service_com_amazonaws_kms_trentservice::state as kms_store;

    // No key service in this process (an engine that is not the shared in-memory
    // one): nothing can resolve the identifier, so it keeps the fullest form it
    // names by itself.
    let Some(keys) = kms_store::service_state(engine) else {
        return key_identity_named_by(key, request_region);
    };
    let region = ::service_common::arn::region_of(key, KMS_ARN_VENDOR).unwrap_or(request_region);
    let resolved = match keys.lock().resolve(region, key) {
        kms_store::KeyRef::Found(found) => Some(found.arn.clone()),
        _ => None,
    };
    resolved.unwrap_or_else(|| key_identity_named_by(key, request_region))
}

/// The `kms` vendor field of a KMS key or alias ARN, which is what says the Region in
/// such an ARN is the Region holding the key.
const KMS_ARN_VENDOR: &str = "kms";

/// The fullest form the identifier `key` names BY ITSELF, for an identifier the key
/// service resolves no key for.
///
/// Of the spellings a key identifier takes, only the bare key id leaves the key's
/// account and Region unsaid, so a key id becomes the ARN of that key in this
/// account and `region` — the identifier the key service reports a key by — while an
/// identifier that already names a key or an alias in full is kept as the caller set
/// it, since the key an alias stands for is the alias's own and is not derivable from
/// its name.
///
/// Which values are key ids is the tree's one statement of that form
/// ([`::service_common::kms_key::names_a_key_id`]), so this service reads a key id
/// exactly as the service that mints one does.
pub fn key_identity_named_by(key: &str, region: &str) -> String {
    if ::service_common::kms_key::names_a_key_id(key) {
        return ::engine::emulator_arn(KMS_ARN_VENDOR, region, &format!("key/{key}"));
    }
    key.to_string()
}
