// SPDX-License-Identifier: CC0-1.0

//! WHICH KMS keys a resource of this service may be configured with — the check every
//! writer of a `KmsKeyIdentifier` makes before the resource is stored as encrypted under
//! the key the request named.
//!
//! Every resource of this service that carries a customer managed key carries it for the
//! same reason: "the identifier of the KMS customer managed key for EventBridge to use, if
//! you choose to use a customer managed key to encrypt events on this event bus"
//! (`smithy_query(query="doc",shape="CreateEventBusRequest",member="KmsKeyIdentifier")`),
//! and the same sentence stands over an archive's and a connection's. EventBridge performs
//! that encryption by having a data key generated under the key
//! ([`super::bus_encryption`]), and only a symmetric encryption key can produce one — an
//! asymmetric key pair performs public-key cryptography and an HMAC key only authenticates
//! — so a key of any other kind is a key that can never wrap this service's data.
//!
//! That is why such a configuration is REFUSED rather than stored: the resource would
//! otherwise be reported as encrypted under a key that can encrypt nothing, and the error
//! the caller made would surface on each later publication, or never, instead of at the
//! call that asked for it.
//!
//! The identifier is resolved through KMS itself ([`kms_store::ComAmazonawsKmsTrentserviceState::resolve`]),
//! which takes every form the member admits — "the key Amazon Resource Name (ARN), KeyId,
//! key alias, or key alias ARN" (the same doc) — so an alias is judged by the key it points
//! at and pointing the alias at a symmetric key moves the verdict with nothing else changed.
//! The refusal names the KMS resource the identifier names in the one spelling that says
//! which account and Region it is in, which is the spelling every read of the resource
//! reports its key back under.
//!
//! The emulator refuses only what it can SHOW, so each of these is evidence of nothing and
//! lets the configuration through, as the key-policy checks of this service do: an engine
//! carrying no KMS store beside this service, and an identifier the KMS store holds no key
//! for — which may name a key of another account or Region.

use ::service_com_amazonaws_kms_trentservice::state as kms_store;

use super::*;

/// What a write refuses an identifier naming a key that cannot encrypt this service's data
/// with: the KMS RESOURCE the identifier names, and the one property of the key that fails
/// the rule.
///
/// The parameter clause carries the identifier rather than the member's name, which is how
/// this service words a refusal of a value it resolved somewhere else, and it carries it in
/// the one spelling that says which account and Region the resource is in — the same
/// completion to an ARN every read of a resource reports its key back under
/// ([`kms_key_identifier`]), so a bare key id and a bare alias are named the way the key or
/// alias they name is. The reason is stated of the key the identifier resolved to rather
/// than of the request.
pub fn not_symmetric_reason(identifier: &str) -> String {
    format!("Parameter {identifier} is not valid. Reason: Specified KMS Key is not symmetric.")
}

/// Why the key `identifier` names cannot encrypt a resource of this service — or `None`
/// when it can, and for every case the module docs record as evidence of nothing.
///
/// `identifier` is the value the REQUEST carried, in any of the four forms the member
/// admits; it is completed to the KMS resource it names ([`kms_key_identifier`]), which is
/// what the lookup resolves and what the refusal names.
///
/// Call it with NO store of this service locked: the KMS guard is taken here and released
/// before it answers.
pub fn non_symmetric_key_violation<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    identifier: &str,
) -> Option<String> {
    let Some(kms) = super::target_encryption::kms_state(engine) else {
        // Visible to an operator: a lookup nothing answered lets the configuration
        // through, so without this line it would be indistinguishable from a key KMS
        // said is a symmetric encryption key.
        ::tracing::warn!(
            "no KMS service is mounted beside EventBridge; a resource's customer managed key is \
             accepted"
        );
        return None;
    };
    let named = kms_key_identifier(region, identifier);
    let store = kms.lock();
    let kms_store::KeyRef::Found(key) = store.resolve(region, &named) else {
        return None;
    };
    // The key's own kind, read where its own handlers wrote it: whether the material KMS
    // holds for it is an AES key used for encryption and decryption, which is the one kind
    // a data key can be generated under.
    (!key.is_symmetric_encryption()).then(|| not_symmetric_reason(&named))
}
