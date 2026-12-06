// SPDX-License-Identifier: CC0-1.0

//! The trust-policy document a SERVICE-LINKED role carries: the text the linked service
//! publishes for its own role.
//!
//! A role's `AssumeRolePolicyDocument` is opaque TEXT a client round-trips, hashes and
//! diffs (`policyDocumentType` constrains the characters and nothing else), and for a
//! service-linked role that text is not the caller's: the SERVICE registers the document
//! together with the role it links to itself, so what a read of such a role reports is the
//! service's own bytes. Those bytes are NOT uniform across services — one service's
//! published document spells its statement's `Action` and `Principal.Service` as
//! one-element arrays with a space after each `:` and `,`, another's is the compact form
//! with both of them scalars — so the document cannot be computed from the principal with
//! one hand-built template: the spelling belongs to the service, not to this emulator.
//!
//! Hence a per-principal CATALOG of the published text, read once where a service-linked
//! role's record is built, held as written and echoed by every projection of that role
//! (`GetRole`, `UpdateRoleDescription`, `GetInstanceProfile`,
//! `ListInstanceProfilesForRole`, `ListRoles`), and a rendering for a principal the catalog
//! does not carry yet — the same partial-mirror contract
//! [`super::PUBLISHED_SERVICE_LINKED_ROLE_NAMES`] states for the names: a missing row is a
//! missing row, and the fix is to add it with that service's published text.

use super::*;

/// The trust-policy document a service PUBLISHES for its own service-linked role, keyed by
/// the service principal the role is linked to.
///
/// Source: the "Service-linked role permissions for \<service\>" section of each service's
/// own user guide, which prints the trust policy of the role that service creates, and the
/// text IAM serves for that role when it is read back. A row is the document's TEXT, not a
/// structure: its whitespace and its scalar-or-array spelling are part of what the client
/// reads, so the row carries the document exactly as the service publishes it rather than a
/// re-rendering of it.
///
/// It is deliberately PARTIAL — the services whose published text differs from what IAM
/// renders for a service-linked role it writes itself
/// ([`rendered_service_linked_role_trust_policy`]) — and sorted by principal, which is the
/// lookup key ([`service_linked_role_trust_policy`]).
pub const PUBLISHED_SERVICE_LINKED_ROLE_TRUST_DOCUMENTS: &[(&str, &str)] = &[
    // Amazon EC2 Auto Scaling: "Service-linked roles for Amazon EC2 Auto Scaling" prints
    // the trust policy of `AWSServiceRoleForAutoScaling` as the single statement that lets
    // the Auto Scaling service principal assume the role, with `Action` and
    // `Principal.Service` each a SCALAR and no whitespace between the JSON tokens — which
    // is the text IAM serves when that role is read.
    (
        "autoscaling.amazonaws.com",
        r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"autoscaling.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#,
    ),
];

/// The trust policy of the service-linked role linked to `service_principal`: the document
/// that service publishes for it ([`PUBLISHED_SERVICE_LINKED_ROLE_TRUST_DOCUMENTS`]), and
/// the document IAM renders for a service-linked role of a principal that catalog does not
/// carry ([`rendered_service_linked_role_trust_policy`]).
///
/// The ONE reading of the question, so the record a create writes, the record a service
/// keeps provisioned and every projection of either report one text. A principal is a
/// DNS-style name, so the row is resolved however the request spelled its case — and the
/// TEXT answered is the row's own, since the document belongs to the service rather than to
/// the request that named it.
pub fn service_linked_role_trust_policy(service_principal: &str) -> String {
    PUBLISHED_SERVICE_LINKED_ROLE_TRUST_DOCUMENTS
        .iter()
        .find(|(principal, _)| principal.eq_ignore_ascii_case(service_principal))
        .map_or_else(
            || rendered_service_linked_role_trust_policy(service_principal),
            |(_, document)| (*document).to_string(),
        )
}

/// The trust policy IAM renders for a service-linked role whose service publishes no text
/// this catalog carries: the one statement that lets the linked service assume the role.
///
/// RECORDED behaviour for a role IAM writes for a service principal it was asked for (the
/// wire corpus records `CreateServiceLinkedRole` answering with it): a space follows every
/// `:` and `,` between the JSON tokens, the statement states the action it allows first and
/// names no `Sid`, and both the action and the service principal are written as one-element
/// ARRAYS — `{"Action": ["sts:AssumeRole"], …, "Principal": {"Service": ["<service
/// principal>"]}}` — which is the form a policy linter reading those members as lists
/// expects. The PRINCIPAL is written by the JSON serializer, so a value carrying a quote or
/// a backslash is escaped rather than breaking the document.
fn rendered_service_linked_role_trust_policy(service_principal: &str) -> String {
    let principal = ::serde_json::Value::String(service_principal.to_string()).to_string();
    format!(
        "{{\"Version\": \"{POLICY_LANGUAGE_VERSION}\", \"Statement\": \
         [{{\"Action\": [\"sts:AssumeRole\"], \"Effect\": \"Allow\", \
         \"Principal\": {{\"Service\": [{principal}]}}}}]}}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the document is the TEXT the linked service publishes — the catalog's row for a
    /// principal it carries, held byte for byte, and the rendering for one it does not.
    #[test]
    fn a_published_document_is_answered_as_the_service_publishes_it() {
        for (principal, published) in PUBLISHED_SERVICE_LINKED_ROLE_TRUST_DOCUMENTS {
            let answered = service_linked_role_trust_policy(principal);
            assert_eq!(
                answered, *published,
                "case {principal:?}: expected the published document {published:?}, got \
                 {answered:?}"
            );
            // A principal is a DNS-style name: a differently-cased spelling addresses the
            // same service, and so reads that service's own text.
            let shouted = principal.to_uppercase();
            let answered = service_linked_role_trust_policy(&shouted);
            assert_eq!(
                answered, *published,
                "case {shouted:?}: expected the published document {published:?}, got \
                 {answered:?}"
            );
        }
    }

    /// RULE, continued: a principal the catalog does not carry is rendered, and the
    /// rendering names that principal.
    #[test]
    fn a_principal_the_catalog_does_not_carry_is_rendered_with_its_name() {
        // A service principal no row names, so the rendering is what answers it.
        let principal = "elasticbeanstalk.amazonaws.com";
        assert!(
            !PUBLISHED_SERVICE_LINKED_ROLE_TRUST_DOCUMENTS
                .iter()
                .any(|(carried, _)| carried.eq_ignore_ascii_case(principal)),
            "the row set must not carry {principal:?} for this case to mean anything"
        );
        let answered = service_linked_role_trust_policy(principal);
        assert_eq!(
            answered,
            rendered_service_linked_role_trust_policy(principal),
            "case {principal:?}: expected the rendering, got {answered:?}"
        );
        assert!(
            answered.contains(principal),
            "case {principal:?}: the rendering must name the principal, got {answered:?}"
        );
    }
}
