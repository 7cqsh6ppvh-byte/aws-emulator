// SPDX-License-Identifier: CC0-1.0

//! Whether a request that names NO service at all is one only THIS service's API could have
//! addressed.
//!
//! The framework resolves a request's routing key from a SigV4 credential scope, an
//! `X-Amz-Target` or a service-naming endpoint host. An UNSIGNED request to this emulator's
//! own address has none of the three — a loopback host names no service — so no key resolves,
//! every service's "the key is my signing name" claim is false, and the router answers its own
//! `404 UnknownService` in an awsJson envelope no S3 client can decode. Amazon S3 is reached
//! anonymously by design ("if you grant READ access to the anonymous user, the GetObject
//! operation returns the object without using an authorization header", `GetObject`'s own
//! documentation), so such a request has to reach this service to be answered at all.
//!
//! # Why the shared reading of that rule cannot serve here
//!
//! `service_common::anonymous_route_claim::claims_unattributed_modeled_route` states the same
//! rule for a REST endpoint — nothing names a service, and my model binds this route — and
//! every service whose routes sit under literal path segments of its own can take it as it
//! stands. This service cannot: every route of this model is bound under the `{Bucket}` label
//! (`/{Bucket}`, `/{Bucket}/{Key+}`) with no literal segment in front of it, so "my model
//! binds this route" is true of very nearly every method and path — including the routes of
//! every OTHER REST service that claims an unattributed request, whose own paths
//! (`/2013-04-01/hostedzone/<id>`, a published API stage's `/<stage>/<resource>`) this model
//! binds as a bucket and a key. Two claimants is the router's `500 AmbiguousService`, which
//! would replace those services' own answers with a routing failure.
//!
//! So the claim this service takes is the same rule read over the one part of the address that
//! is this API's alone: the query. Every sub-resource of a bucket and of an object is selected
//! So the claim this service takes is the same rule read over the one part of the address that
//! is this API's alone: the query. Every sub-resource of a bucket and of an object is selected
//! by a query parameter the model's own route templates name ([`SUBRESOURCE_QUERY_NAMES`]), and
//! a request carrying one is addressed to this API whatever else binds its path. Whether the
//! bucket it names EXISTS is no part of the claim: "the specified bucket does not exist" is an
//! ANSWER of this service — `NoSuchBucket`, 404, in its own XML error document naming the
//! bucket — and the router's `UnknownService` is not.
//!
//! # What the claim does NOT do
//!
//! It opens no surface. `Service::can_handle` decides WHICH service's model, protocol and
//! envelope answer a request, and the router authenticates the request it selected afterwards
//! (`MultiServiceRouter::dispatch` runs its authentication step after it selects a service and
//! before the operation), so a claimed request that carries no valid signature for an
//! operation the model requires one for is refused exactly as before. What an ANONYMOUS caller
//! is then served is the bucket's own question, answered by what it grants to everyone
//! (`crate::state::Bucket::anonymous_bucket_read_refusal`) and refused `AccessDenied` where it
//! grants nothing. The claim changes the envelope a refusal is rendered in, never whether there
//! is one.
//!
//! It is nonetheless kept to the requests its reason covers, which is the anonymous READ:
//!
//! * only a SAFE method — `GET` or `HEAD` ([`CREDENTIAL_LESS_METHODS`]) — is claimed without a
//!   credential, so a write, a delete or a POST that selects a sub-resource is left where it
//!   was;
//! * and not a selector that reaches the bucket's own ADMINISTRATION or mints a credential
//!   ([`ADMINISTRATIVE_QUERY_NAMES`]), which no anonymous caller of Amazon S3 is served and
//!   which this emulator therefore has no reason to admit by address alone.
//!
//! An address carrying no such selector — a path-style read of an object, `/{Bucket}/{Key+}`
//! with no query — is one no signal in the request can tell from another REST service's route,
//! so there this service still resolves the claim against the buckets it HOLDS
//! (`EmulatedService::can_handle`). That is a narrowing of this claim and not of the answer: a
//! request that does reach this service is answered about the address it named.

/// The query parameter names this model's route templates select a SUB-RESOURCE by — the names
/// that follow the `?` of an operation's `@http` URI.
///
/// A catalog, because the generated routing table carries each operation's routing key and not
/// its URI template, so the templates cannot be walked at claim time;
/// `tests/all/unattributed_claim_query_names.rs` re-derives it from the model itself — every
/// query name in every operation's `@http` URI — so a model that adds a sub-resource cannot
/// quietly leave this list behind.
///
/// Read as NAMES: a template that fixes a value (`?list-type=2`, `?select-type=2`) is named
/// here by its parameter alone, because the parameter is already this API's own vocabulary and
/// a request spelling another value for it is addressed to this API too (and is refused by it).
pub const SUBRESOURCE_QUERY_NAMES: &[&str] = &[
    "abac",
    "accelerate",
    "acl",
    "analytics",
    "annotation",
    "attributes",
    "cors",
    "default-storage-class",
    "delete",
    "encryption",
    "intelligent-tiering",
    "inventory",
    "legal-hold",
    "lifecycle",
    "list-type",
    "location",
    "logging",
    "metadataAnnotationTable",
    "metadataConfiguration",
    "metadataInventoryTable",
    "metadataJournalTable",
    "metadataTable",
    "metrics",
    "notification",
    "object-lock",
    "ownershipControls",
    "part",
    "policy",
    "policyStatus",
    "publicAccessBlock",
    "renameObject",
    "replication",
    "requestPayment",
    "restore",
    "retention",
    "select",
    "select-type",
    "session",
    "tagging",
    "torrent",
    "uploads",
    "versioning",
    "versions",
    "website",
    "x-id",
];

/// The methods a request presenting NO credential may be claimed with: the SAFE ones, which
/// "SHOULD NOT have the significance of taking an action other than retrieval" (RFC 2616
/// §9.1.1). The reason this claim exists is the anonymous READ, so a write, a delete or a
/// POST that selects a sub-resource is left exactly where it was.
pub const CREDENTIAL_LESS_METHODS: &[&str] = &["GET", "HEAD"];

/// The sub-resource selectors a request presenting no credential is NOT claimed by, even on a
/// safe method: the ones that reach a bucket's own ADMINISTRATION — its access control, its
/// policy, its encryption and public-access configuration, its ownership, its Object Lock and
/// its replication — the batch delete, and `session`, whose `GET` MINTS a credential
/// (`CreateSession`).
///
/// No anonymous caller of Amazon S3 is served any of them, so there is no reason to decide by
/// ADDRESS alone that such a request is this service's: it keeps whatever the framework's own
/// routing gives it. A subset of [`SUBRESOURCE_QUERY_NAMES`], which
/// `tests/all/unattributed_claim_query_names.rs` holds it against.
pub const ADMINISTRATIVE_QUERY_NAMES: &[&str] = &[
    "acl",
    "delete",
    "encryption",
    "object-lock",
    "ownershipControls",
    "policy",
    "publicAccessBlock",
    "replication",
    "session",
];

/// Whether a request of `method` whose raw query string is `query` (without its `?`) is an
/// address this API could have named and this service claims without a credential: a safe
/// method ([`CREDENTIAL_LESS_METHODS`]) selecting one of this model's sub-resources
/// ([`SUBRESOURCE_QUERY_NAMES`]) and none of its administrative ones
/// ([`ADMINISTRATIVE_QUERY_NAMES`]).
///
/// Compared on the parameter NAME, exactly as it is spelled: S3's sub-resource selectors are
/// case-sensitive, and a parameter with no value (`?versions`) selects as surely as one with
/// (`?list-type=2`). A query that names an administrative selector is not claimed whatever
/// else it names beside it, so pairing one with a readable selector buys nothing.
pub fn selects_a_readable_subresource(method: &str, query: &str) -> bool {
    if !CREDENTIAL_LESS_METHODS.contains(&method) {
        return false;
    }
    let names = || {
        query
            .split('&')
            .map(|parameter| parameter.split('=').next().unwrap_or(parameter))
    };
    if names().any(|name| ADMINISTRATIVE_QUERY_NAMES.contains(&name)) {
        return false;
    }
    names().any(|name| SUBRESOURCE_QUERY_NAMES.contains(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_safe_read_is_claimed_exactly_when_it_names_a_readable_subresource() {
        // The rows differ along what the reading generalises over: where in the query the
        // selector sits, whether it carries a value, the ways a query names none at all
        // (including a parameter whose name merely CONTAINS a selector's, and one differing in
        // case), and the two things that withhold the claim from an address that does name one
        // — an unsafe method, and an administrative selector.
        let rows: [(&str, &str, &str, bool); 18] = [
            ("a bare selector", "GET", "versions", true),
            ("a selector carrying a value", "GET", "list-type=2", true),
            ("a selector after another parameter", "GET", "prefix=a&uploads", true),
            ("a selector before another parameter", "GET", "uploads&max-uploads=1", true),
            ("the SDK's own operation marker", "GET", "x-id=GetObject", true),
            ("a sub-resource read made with HEAD", "HEAD", "tagging", true),
            ("a listing bound alone", "GET", "max-keys=10", false),
            ("a version id alone", "GET", "versionId=abc", false),
            ("no query at all", "GET", "", false),
            ("a name that contains a selector's", "GET", "versionsx", false),
            ("a name a selector is a prefix of", "GET", "taggingSet", false),
            ("a selector spelled in another case", "GET", "VERSIONS", false),
            ("a stage path's own parameter", "GET", "page=2", false),
            ("a sub-resource WRITE", "PUT", "tagging", false),
            ("a sub-resource DELETE", "DELETE", "tagging", false),
            ("a batch delete", "POST", "delete", false),
            ("an administrative read", "GET", "policy", false),
            (
                "an administrative selector beside a readable one",
                "GET",
                "list-type=2&acl",
                false,
            ),
        ];
        for (case, method, query, expected) in rows {
            assert_eq!(
                selects_a_readable_subresource(method, query),
                expected,
                "case {case:?}: expected {method} with the query {query:?} to be claimed: \
                 {expected}, got {}",
                selects_a_readable_subresource(method, query)
            );
        }
    }

    #[test]
    fn every_administrative_selector_is_one_of_this_models_own() {
        for name in ADMINISTRATIVE_QUERY_NAMES {
            assert!(
                SUBRESOURCE_QUERY_NAMES.contains(name),
                "case {name:?}: an administrative selector must be one of this model's own \
                 sub-resource selectors"
            );
        }
    }
}
