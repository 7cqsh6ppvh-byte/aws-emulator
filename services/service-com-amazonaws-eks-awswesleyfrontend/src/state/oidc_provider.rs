// SPDX-License-Identifier: CC0-1.0

//! What the OIDC provider of a cluster PUBLISHES about itself, and the routes those
//! documents are fetched on.
//!
//! A cluster announces an OpenID Connect issuer (`Cluster$identity.oidc.issuer`), and that
//! URL is one a relying party FETCHES: registering the cluster's provider with IAM,
//! validating a projected service account token, or any describe-cluster-then-bootstrap
//! script reads `<issuer>/.well-known/openid-configuration` and then the key set that
//! document points at, anonymously. So an issuer this emulator announces has to serve those
//! two documents, on the path shape Amazon EKS publishes them under
//! (`<endpoint>/id/<oidc id>`), or the trust anchor of every such flow cannot be
//! established at all.
//!
//! This module is the reading of such a request and the rendering of what it is answered
//! with; [`crate::service::cluster_oidc_provider`] is where those answers are served, and
//! [`super::derive_oidc_issuer`] is where the issuer a cluster announces is built — the two
//! read the same path shape, so a locator this service publishes and the route that answers
//! it cannot drift.
//!
//! The documents carry only PUBLIC values: the issuer's own URL, where its key set is, what
//! it signs with, and the public half of the key it signs with. Nothing here consults a
//! credential, and nothing here writes.

use super::*;

/// The path segment Amazon EKS publishes a cluster's OIDC issuer under: the issuer is
/// `<endpoint>/id/<oidc id>` (`https://oidc.eks.<region>.amazonaws.com/id/<oidc id>` on
/// AWS), so every document of that provider is addressed under the same two segments.
pub const OIDC_ISSUER_PATH_SEGMENT: &str = "id";

/// The path under a cluster's issuer its JSON Web Key Set is published at, which is what
/// the discovery document's `jwks_uri` announces: `<issuer>/keys`, the location Amazon EKS
/// serves a cluster's key set on (recorded behaviour; the EKS model describes neither
/// document).
pub const OIDC_KEY_SET_PATH: &str = "keys";

/// Characters in the OIDC id of a cluster: the 32 hex characters of the cluster's own
/// resource id ([`derive_cluster_resource_id`]), which is the segment the issuer URL
/// carries.
const CLUSTER_OIDC_ID_LEN: usize = 32;

/// The `response_type` values a cluster's provider announces: a Kubernetes API server
/// issues identity tokens and nothing else.
const RESPONSE_TYPES_SUPPORTED: [&str; 1] = ["id_token"];

/// The subject identifier type it issues: one `sub` per service account, the same for every
/// relying party (OpenID Connect Core §8).
const SUBJECT_TYPES_SUPPORTED: [&str; 1] = ["public"];

/// The claims a relying party can expect in a token of this provider beside the registered
/// ones it checks the token's window by: who the token names, and who issued it.
const CLAIMS_SUPPORTED: [&str; 2] = ["sub", "iss"];

/// The `authorization_endpoint` a cluster's provider announces. A Kubernetes API server
/// runs no browser authorization flow — a token is projected into a pod by the cluster
/// itself — so the member names that fact instead of an address, as Amazon EKS's own
/// discovery document does (recorded behaviour).
const AUTHORIZATION_ENDPOINT: &str = "urn:kubernetes:programmatic_authorization";

/// Which document of a cluster's OIDC provider a request addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OidcProviderDocument {
    /// The OpenID Connect discovery document, which every relying party reads the issuer
    /// and the location of its key set from.
    Discovery,
    /// The key set itself, which verifies a token the cluster signed.
    KeySet,
}

/// Whether `value` has the FORM of a cluster's OIDC id: the 32 uppercase hex characters
/// [`derive_cluster_resource_id`] gives a cluster, which is the segment its issuer URL
/// carries.
///
/// The form is what makes a path of this shape THIS service's: a request addressed to
/// another mounted service is not claimed as a provider document of a cluster, and WHICH
/// cluster holds the id is decided by the store when the document is served.
#[must_use]
pub fn is_cluster_oidc_id(value: &str) -> bool {
    value.len() == CLUSTER_OIDC_ID_LEN
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (byte.is_ascii_uppercase() && byte.is_ascii_hexdigit()))
}

/// The OIDC id the issuer URL `issuer` announces — the segment after its `/id/` — and
/// `None` for a URL that announces none.
///
/// The inverse of [`derive_oidc_issuer`]: it reads back the id out of the very URL this
/// service published, which is how a fetch of one of that issuer's documents is resolved to
/// the cluster that announced it.
#[must_use]
pub fn oidc_id_of_issuer(issuer: &str) -> Option<&str> {
    let (prefix, id) = issuer.trim().trim_end_matches('/').rsplit_once('/')?;
    (prefix.rsplit('/').next() == Some(OIDC_ISSUER_PATH_SEGMENT) && is_cluster_oidc_id(id))
        .then_some(id)
}

/// The OIDC id and the document `uri` addresses, and `None` for every other path.
///
/// The documents of a cluster's provider sit under the issuer this service announced, which
/// is this emulator's endpoint followed by `/id/<oidc id>`, so they are reached at
/// `/id/<oidc id>/.well-known/openid-configuration` and `/id/<oidc id>/keys`. Only the FORM
/// is read here — the id has to have the shape this service mints one in
/// ([`is_cluster_oidc_id`]) — so a path of the same shape addressed to another mounted
/// service is not claimed, and WHICH cluster announced that id is the store's answer.
///
/// The locator may carry a query or a fragment, and a request whose target is absolute
/// carries a scheme and authority before the path; both are stripped by the shared reading
/// of a request target ([`::service_common::openid_discovery::request_path`]) before the
/// segments are read, so a document of a provider is addressed the same way however the
/// client wrote the target.
#[must_use]
pub fn oidc_provider_route(uri: &str) -> Option<(&str, OidcProviderDocument)> {
    let path = ::service_common::openid_discovery::request_path(uri)?;
    let (segment, tail) = path.strip_prefix('/')?.split_once('/')?;
    if segment != OIDC_ISSUER_PATH_SEGMENT {
        return None;
    }
    let (oidc_id, document) = tail.split_once('/')?;
    if !is_cluster_oidc_id(oidc_id) {
        return None;
    }
    let document = match document {
        OIDC_KEY_SET_PATH => OidcProviderDocument::KeySet,
        ::service_common::openid_discovery::OPENID_CONFIGURATION_DOCUMENT_PATH => {
            OidcProviderDocument::Discovery
        }
        _ => return None,
    };
    Some((oidc_id, document))
}

/// Where the issuer `issuer` publishes its key set: the issuer URL followed by
/// [`OIDC_KEY_SET_PATH`] — the address its discovery document announces and the one a
/// verifier of a token it signed fetches.
#[must_use]
pub fn oidc_key_set_uri(issuer: &str) -> String {
    format!("{}/{OIDC_KEY_SET_PATH}", issuer.trim_end_matches('/'))
}

/// The OpenID Connect discovery document the issuer `issuer` publishes, as served at
/// `<issuer>/.well-known/openid-configuration`.
///
/// The `issuer` it names is the URL the cluster itself announced, so a relying party that
/// bootstraps from this document checks the `iss` claim of a projected token against the
/// same value the control plane published, and the `jwks_uri` it points at sits under that
/// issuer ([`oidc_key_set_uri`]) — which is where this emulator serves the cluster's key
/// set. The signing algorithm it advertises is the one the cluster's Kubernetes API server
/// signs projected tokens under, read from the plane that signs them, so the document
/// cannot announce an algorithm no token carries.
///
/// A pure rendering: it reads the announced issuer and nothing else.
#[must_use]
pub fn openid_configuration(issuer: &str) -> ::serde_json::Value {
    ::serde_json::json!({
        "authorization_endpoint": AUTHORIZATION_ENDPOINT,
        "claims_supported": CLAIMS_SUPPORTED,
        "id_token_signing_alg_values_supported": [
            ::service_com_amazonaws_eksauth_eksauthfrontend::state::TOKEN_SIGNING_ALGORITHM,
        ],
        "issuer": issuer,
        "jwks_uri": oidc_key_set_uri(issuer),
        "response_types_supported": RESPONSE_TYPES_SUPPORTED,
        "subject_types_supported": SUBJECT_TYPES_SUPPORTED,
    })
}

/// The sentence a request for a document of an OIDC provider this emulator serves no
/// cluster for is refused with.
///
/// The status is the requirement — a provider that does not exist is not found — and the
/// body Amazon EKS's own OIDC endpoint answers it with is not recorded, so the refusal
/// states which id resolved to no provider and nothing else.
#[must_use]
pub fn oidc_provider_not_found_message(oidc_id: &str) -> String {
    format!("No OIDC provider found for id: {oidc_id}.")
}

impl ComAmazonawsEksAwswesleyfrontendState {
    /// The cluster that ANNOUNCED the OIDC id `oidc_id`, if this store holds one.
    ///
    /// A provider exists once its cluster's control plane has been provisioned, which is
    /// also when `DescribeCluster` starts reporting the issuer
    /// ([`ClusterRecord::to_cluster`]): a cluster still being created announces no issuer,
    /// so there is no provider of it to fetch. The id is read back out of the issuer the
    /// record itself carries ([`oidc_id_of_issuer`]), so the document is served for exactly
    /// the URL the control plane published.
    ///
    /// A pure read.
    #[must_use]
    pub fn cluster_announcing_oidc_id(&self, oidc_id: &str) -> Option<&ClusterRecord> {
        self.clusters.values().find(|record| {
            record.control_plane_provisioned
                && record
                    .announced_oidc_issuer()
                    .and_then(oidc_id_of_issuer)
                    .is_some_and(|announced| announced == oidc_id)
        })
    }
}

impl ClusterRecord {
    /// The OIDC issuer URL this cluster announces, which is what its projected tokens name
    /// in their `iss` claim and the root of the two documents its provider publishes.
    #[must_use]
    pub fn announced_oidc_issuer(&self) -> Option<&str> {
        self.identity
            .as_ref()?
            .oidc
            .as_ref()?
            .issuer
            .as_deref()
            .filter(|issuer| !issuer.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of the table below: the case it is about, the request path, and the route
    /// that path names.
    type Row = (
        &'static str,
        &'static str,
        Option<(&'static str, OidcProviderDocument)>,
    );

    /// An id of the form this service mints one in, used by the rows below.
    const ID: &str = "2B6EB643B85E6AAD92C38B3A3EF35FAE";

    /// RULE: only `/id/<a cluster's oidc id>/<a document the provider publishes>` names a
    /// document of a cluster's provider.
    #[test]
    fn only_a_providers_own_paths_name_a_document() {
        let rows: &[Row] = &[
            (
                "the discovery document",
                "/id/2B6EB643B85E6AAD92C38B3A3EF35FAE/.well-known/openid-configuration",
                Some((ID, OidcProviderDocument::Discovery)),
            ),
            (
                "the key set",
                "/id/2B6EB643B85E6AAD92C38B3A3EF35FAE/keys",
                Some((ID, OidcProviderDocument::KeySet)),
            ),
            (
                "the key set with a cache-buster",
                "/id/2B6EB643B85E6AAD92C38B3A3EF35FAE/keys?v=1",
                Some((ID, OidcProviderDocument::KeySet)),
            ),
            (
                "an absolute request target",
                "https://127.0.0.1:9297/id/2B6EB643B85E6AAD92C38B3A3EF35FAE/keys",
                Some((ID, OidcProviderDocument::KeySet)),
            ),
            (
                "a document no provider publishes",
                "/id/2B6EB643B85E6AAD92C38B3A3EF35FAE/.well-known/oauth-authorization-server",
                None,
            ),
            (
                "an id no cluster could carry",
                "/id/not-an-oidc-id/keys",
                None,
            ),
            (
                "an id in lowercase hex",
                "/id/2b6eb643b85e6aad92c38b3a3ef35fae/keys",
                None,
            ),
            (
                "another service's first segment",
                "/clusters/2B6EB643B85E6AAD92C38B3A3EF35FAE/keys",
                None,
            ),
            (
                "the issuer itself",
                "/id/2B6EB643B85E6AAD92C38B3A3EF35FAE",
                None,
            ),
            ("the root", "/", None),
        ];
        for (case, path, expected) in rows {
            let actual = oidc_provider_route(path);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?} for {path}, got {actual:?}"
            );
        }
    }

    /// RULE: the id a fetch resolves is the one the announced issuer carries, whether or
    /// not that URL was given with a trailing slash — and a URL of another shape announces
    /// none.
    #[test]
    fn the_announced_issuer_carries_the_providers_id() {
        for (case, issuer, expected) in [
            (
                "an issuer URL",
                "https://127.0.0.1:9297/id/2B6EB643B85E6AAD92C38B3A3EF35FAE",
                Some(ID),
            ),
            (
                "one with a trailing slash",
                "https://127.0.0.1:9297/id/2B6EB643B85E6AAD92C38B3A3EF35FAE/",
                Some(ID),
            ),
            (
                "the AWS host form",
                "https://oidc.eks.us-west-2.amazonaws.com/id/2B6EB643B85E6AAD92C38B3A3EF35FAE",
                Some(ID),
            ),
            ("another provider's URL", "https://example.test/tenant", None),
            ("no id at all", "https://127.0.0.1:9297/id", None),
        ] {
            let actual = oidc_id_of_issuer(issuer);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?} for {issuer}, got {actual:?}"
            );
        }
    }

    /// RULE: the discovery document describes the issuer it is served for — its own URL,
    /// its key set under that URL, and the one algorithm its tokens are signed with.
    #[test]
    fn the_discovery_document_describes_its_own_issuer() {
        let issuer = "https://127.0.0.1:9297/id/2B6EB643B85E6AAD92C38B3A3EF35FAE";
        let document = openid_configuration(issuer);
        assert_eq!(
            document["issuer"],
            ::serde_json::json!(issuer),
            "case \"the issuer member\": expected {issuer}, got {document}"
        );
        assert_eq!(
            document["jwks_uri"],
            ::serde_json::json!(format!("{issuer}/keys")),
            "case \"the key set locator\": expected it under the issuer, got {document}"
        );
        assert_eq!(
            document["id_token_signing_alg_values_supported"],
            ::serde_json::json!(["RS256"]),
            "case \"the signing algorithms\": expected [\"RS256\"], got {document}"
        );
        assert_eq!(
            document["response_types_supported"],
            ::serde_json::json!(["id_token"]),
            "case \"the response types\": expected [\"id_token\"], got {document}"
        );
    }
}
