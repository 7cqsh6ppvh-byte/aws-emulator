// SPDX-License-Identifier: CC0-1.0

//! The claim a launch's CNAME PREFIX has to satisfy, wherever the caller STATED
//! that prefix.
//!
//! A launch states its prefix in one of two places: `CreateEnvironment`'s own
//! `CNAMEPrefix` parameter, or the `CName` the environment manifest (`env.yaml`)
//! declares for the environment it describes — the file a composition takes
//! every member of a composed environment from, and the one `CreateEnvironment`
//! falls back to for a request that states no prefix of its own. Both end up as
//! the leftmost label of ONE published name, so both are held to the same claim
//! here, and the sentence each failure is refused with is written once: the
//! prefix a composition takes and the prefix a launch takes cannot be judged two
//! ways.
//!
//! What the claim is: the published value is a host name, so the prefix has to
//! be a label a host name can carry ([`is_legal_cname_prefix`]) within the length
//! a CNAME prefix is published in ([`PUBLISHED_CNAME_PREFIX_LENGTH`]), and the
//! name it forms can be held by at most ONE live environment
//! ([`environment_holding_cname_prefix`]) — the reservation half of which is what
//! `CheckDNSAvailability` reports on. A prefix NOBODY stated is generated from
//! values this service already holds ([`launch_cname_prefix`]) and is not held to
//! this claim.
//!
//! Split out of [`super`], which holds the store the reservations live in and the
//! rest of the CNAME reservation rule.

use super::*;

/// The length a CNAME prefix is published within: the model's own
/// `DNSCnamePrefix` @length(4, 63), the bound the boundary validator holds a
/// request's `CNAMEPrefix` to before a handler sees it.
///
/// A prefix a MANIFEST declares reaches a launch without passing that validator
/// and becomes the leftmost label of exactly the same published name, so it is
/// held to the bound here instead.
pub const PUBLISHED_CNAME_PREFIX_LENGTH: ::std::ops::RangeInclusive<usize> = 4..=63;

/// Why `cname_prefix` cannot publish an environment in `region` — the sentence
/// the launch stating it is refused with, `InvalidParameterValue` — and `None`
/// where it can.
///
/// The three conditions are checked in the order they are about: what the value
/// IS, then what the store already holds. Every caller of this reads the same
/// verdict, so `CheckDNSAvailability` cannot report a name free that a launch is
/// refused for.
pub fn stated_cname_prefix_refusal(
    store: &ComAmazonawsElasticbeanstalkAwselasticbeanstalkserviceState,
    region: &str,
    cname_prefix: &str,
) -> Option<String> {
    if !is_legal_cname_prefix(cname_prefix) {
        return Some(illegal_cname_prefix_message(cname_prefix));
    }
    if !PUBLISHED_CNAME_PREFIX_LENGTH.contains(&cname_prefix.chars().count()) {
        return Some(unpublishable_cname_prefix_message(cname_prefix));
    }
    // Two environments can neither reserve nor answer at one name, so a name any
    // live environment holds cannot be taken — the one it reserves, and the one
    // it answers at now, which a swap may have handed it. The refusal names the
    // name that environment HOLDS, which is the value a client reads back.
    let (_, held) = environment_holding_cname_prefix(store, region, cname_prefix)?;
    Some(cname_prefix_unavailable_message(held))
}

/// The message a launch is refused with for a prefix no host name label can
/// carry: the service's own sentence for that class, naming the prefix and the
/// syntax a prefix obeys.
pub fn illegal_cname_prefix_message(cname_prefix: &str) -> String {
    format!(
        "Invalid CNAME prefix: {cname_prefix}. A CNAME prefix can contain only letters, numbers, \
         and hyphens, and cannot start or end with a hyphen."
    )
}

/// The message a launch is refused with for a prefix outside
/// [`PUBLISHED_CNAME_PREFIX_LENGTH`].
///
/// WORDING: the head is the service's own statement for a prefix it will not
/// accept ("Invalid CNAME prefix: `<prefix>`.", the sentence
/// [`illegal_cname_prefix_message`] carries). A prefix read out of a manifest is
/// the only way this length can be reached — no request member carries it, so no
/// constraint message states a member and a bound for it — and Elastic Beanstalk
/// publishes no wording for that case, so what follows the head states the bound
/// the value is held to, which is the model's own `DNSCnamePrefix` length.
pub fn unpublishable_cname_prefix_message(cname_prefix: &str) -> String {
    format!(
        "Invalid CNAME prefix: {cname_prefix}. A CNAME prefix must be between {} and {} characters.",
        PUBLISHED_CNAME_PREFIX_LENGTH.start(),
        PUBLISHED_CNAME_PREFIX_LENGTH.end()
    )
}

/// The message a launch is refused with for a DNS name something already holds,
/// naming that name: "the specified CNAME is not available".
pub fn cname_prefix_unavailable_message(cname: &str) -> String {
    format!("DNS name ({cname}) is not available.")
}
