// SPDX-License-Identifier: CC0-1.0

//! WHICH KMS keys a resource of this service may be configured with — the checks every
//! writer of a `KmsKeyIdentifier` makes before the resource is stored as encrypted under
//! the key the request named.
//!
//! Every resource of this service that carries a customer managed key carries it for the
//! same reason: "the identifier of the KMS customer managed key for EventBridge to use, if
//! you choose to use a customer managed key to encrypt events on this event bus"
//! (`smithy_query(query="doc",shape="CreateEventBusRequest",member="KmsKeyIdentifier")`),
//! and the same sentence stands over an archive's and a connection's. Two questions are
//! asked of the identifier, in this order, because the second has no answer until the first
//! does.
//!
//! WHETHER THE ALIAS IT NAMES RESOLVES AT ALL ([`unresolvable_alias_violation`]). "The
//! identifier can be the key Amazon Resource Name (ARN), KeyId, key alias, or key alias ARN"
//! (the same doc), so an identifier in either alias spelling names no key by itself: it names
//! an ALIAS, a pointer this account and Region either hold one of or do not, and KMS is what
//! resolves it to a key. An alias nothing holds resolves to no key, so the configuration
//! names nothing to encrypt under. That question is put to KMS over the in-process callback
//! into this same emulator, the tree's one reading of a caller-supplied key identifier
//! ([`::service_common::kms_key`]), so what resolves here is exactly what that service's own
//! `DescribeKey` answers.
//!
//! WHETHER THE KEY IT RESOLVED CAN WRAP THIS SERVICE'S DATA
//! ([`non_symmetric_key_violation`]). EventBridge performs that encryption by having a data
//! key generated under the key ([`super::bus_encryption`]), and only a symmetric encryption
//! key can produce one — an asymmetric key pair performs public-key cryptography and an HMAC
//! key only authenticates — so a key of any other kind is a key that can never wrap this
//! service's data. The key is read where its own handlers wrote it
//! ([`kms_store::ComAmazonawsKmsTrentserviceState::resolve`]), which takes every form the
//! member admits, so an alias is judged by the key it points at and pointing the alias at a
//! symmetric key moves the verdict with nothing else changed.
//!
//! That is why such a configuration is REFUSED rather than stored: the resource would
//! otherwise be reported as encrypted under a key that can encrypt nothing, or under one that
//! cannot be reached at all, and the error the caller made would surface on each later
//! publication, or never, instead of at the call that asked for it. Each refusal names the
//! KMS resource the identifier names in the one spelling that says which account and Region
//! it is in, which is the spelling every read of the resource reports its key back under.
//!
//! The emulator refuses only what it can SHOW, so each of these is evidence of nothing and
//! lets the configuration through, as the key-policy checks of this service do: no KMS in
//! this process to ask, an identifier naming a resource of another account, an answer that is
//! about KMS rather than about the resource, and an identifier naming a KEY directly — by its
//! id or its key ARN — that no store here has a record of, which may be a key this emulator
//! was never told about rather than one that is missing.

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

/// What a write refuses an identifier whose ALIAS KMS holds no alias for with: the KMS
/// resource the identifier names, and the fault of that resource.
///
/// The same sentence as [`not_symmetric_reason`]'s, the other verdict this module takes on the
/// same member, down to which resource the parameter clause names and in which spelling
/// ([`kms_key_identifier`]) — so the two refusals of one member read alike and differ only in
/// the reason clause, which states the fault of the KMS resource the identifier resolved
/// against: there is no such resource to resolve to.
pub fn unresolved_alias_reason(identifier: &str) -> String {
    format!("Parameter {identifier} is not valid. Reason: {KEY_DOES_NOT_EXIST}")
}

/// The reason clause of a refusal of an identifier KMS resolves nothing for, beside
/// [`not_symmetric_reason`]'s "Specified KMS Key is not symmetric.": the same subject, with the
/// fault that fails this rule.
const KEY_DOES_NOT_EXIST: &str = "Specified KMS Key does not exist.";

/// The `alias/<name>` an identifier names an alias by, in either spelling the member admits —
/// and `None` for an identifier naming a key DIRECTLY, by its id or its key ARN.
///
/// The two are kept apart because only one of them is a NAME this emulator holds: an alias is
/// a pointer KMS resolves, so this account and Region either hold one of that name or they do
/// not, while a key id or key ARN names the key itself — one no store here has a record of may
/// be a key this emulator was never told about, which is why the checks of this module read
/// such an identifier as evidence of nothing.
fn alias_named_by(identifier: &str) -> Option<&str> {
    let resource = ::service_common::arn::parse(identifier).map_or(identifier, |arn| arn.resource);
    resource.starts_with(kms_store::ALIAS_PREFIX).then_some(resource)
}

/// The KMS resource an identifier names, when the ALIAS it names resolves to NO key — and
/// `None` when it resolves, when the identifier names a key directly, and for every answer
/// that is evidence of nothing.
///
/// The resource is answered (rather than a bare verdict) because it is what the refusal names
/// ([`unresolved_alias_reason`]): the one spelling that says which account and Region the
/// resource is in ([`kms_key_identifier`]).
///
/// "The identifier can be the key Amazon Resource Name (ARN), KeyId, key alias, or key alias
/// ARN" (the member's own documentation), so an identifier in either alias spelling does not
/// name a key at all: it names an ALIAS, which KMS resolves to the key it points at, and no
/// `@length` or `@pattern` can follow that pointer. An alias this account and Region hold none
/// of therefore resolves to nothing, and a resource stored on it would be reported as encrypted
/// under a key that cannot be reached at all — with the error the caller made surfacing on each
/// later publication, or never, instead of at the call that asked for it.
///
/// KMS is ASKED rather than read, through the in-process callback into this same emulator
/// ([`::service_common::kms_key::key_lookup_refusal`], the tree's one reading of a
/// caller-supplied key identifier): an alias `CreateAlias` holds resolves to the key it points
/// at, one `DeleteAlias` removed stops resolving, and one re-pointed resolves to the new key,
/// with no copy of any of it here. A predefined Amazon Web Services alias resolves too, since
/// KMS associates one with a key on the first call that names it.
///
/// `None` — establish nothing, refuse nothing — for a request naming no key at all, for the
/// empty identifier (which names the Amazon Web Services owned key rather than a missing one)
/// and for every answer that is NOT KMS stating it cannot resolve the identifier: no KMS in
/// this process to ask, an alias of another account, an answer about KMS rather than about the
/// resource. That is the same reading this service takes of every other service it asks
/// ([`super::endpoint_health_check`]).
///
/// Asked BEFORE this service's own store is locked, so KMS is never reached while this
/// service's guard is held.
pub async fn unresolvable_alias(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    identifier: Option<&str>,
) -> Option<String> {
    let identifier = identifier.filter(|identifier| !identifier.is_empty())?;
    let named = kms_key_identifier(region, identifier);
    alias_named_by(&named)?;
    ::service_common::kms_key::key_lookup_refusal(ctx, region, &named).await?;
    Some(named)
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
