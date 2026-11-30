// SPDX-License-Identifier: CC0-1.0

//! What the `resourceArns` a request names has to be, before anything is written — and,
//! on a request that only MINTS, before anything is looked up.
//!
//! The member is "the ARNs of the resources to include in the subscription. Specify one or
//! more supported resources"
//! (`smithy_query(query="doc",shape="CreateSubscriptionInput",member="resourceArns")`), so
//! it names a SET of resources: no resource may be named more than once, because a list
//! naming one resource twice does not say which set the caller meant to buy
//! ([`names_a_resource_more_than_once`]), and every entry has to be written as the ARN of a
//! resource of a kind the plan covers ([`super::resource_arn_syntax`]). Both are statements
//! about the REQUEST rather than about the account's state, so both are answered out of the
//! request alone and before the `clientToken` a replay carries, before what another service
//! holds about the named resources, and before the mint: a request refused here creates and
//! changes nothing.
//!
//! The two are not answered at the same point, and the order is the one AWS was recorded
//! answering requests that break more than one rule at once:
//!
//! 1. the SET is weighed first, ahead of every other member — a list naming one resource
//!    twice is refused whatever plan it asks for ([`duplicate_refusal`]);
//! 2. then the plan the request asks for ([`super::plan_catalog`]);
//! 3. then each entry's own form ([`malformed_refusal`]), which is last because what an
//!    entry has to be written as depends on the resource types the plan family covers —
//!    there is no form to hold an entry to until the family has resolved.
//!
//! Both travel in the modelled business-rule error (`ValidationException`, HTTP 400, "The
//! request failed a business rule validation"), so the message is what tells a client which
//! rule it broke, and this module is the one place either is reached: the operations that
//! take resources to INCLUDE in a subscription — `CreateSubscription` and
//! `AssociateResourcesToSubscription` — gate their `resourceArns` through it, so neither can
//! admit a list the other refuses.
//!
//! "Before anything is looked up" is the whole of what the two say about a request that
//! only MINTS. An operation that TARGETS a subscription already in service states these
//! rules one step later: the subscription its `arn` names is resolved first, so a call aimed
//! at a subscription the account does not hold is answered as the missing subscription it is
//! (`ResourceNotFoundException`, HTTP 404) whatever its other members carry — the order
//! `UpdateSubscription` already weighs its new tier in, and the one AWS was recorded
//! answering a mutation of an absent subscription with. Both gates still run before any
//! WRITE, so a refused call changes nothing either way.
//!
//! `DisassociateResourcesFromSubscription` carries the same member for the opposite purpose
//! — the resources to take OFF a subscription — and is not gated here: a name that
//! subscription does not cover takes nothing off it and is no refusal at all
//! ([`super::subscription_resources`]), so a name it could never cover is simply another
//! such name.

use super::resource_arn_syntax::{invalid_resource_arn, malformed_resource_arn};
use crate::ops::types::ValidationException;

/// How every operation that takes resources to include in a subscription refuses a list
/// naming one resource more than once: the modelled `ValidationException` (HTTP 400).
///
/// The whole sentence is fixed text — the rule is about the list rather than about any one
/// entry — so it carries no value from the request, and it identifies no resource for the
/// same reason. Recorded behaviour.
pub fn resource_named_more_than_once() -> ValidationException {
    ValidationException {
        message: "Cannot use the same resource more than once for the subscription.".to_string(),
        resource_id: None,
    }
}

/// The modelled refusal for a `resource_arns` naming one resource twice, or `None` when it
/// names each resource once. The FIRST gate a request's resources pass (see the module
/// header).
pub fn duplicate_refusal(resource_arns: &[String]) -> Option<ValidationException> {
    names_a_resource_more_than_once(resource_arns).then(resource_named_more_than_once)
}

/// The modelled refusal naming the first entry of `resource_arns` that is not written as a
/// resource ARN, or `None` when every entry is. Answered once the plan the request asks for
/// has resolved (see the module header).
pub fn malformed_refusal(resource_arns: &[String]) -> Option<ValidationException> {
    malformed_resource_arn(resource_arns).map(invalid_resource_arn)
}

/// Whether `resource_arns` names any one resource more than once.
///
/// Compared as the values they are: an ARN names one resource, and two ARNs that differ at
/// all name different resources, so equality is exact.
fn names_a_resource_more_than_once(resource_arns: &[String]) -> bool {
    resource_arns
        .iter()
        .enumerate()
        .any(|(index, entry)| resource_arns[..index].contains(entry))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A distribution, a web ACL and two hosted zones, each written as the service that
    /// owns it mints the ARN.
    const DISTRIBUTION: &str = "arn:aws:cloudfront::000000000000:distribution/E1A2B3C4D5E6F7";
    const WEB_ACL: &str = "arn:aws:wafv2:us-east-1:000000000000:global/webacl/acl/\
                           11111111-2222-3333-4444-555555555555";
    const HOSTED_ZONE: &str = "arn:aws:route53:::hostedzone/Z1D633PJN98FT9";
    const OTHER_HOSTED_ZONE: &str = "arn:aws:route53:::hostedzone/Z2D633PJN98FT9";
    /// A CloudFront ARN whose distribution id is not one CloudFront writes.
    const MALFORMED: &str = "arn:aws:cloudfront::000000000000:distribution/not-a-distribution-id";

    /// RULE: a list naming one resource more than once is refused with the fixed sentence,
    /// whatever the entries are; a list naming each resource once is not. The rows differ
    /// along how many entries the list carries, which entry repeats and where, how many
    /// vendors are named, and whether the repeated entry is itself well formed.
    #[test]
    fn a_resource_named_more_than_once_is_refused_for_the_set() {
        // (case, the entries, whether the set is refused)
        let rows: &[(&str, &[&str], bool)] = &[
            ("no entries at all", &[], false),
            ("one resource", &[DISTRIBUTION], false),
            (
                "distinct resources of three vendors",
                &[DISTRIBUTION, WEB_ACL, HOSTED_ZONE],
                false,
            ),
            (
                "two resources of one vendor that differ",
                &[HOSTED_ZONE, OTHER_HOSTED_ZONE],
                false,
            ),
            (
                "the same resource named twice in a row",
                &[DISTRIBUTION, DISTRIBUTION],
                true,
            ),
            (
                "the same resource named twice around another",
                &[DISTRIBUTION, WEB_ACL, DISTRIBUTION],
                true,
            ),
            (
                "the last resource repeating an earlier one",
                &[DISTRIBUTION, WEB_ACL, HOSTED_ZONE, WEB_ACL],
                true,
            ),
            (
                "a malformed entry named twice is still the set's refusal",
                &[MALFORMED, MALFORMED],
                true,
            ),
        ];

        for (case, entries, expected) in rows {
            let owned: Vec<String> = entries.iter().map(|entry| (*entry).to_string()).collect();
            let refused = duplicate_refusal(&owned);
            assert_eq!(
                refused.is_some(),
                *expected,
                "case {case:?}: expected a refusal == {expected}, got {refused:?}"
            );
            if let Some(refused) = refused {
                assert_eq!(
                    refused.message, resource_named_more_than_once().message,
                    "case {case:?}: expected the at-most-once sentence, got {:?}",
                    refused.message
                );
                assert_eq!(
                    refused.resource_id, None,
                    "case {case:?}: the refusal identifies no resource, got {:?}",
                    refused.resource_id
                );
            }
        }
    }

    /// RULE: the first entry that is not written as a resource ARN is the one the refusal
    /// names, and a list of well-formed entries earns no refusal. The rows differ along
    /// where the malformed entry sits and how many there are.
    #[test]
    fn the_first_entry_that_is_not_a_resource_arn_is_the_one_named() {
        let second_malformed = "arn:aws:route53:::hostedzone/not-a-zone-id";

        // (case, the entries, the entry the refusal names)
        let rows: &[(&str, &[&str], Option<&str>)] = &[
            ("no entries at all", &[], None),
            ("every entry well formed", &[DISTRIBUTION, WEB_ACL], None),
            ("the only entry malformed", &[MALFORMED], Some(MALFORMED)),
            (
                "a malformed entry behind well-formed ones",
                &[DISTRIBUTION, WEB_ACL, MALFORMED],
                Some(MALFORMED),
            ),
            (
                "a malformed entry ahead of a well-formed one",
                &[MALFORMED, WEB_ACL],
                Some(MALFORMED),
            ),
            (
                "two malformed entries of different vendors",
                &[WEB_ACL, second_malformed, MALFORMED],
                Some(second_malformed),
            ),
        ];

        for (case, entries, expected) in rows {
            let owned: Vec<String> = entries.iter().map(|entry| (*entry).to_string()).collect();
            let refused = malformed_refusal(&owned);
            let expected_message = expected.map(|entry| invalid_resource_arn(entry).message);
            let actual_message = refused.as_ref().map(|refused| refused.message.clone());
            assert_eq!(
                actual_message, expected_message,
                "case {case:?}: expected {expected_message:?}, got {actual_message:?}"
            );
        }
    }
}
