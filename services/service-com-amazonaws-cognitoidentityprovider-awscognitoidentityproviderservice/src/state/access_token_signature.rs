// SPDX-License-Identifier: CC0-1.0

//! Why a value presented as an `AccessToken` that this service holds no issuance record
//! for is refused: whether it is a SIGNED token of one of this service's pools whose
//! signature does not check out against the key set that pool publishes, or a value that
//! is no signed token of this service at all.
//!
//! An access token a pool issues is a compact JWS signed with that pool's own key, and the
//! pool publishes the verifying half at `<iss>/.well-known/jwks.json`
//! ([`UserPool::jwks`]) — so a caller can rewrite any part of a token it holds. Rewriting
//! one does not make it a token of the pool: the signature no longer checks out over the
//! bytes presented, which is a DIFFERENT refusal from the one a value that is not a signed
//! token of this service gets, and the two are told apart here rather than by each
//! operation that takes a token.
//!
//! Ahead of both stands the POOL the token names. A token's `iss` claim is the issuer of
//! the pool that signed it, and that issuer carries the pool's own id — so a token whose
//! issuer names a pool this service no longer holds is refused as the pool that does not
//! exist, whatever else is true of the token: a deleted pool takes its issuance records
//! with it, so a reading that judged the credential first would tell every holder of such a
//! token that its credentials are bad while the resource they name is what is gone.

use super::*;

/// The message a self-service operation owes an access token whose SIGNATURE does not
/// check out against the key set the pool it names publishes
/// ([`TokenRejection::SignatureNotVerified`]).
///
/// Amazon Cognito reports that it could not verify the signature of the access token it
/// was presented. The sentence names no value from the request — not the pool, the key or
/// the token — so every such refusal carries this one sentence, and every operation that
/// resolves an access token reads it here so the two cannot disagree. It is told apart
/// from the refusal of a value that is no signed token of this service at all, which
/// reports the token as invalid instead.
pub const ACCESS_TOKEN_SIGNATURE_UNVERIFIED_MESSAGE: &str =
    "Could not verify signature for Access Token";

impl ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState {
    /// Why a value presented as an `AccessToken`, for which this service holds no
    /// issuance record, is refused.
    ///
    /// A pool signs the tokens it issues and publishes the key that verifies them, so a
    /// value no record resolves is still checked AGAINST that published key: one that is a
    /// compact JWS naming a pool of this service as its issuer, and whose signature does
    /// not check out over the bytes presented, is refused as a signature this service
    /// could not verify ([`TokenRejection::SignatureNotVerified`]) — which is what a
    /// token rewritten after it was signed, or signed by a key the pool does not publish,
    /// is.
    ///
    /// The POOL the token names comes FIRST: a token whose `iss` claim is the issuer a
    /// user pool of this service publishes, for a pool this service no longer holds, is
    /// refused as the pool that does not exist ([`TokenRejection::PoolGone`], carrying that
    /// pool's id) rather than as a credential — a deleted pool takes its tokens with it, so
    /// judging the credential first would tell every holder of one that its credentials are
    /// bad while the resource they name is what is gone.
    ///
    /// Anything else — a value that is not a compact JWS, an UNSECURED one (RFC 7519
    /// §6.1 names no signature to check), one naming no pool of this service, and one
    /// whose signature does check out but which this service has no record of — resolves
    /// to no access token at all ([`TokenRejection::NotAnAccessToken`]).
    ///
    /// A PURE read: the published key set is rendered from the stored pool and nothing is
    /// written, so asking changes nothing a later caller sees.
    pub(super) fn unissued_access_token_rejection(&self, presented: &str) -> TokenRejection {
        // `read` refuses the unsecured form, so a token carrying no signature never
        // reaches the check below: there is nothing to verify, and it is simply not a
        // token this service issued.
        let Ok(token) = ::service_common::jwt::read(presented) else {
            return TokenRejection::NotAnAccessToken;
        };
        let Some(issuer) = token.claim_str(::service_common::jwt::ISSUER_CLAIM) else {
            return TokenRejection::NotAnAccessToken;
        };
        let Some(pool) = self.pool_publishing_issuer(issuer) else {
            // The POOL the token's issuer names is resolved before anything about the
            // token itself is judged: an issuer of the form a user pool publishes, whose
            // pool this service does not hold, names a pool that does not exist — which
            // is the resource the refusal reports, rather than a credential this service
            // could not accept ([`user_pool_named_by_issuer`]). Every other value names
            // no pool of this service at all.
            return match user_pool_named_by_issuer(issuer) {
                Some(user_pool_id) => TokenRejection::PoolGone(user_pool_id),
                None => TokenRejection::NotAnAccessToken,
            };
        };
        match ::service_common::jwt::verify(presented, &pool.jwks()) {
            // The key the token names is one the pool publishes and did not sign these
            // bytes, or the pool publishes no such key at all: either way the signature
            // of a token naming this pool could not be verified against what the pool
            // publishes.
            Err(::service_common::jwt::SignatureDefect::Invalid
            | ::service_common::jwt::SignatureDefect::UnknownKey) => {
                TokenRejection::SignatureNotVerified
            }
            // Verified, or a question this service cannot decide (an algorithm or a key
            // family no signature is checked under here): neither says the signature
            // failed to check out, so the value is refused as the non-token it is.
            _ => TokenRejection::NotAnAccessToken,
        }
    }

    /// The pool whose published key set a token claiming `issuer` is verified against, or
    /// `None` when this service holds no pool publishing that issuer.
    ///
    /// A pool's issuer URL ends in the pool's own id ([`UserPool::issuer`]), which is how
    /// the pool a token names is found; the whole URL still has to agree, because a pool
    /// answers only for an issuer IT publishes ([`UserPool::publishes_issuer`]) — so a
    /// value naming another issuer that happens to end in a pool's id names no pool of
    /// this service.
    fn pool_publishing_issuer(&self, issuer: &str) -> Option<&UserPool> {
        let user_pool_id = issuer.trim_end_matches('/').rsplit('/').next()?;
        let pool = self.pool(user_pool_id)?;
        pool.publishes_issuer(issuer).then_some(pool)
    }
}

/// The `UserPoolId` an `issuer` NAMES, where that issuer is one a user pool publishes, and
/// `None` for a value that names no pool of this service.
///
/// A pool's issuer carries the pool's own id as its whole path ([`UserPool::issuer`]), and a
/// `UserPoolId` is `<region>_<suffix>` ([`is_user_pool_id_shaped`], the one reading of that
/// form this service holds) — so the id states the
/// Region its pool lives in, which is what decides whether the issuer's authority is one a
/// pool of that Region answers at ([`is_pool_issuer`], the reading every verifier of a
/// user-pool token shares). The pool itself is NOT looked up here: this is the reading for a
/// pool that is gone, where there is no record left to read an issuer off.
fn user_pool_named_by_issuer(issuer: &str) -> Option<String> {
    let user_pool_id = issuer.trim().trim_end_matches('/').rsplit('/').next()?;
    if !is_user_pool_id_shaped(user_pool_id) {
        return None;
    }
    let (region, _) = user_pool_id.rsplit_once('_')?;
    is_pool_issuer(region, user_pool_id, issuer).then(|| user_pool_id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which `iss` claims name a user pool of this service, and so report a pool that does
    /// not exist rather than a credential this service never issued.
    ///
    /// The rows differ along the authority the issuer is published on — the documented
    /// regional host, the updated-issuer host and an address this emulator is reached at —
    /// along the FORM of the id in the path, and along the Region the two halves name.
    #[test]
    fn an_issuer_of_the_published_form_names_the_user_pool_in_its_path() {
        // (case, issuer, the pool id it names)
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "the documented regional host",
                "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_ccb0eefdb",
                Some("us-west-2_ccb0eefdb"),
            ),
            (
                "the updated-issuer host",
                "https://issuer-cognito-idp.eu-central-1.amazonaws.com/eu-central-1_A1b2C3d4",
                Some("eu-central-1_A1b2C3d4"),
            ),
            (
                "an address this emulator is reached at",
                "https://127.0.0.1:9297/us-east-1_abc123def",
                Some("us-east-1_abc123def"),
            ),
            (
                "a trailing slash",
                "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_ccb0eefdb/",
                Some("us-west-2_ccb0eefdb"),
            ),
            (
                "a host of this service in ANOTHER Region than the id names",
                "https://cognito-idp.us-east-1.amazonaws.com/us-west-2_ccb0eefdb",
                None,
            ),
            (
                "a path that is no user pool id",
                "https://cognito-idp.us-west-2.amazonaws.com/not-a-pool",
                None,
            ),
            (
                "a path whose suffix is empty",
                "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_",
                None,
            ),
            (
                "a path whose suffix is outside the modelled alphabet",
                "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_\u{3b1}\u{3b2}\u{3b3}",
                None,
            ),
            (
                "a path past the length a user pool id may have",
                "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                None,
            ),
            ("no URL at all", "not-an-issuer", None),
            ("nothing at all", "", None),
        ];

        for (case, issuer, expected) in rows {
            let actual = user_pool_named_by_issuer(issuer);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
