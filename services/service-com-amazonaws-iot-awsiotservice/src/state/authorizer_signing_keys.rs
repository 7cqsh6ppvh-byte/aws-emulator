// SPDX-License-Identifier: CC0-1.0

//! How MANY token signing public keys a custom authorizer may register, and how each
//! writer of one refuses a write outside that cardinality.
//!
//! `PublicKeyMap` carries no modelled entry count, so the rule is the service's own: the
//! register exists so a presented token signature can be verified against any key in it,
//! and it is bounded because every run of the authorizer checks a signature against each
//! key it holds. The two writers of an authorizer word the refusal differently — the
//! create states what the map it was handed must hold, the update states the NUMBER of
//! keys the authorizer may stand at — so both sentences live here, beside the bounds they
//! name.


/// The fewest token signing public keys an authorizer's `tokenSigningPublicKeys` map
/// may hold when a write states the member at all.
///
/// `PublicKeyMap` carries no modelled entry count
/// (`smithy_query(query="shape",shape="PublicKeyMap")`), so the cardinality is the
/// service's: the member exists so a presented token signature can be verified, and a
/// map holding nothing verifies nothing — the write is refused rather than recording an
/// authorizer whose signature validation has no usable key.
pub const MIN_TOKEN_SIGNING_PUBLIC_KEYS: usize = 1;

/// The most token signing public keys an authorizer's `tokenSigningPublicKeys` map may
/// hold.
///
/// Two, which is exactly what the member exists for: a service rotating its signing key
/// publishes the new key beside the old one and signs with either while its fleet moves
/// over. It also bounds the work every later `TestInvokeAuthorizer` of that authorizer
/// does, a presented signature being checked against each registered key until one
/// verifies. A write past it is refused with the modelled `InvalidRequestException`
/// ("The request is not valid", HTTP 400) rather than recorded.
pub const MAX_TOKEN_SIGNING_PUBLIC_KEYS: usize = 2;

/// How this service refuses a write whose `tokenSigningPublicKeys` map is stated but
/// holds fewer than [`MIN_TOKEN_SIGNING_PUBLIC_KEYS`] keys: one wording for every writer
/// of an authorizer, so two of them cannot refuse the same request differently. The
/// sentence states the requirement itself; the one variable part is the authorizer the
/// request named.
///
/// The numerals in it are spelled out because they are part of this refusal's FIXED
/// text — it is one sentence, not a template over the bounds — which is why they are
/// written here rather than interpolated from
/// [`MIN_TOKEN_SIGNING_PUBLIC_KEYS`]/[`MAX_TOKEN_SIGNING_PUBLIC_KEYS`] the way the
/// ceiling's own refusal names its limit.
pub fn token_signing_public_keys_cardinality_message(authorizer_name: &str) -> String {
    format!(
        "Token signing keys map for authorizer {authorizer_name} cannot be null or empty. \
         There must be at least one and at most two token signing public keys in the map"
    )
}

/// How this service refuses a write whose `tokenSigningPublicKeys` map holds more than
/// [`MAX_TOKEN_SIGNING_PUBLIC_KEYS`] keys: a map holding too many is a different refusal
/// from a map holding none — the one states what the member must hold, the other names
/// the ceiling it passed — and the variable parts are the authorizer the request named
/// and that ceiling.
pub fn token_signing_public_keys_excess_message(authorizer_name: &str) -> String {
    format!(
        "Token signing keys map for authorizer {authorizer_name} cannot contain more than \
         {MAX_TOKEN_SIGNING_PUBLIC_KEYS} keys"
    )
}

/// Whether a write may register `keys` token signing public keys under this authorizer,
/// and how it is refused when it may not: `Some(message)` is the
/// `InvalidRequestException` message the CREATE answers with — the map's own requirement
/// when it holds too few, the ceiling when it holds too many — and `None` means the
/// cardinality is one AWS accepts.
///
/// Called only where the request STATES the member: a write that states none leaves the
/// authorizer's registered keys as they are. The UPDATE path states the same rule in its
/// own sentence ([`updated_token_signing_public_keys_refusal`]).
pub fn token_signing_public_keys_refusal(authorizer_name: &str, keys: usize) -> Option<String> {
    if keys < MIN_TOKEN_SIGNING_PUBLIC_KEYS {
        Some(token_signing_public_keys_cardinality_message(
            authorizer_name,
        ))
    } else if keys > MAX_TOKEN_SIGNING_PUBLIC_KEYS {
        Some(token_signing_public_keys_excess_message(authorizer_name))
    } else {
        None
    }
}

/// How this service refuses an UPDATE that would leave the authorizer standing at a number
/// of signing keys outside the accepted cardinality.
///
/// The update path words that refusal as a statement about the NUMBER of keys the
/// authorizer may hold rather than about the map a request carried, which is the sentence
/// AWS answers an update outside the cardinality with. Its variable parts are the
/// authorizer the request addressed and the ceiling
/// ([`MAX_TOKEN_SIGNING_PUBLIC_KEYS`]); both ends of the range are stated by it, the
/// sentence naming the empty register and the ceiling together.
pub fn updated_token_signing_public_keys_message(authorizer_name: &str) -> String {
    format!(
        "Number of signing keys for authorizer {authorizer_name} must neither be zero nor \
         greater than {MAX_TOKEN_SIGNING_PUBLIC_KEYS}"
    )
}

/// Whether an UPDATE may leave this authorizer registering `keys` token signing public
/// keys, and how it is refused when it may not — the update path's own sentence
/// ([`updated_token_signing_public_keys_message`]) for either end of the range.
pub fn updated_token_signing_public_keys_refusal(
    authorizer_name: &str,
    keys: usize,
) -> Option<String> {
    (!(MIN_TOKEN_SIGNING_PUBLIC_KEYS..=MAX_TOKEN_SIGNING_PUBLIC_KEYS).contains(&keys))
        .then(|| updated_token_signing_public_keys_message(authorizer_name))
}
