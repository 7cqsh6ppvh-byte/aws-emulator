// SPDX-License-Identifier: CC0-1.0

//! Where a space sends its Identity Center requests: the configuration a space reports,
//! and the rules a request that asks for one is admitted under.
//!
//! It lives beside the store because the decision is read from the space's PARENT
//! domain — the identity providers the domain was configured with, and whether it lets
//! its spaces reach Identity Center in another Region — which is a record this store
//! holds, so every operation that takes or reports the configuration reads the same
//! facts.
//!
//! Three member docs fix the whole rule:
//!
//! * `Space$identityCenterConfiguration` — "Identity Center settings for this space.
//!   Absent for IAM-only spaces", and a space is IAM-only exactly when its domain does
//!   not list the IDC identity provider ([`super::is_identity_center_domain`]);
//! * `CreateSpaceInput$identityCenterConfiguration` — "Omit to use the space's Region",
//!   so a space of an Identity Center domain that asks for nothing reaches Identity
//!   Center in its own Region rather than nowhere;
//! * `IdentityCenterCrossRegionConfiguration$enabled` — "Whether Spaces in this domain
//!   may use Identity Center in a different Region", so naming another Region needs the
//!   domain to enable it, and a domain that configured none enables none.

use crate::ops::types::{Domain, SpaceIdentityCenterConfiguration};

/// The message a request asking for Identity Center settings on a space whose domain is
/// IAM-only earns.
///
/// Wholly fixed text: the condition is a property of the domain rather than of the
/// request, so neither the domain, nor the space, nor the Region asked for reaches it.
pub const IDENTITY_CENTER_NOT_CONFIGURED_FOR_DOMAIN: &str =
    "identityCenterConfiguration is allowed only for a space whose domain lists the IDC \
     identity provider";

/// The message a request asking a space to reach Identity Center in a Region other than
/// its own earns, while its domain does not enable cross-Region Identity Center.
///
/// Fixed apart from the two Regions the rule is about: the one the request asked for and
/// the one the space itself lives in.
pub fn cross_region_identity_center_message(requested: &str, space_region: &str) -> String {
    format!(
        "identityCenterConfiguration.region: '{requested}' is not the space's region \
         {space_region}, and this domain does not allow Spaces to use Identity Center in a \
         different Region"
    )
}

/// Whether `domain` lets its spaces reach Identity Center in a Region other than their
/// own.
///
/// A domain that configured no cross-Region block enables nothing: the member is
/// optional, and `enabled` is what says the domain allows it.
#[must_use]
pub fn domain_allows_cross_region_identity_center(domain: &Domain) -> bool {
    domain
        .identity_provider_configuration
        .as_ref()
        .and_then(|configuration| configuration.identity_center_configuration.as_ref())
        .and_then(|configuration| configuration.cross_region_configuration.as_ref())
        .is_some_and(|cross_region| cross_region.enabled)
}

/// Why `requested` is not Identity Center settings the space of `domain` may take, or
/// `None` when it is.
///
/// The one validator every operation that accepts the block reaches, so a create and a
/// patch cannot admit different settings for the same space.
#[must_use]
pub fn space_identity_center_rejection(
    domain: &Domain,
    space_region: &str,
    requested: Option<&SpaceIdentityCenterConfiguration>,
) -> Option<String> {
    let requested = requested?;
    if !super::is_identity_center_domain(domain) {
        return Some(IDENTITY_CENTER_NOT_CONFIGURED_FOR_DOMAIN.to_string());
    }
    if requested.region != space_region && !domain_allows_cross_region_identity_center(domain) {
        return Some(cross_region_identity_center_message(
            &requested.region,
            space_region,
        ));
    }
    None
}

/// The Identity Center settings a space of `domain` in `space_region` reports, given the
/// `requested` ones (`None` when the request named none).
///
/// Absent for a space of an IAM-only domain, and otherwise the Region the request asked
/// for or — asking for none — the space's own.
#[must_use]
pub fn space_identity_center_configuration(
    domain: &Domain,
    space_region: &str,
    requested: Option<SpaceIdentityCenterConfiguration>,
) -> Option<SpaceIdentityCenterConfiguration> {
    if !super::is_identity_center_domain(domain) {
        return None;
    }
    Some(requested.unwrap_or_else(|| SpaceIdentityCenterConfiguration {
        region: space_region.to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::{
        IdentityCenterConfiguration, IdentityCenterCrossRegionConfiguration,
        IdentityProviderConfiguration,
    };

    /// A domain listing `providers`, with cross-Region Identity Center configured as
    /// `cross_region` says (`None` for a domain that configured no block at all).
    fn domain(providers: &[&str], cross_region: Option<bool>) -> Domain {
        let at = super::super::now();
        Domain {
            domain_id: "d-identitycenter".to_string(),
            domain_arn: "arn:aws:cloudwatch:us-east-1:000000000000:domain/d-identitycenter"
                .to_string(),
            name: Some("a-domain".to_string()),
            identity_providers: providers.iter().map(|value| (*value).to_string()).collect(),
            identity_provider_configuration: Some(IdentityProviderConfiguration {
                identity_center_configuration: Some(IdentityCenterConfiguration {
                    identity_center_instance_arn: None,
                    cross_region_configuration: cross_region.map(|enabled| {
                        IdentityCenterCrossRegionConfiguration { enabled }
                    }),
                }),
            }),
            domain_endpoint_url: "https://example.invalid".to_string(),
            custom_endpoint_urls: None,
            identity_center_application_arn: None,
            region: "us-east-1".to_string(),
            created_at: at,
            updated_at: at,
            status: super::super::DOMAIN_STATUS_ACTIVE.to_string(),
        }
    }

    /// RULE: a space reports Identity Center settings exactly while its domain lists the
    /// IDC provider, and the Region defaults to the space's own.
    #[test]
    fn the_reported_configuration_follows_the_domain_and_defaults_to_the_space_region() {
        // Rows span the `IdentityProviderList` the model admits (member enum
        // `IdentityProvider` [IAM, IDC], `smithy_query(query="shape",
        // shape="IdentityProvider")`) against a request that names a Region and one that
        // names none.
        for (case, providers, requested, expected) in [
            ("an IAM-only domain, no request", vec!["IAM"], None, None),
            (
                "an IAM-only domain, a request naming a Region",
                vec!["IAM"],
                Some("us-east-1"),
                None,
            ),
            (
                "an Identity Center domain, no request",
                vec!["IDC"],
                None,
                Some("eu-west-3"),
            ),
            (
                "a dual-provider domain, no request",
                vec!["IAM", "IDC"],
                None,
                Some("eu-west-3"),
            ),
            (
                "an Identity Center domain, a request naming another Region",
                vec!["IDC"],
                Some("ap-southeast-4"),
                Some("ap-southeast-4"),
            ),
        ] {
            let actual = space_identity_center_configuration(
                &domain(&providers, Some(true)),
                "eu-west-3",
                requested.map(|region| SpaceIdentityCenterConfiguration {
                    region: region.to_string(),
                }),
            );
            let actual_region = actual.as_ref().map(|configuration| configuration.region.as_str());
            assert_eq!(
                actual_region, expected,
                "case {case:?}: expected {expected:?}, got {actual_region:?}"
            );
        }
    }

    /// RULE: a space may name an Identity Center Region other than its own only while
    /// its domain enables cross-Region Identity Center.
    #[test]
    fn another_region_is_admitted_only_while_the_domain_enables_it() {
        // Rows span the three forms the domain's cross-Region block takes — absent,
        // present and disabled, present and enabled — against a request naming the
        // space's own Region and one naming another, plus an IAM-only domain.
        for (case, providers, cross_region, requested, admitted) in [
            ("the space's own Region, no block", vec!["IDC"], None, "eu-west-3", true),
            ("another Region, no block", vec!["IDC"], None, "us-east-1", false),
            (
                "another Region, the block disabled",
                vec!["IDC"],
                Some(false),
                "us-east-1",
                false,
            ),
            (
                "another Region, the block enabled",
                vec!["IDC"],
                Some(true),
                "us-east-1",
                true,
            ),
            (
                "the space's own Region on an IAM-only domain",
                vec!["IAM"],
                Some(true),
                "eu-west-3",
                false,
            ),
        ] {
            let rejection = space_identity_center_rejection(
                &domain(&providers, cross_region),
                "eu-west-3",
                Some(&SpaceIdentityCenterConfiguration {
                    region: requested.to_string(),
                }),
            );
            assert_eq!(
                rejection.is_none(),
                admitted,
                "case {case:?}: expected admitted={admitted}, got {rejection:?}"
            );
        }
        let omitted = space_identity_center_rejection(&domain(&["IAM"], None), "eu-west-3", None);
        assert!(
            omitted.is_none(),
            "case {:?}: a request naming no configuration is admitted, got {omitted:?}",
            "no configuration at all"
        );
    }
}
