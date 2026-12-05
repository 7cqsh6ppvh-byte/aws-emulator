// SPDX-License-Identifier: CC0-1.0

//! Which members of a `CreateSubscription` request say WHICH subscription it asks for.
//!
//! `clientToken` is "a unique, case-sensitive identifier that you provide to ensure that
//! the request is handled only once. If you send the same request with the same client
//! token, the API returns the original response without creating a duplicate subscription"
//! (`smithy_query(query="doc",shape="CreateSubscriptionInput",member="clientToken")`). The
//! promise is about the SAME request: a token is a safe-retry handle on one request, not a
//! name for whatever the caller sends next. So a replay is answered with the subscription
//! the token minted only when the request is the same one; a token replayed with different
//! parameters is a caller mistake — it asked for one subscription and would be handed
//! another — and is refused with the modelled `ConflictException` (HTTP 409, "The request
//! conflicts with the current state of the resource"), whose `resourceId` names the
//! subscription the token already stands for. Nothing is written on either path.
//!
//! WHICH members identify the subscription a request asks for is the whole of what this
//! module decides: the plan it buys (`planFamily`, `planTier`, `usageLevel`), the resources
//! it covers (`resourceArns`) and whether it is held for approval (`approvalMode`) — every
//! member of `CreateSubscriptionInput` other than the token itself.
//!
//! A replay is weighed against the REQUEST the token was minted for, which is recorded with
//! the token at the mint ([`MintedToken`]) and never rewritten afterwards. The subscription's
//! own fields cannot answer the question: `planTier`, `usageLevel` and `resourceArns` all
//! move while the subscription lives — an update, a resource association or a scheduled
//! change that falls due writes them — so weighing a replay against the record as it stands
//! would refuse the first request once the subscription had moved on, and admit a request
//! that was never made under that token.

use super::{ApprovalMode, SubscriptionRecord};
use crate::ops::types::ConflictException;

/// The members of a `CreateSubscription` request that say which subscription it asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubscriptionIdentity<'request> {
    /// `planFamily`: the plan family the subscription is bought in.
    pub plan_family: &'request str,
    /// `planTier`: the tier within that family.
    pub plan_tier: &'request str,
    /// `usageLevel`: the level within the tier, when the request states one.
    pub usage_level: Option<&'request str>,
    /// `resourceArns`: the resources the subscription covers.
    pub resource_arns: &'request [String],
    /// `approvalMode`, after `CreateSubscription`'s own default has been applied — so a
    /// request that leaves it out asks for the same subscription as one that states the
    /// default.
    pub approval_mode: ApprovalMode,
}

impl SubscriptionIdentity<'_> {
    /// Whether this request is the one `minted` records, i.e. whether it is a replay of the
    /// call that minted the token rather than a different request carrying it.
    ///
    /// Every identifying member has to agree. The resources are compared as the SET they
    /// are — `resourceArns` names "the resources to include in the subscription", and a
    /// subscription covers each named resource once however the list was ordered or
    /// repeated — so the same resources named in another order are the same request, while
    /// one more or one fewer resource is a different one.
    pub fn matches(&self, minted: &MintedRequest) -> bool {
        self.plan_family == minted.plan_family
            && self.plan_tier == minted.plan_tier
            && self.usage_level == minted.usage_level.as_deref()
            && self.approval_mode == minted.approval_mode
            && same_resources(self.resource_arns, &minted.resource_arns)
    }

    /// These identifying members, owned, so the store can keep the request a `clientToken`
    /// was minted for for as long as the token answers for it.
    pub fn to_minted_request(&self) -> MintedRequest {
        MintedRequest {
            plan_family: self.plan_family.to_string(),
            plan_tier: self.plan_tier.to_string(),
            usage_level: self.usage_level.map(str::to_string),
            resource_arns: distinct(self.resource_arns)
                .into_iter()
                .map(str::to_string)
                .collect(),
            approval_mode: self.approval_mode,
        }
    }
}

/// The identifying members of the `CreateSubscription` request a `clientToken` was minted
/// for, owned and never rewritten: what a later call carrying that token is weighed against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MintedRequest {
    /// `planFamily`, as the minting request stated it.
    pub plan_family: String,
    /// `planTier`, as the minting request stated it — not the tier the subscription is on
    /// now, which an update or a due downgrade may since have changed.
    pub plan_tier: String,
    /// `usageLevel`, as the minting request stated it, when it stated one.
    pub usage_level: Option<String>,
    /// The resources the minting request named, each once in a stable order, since a
    /// request names a SET and the subscription's own set moves as resources are
    /// associated and disassociated.
    pub resource_arns: Vec<String>,
    /// `approvalMode`, after `CreateSubscription`'s own default was applied.
    pub approval_mode: ApprovalMode,
}

/// What a `clientToken` this store has already seen stands for: the subscription the call
/// carrying it minted, and the request that call made.
#[derive(Debug, Clone)]
pub struct MintedToken {
    /// The `arn` of the subscription the token minted.
    pub arn: String,
    /// The request the token was minted for.
    pub request: MintedRequest,
}

/// How a `CreateSubscription` call carrying a `clientToken` the store has already seen is
/// answered.
#[derive(Debug)]
pub enum TokenReplay<'store> {
    /// The token stands for THIS request, so the call is a retry of it: it is answered with
    /// the subscription that token minted, as the store holds it now — the caller gets the
    /// subscription and the `ETag` it would read today, and no second subscription.
    Original(&'store SubscriptionRecord),
    /// The token stands for a different request, so answering with the stored subscription
    /// would hand the caller a subscription it did not ask for: the modelled conflict.
    OtherRequest(ConflictException),
}

/// Whether two resource lists name the same resources, ignoring order and repetition.
fn same_resources(left: &[String], right: &[String]) -> bool {
    distinct(left) == distinct(right)
}

/// The resources `resources` names, each once, in a stable order.
fn distinct(resources: &[String]) -> Vec<&str> {
    let mut names: Vec<&str> = resources.iter().map(String::as_str).collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// How this service refuses a `clientToken` replayed with different parameters: the
/// modelled `ConflictException` (HTTP 409), whose `resourceId` is `@required` and names the
/// subscription `arn` the token already stands for.
///
/// The sentence is fixed text: it states what a `clientToken` is for, so it carries no
/// value from the request and none from the store. Recorded behaviour.
pub fn client_token_parameters_differ(arn: &str) -> ConflictException {
    ConflictException {
        message: "The clientToken matches a previous request but the request parameters \
                  differ. Reuse a clientToken only for an identical request."
            .to_string(),
        resource_id: arn.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ARN forms the owning services mint, which the rows below name.
    const DISTRIBUTION: &str = "arn:aws:cloudfront::000000000000:distribution/E1EXAMPLE";
    const WEB_ACL: &str =
        "arn:aws:wafv2:us-east-1:000000000000:global/webacl/acl/11111111-2222-3333-4444-555555555555";
    const HOSTED_ZONE: &str = "arn:aws:route53:::hostedzone/Z1EXAMPLE";

    /// The request every row is compared against: the `CloudFront` family at the free tier
    /// with no usage level, immediate approval, covering the distribution and the web ACL.
    fn minted() -> MintedRequest {
        MintedRequest {
            plan_family: "CloudFront".to_string(),
            plan_tier: "FREE".to_string(),
            usage_level: None,
            resource_arns: vec![DISTRIBUTION.to_string(), WEB_ACL.to_string()],
            approval_mode: ApprovalMode::Immediate,
        }
    }

    /// A request over `resources`, otherwise the minted request's own parameters.
    fn request<'a>(resources: &'a [String]) -> SubscriptionIdentity<'a> {
        SubscriptionIdentity {
            plan_family: "CloudFront",
            plan_tier: "FREE",
            usage_level: None,
            resource_arns: resources,
            approval_mode: ApprovalMode::Immediate,
        }
    }

    /// RULE: a replay is the same request only when every identifying member agrees; the
    /// rows differ along which member differs, and along the order and repetition of the
    /// resource list, which name the same set.
    #[test]
    fn a_replay_matches_only_when_every_identifying_member_agrees() {
        let record = minted();
        let pair = vec![DISTRIBUTION.to_string(), WEB_ACL.to_string()];
        let reversed = vec![WEB_ACL.to_string(), DISTRIBUTION.to_string()];
        let repeated = vec![
            DISTRIBUTION.to_string(),
            WEB_ACL.to_string(),
            DISTRIBUTION.to_string(),
        ];
        let fewer = vec![DISTRIBUTION.to_string()];
        let more = vec![
            DISTRIBUTION.to_string(),
            WEB_ACL.to_string(),
            HOSTED_ZONE.to_string(),
        ];
        let other = vec![HOSTED_ZONE.to_string(), WEB_ACL.to_string()];

        // (case, the request, whether it asks for the minted subscription)
        let rows: Vec<(&str, SubscriptionIdentity<'_>, bool)> = vec![
            ("the identical request", request(&pair), true),
            ("the same resources, reordered", request(&reversed), true),
            ("the same resources, one repeated", request(&repeated), true),
            ("one resource fewer", request(&fewer), false),
            ("one resource more", request(&more), false),
            ("another resource in place of one", request(&other), false),
            (
                "another plan tier",
                SubscriptionIdentity {
                    plan_tier: "PRO",
                    ..request(&pair)
                },
                false,
            ),
            (
                "another plan family",
                SubscriptionIdentity {
                    plan_family: "Route53",
                    ..request(&pair)
                },
                false,
            ),
            (
                "a usage level the minted one does not carry",
                SubscriptionIdentity {
                    usage_level: Some("DEFAULT"),
                    ..request(&pair)
                },
                false,
            ),
            (
                "another approval mode",
                SubscriptionIdentity {
                    approval_mode: ApprovalMode::Manual,
                    ..request(&pair)
                },
                false,
            ),
        ];

        for (case, identity, expected) in rows {
            let actual = identity.matches(&record);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected matches == {expected}, got {actual} for {identity:?}"
            );
        }
    }

    /// RULE: the request a token is recorded for is the request itself, whatever shape the
    /// resource list arrived in — so the recorded form of a request matches that request,
    /// and matches every other wording of the same set.
    #[test]
    fn the_recorded_request_is_the_request_it_was_built_from() {
        let pair = vec![DISTRIBUTION.to_string(), WEB_ACL.to_string()];
        let reversed = vec![WEB_ACL.to_string(), DISTRIBUTION.to_string()];
        let repeated = vec![
            WEB_ACL.to_string(),
            DISTRIBUTION.to_string(),
            WEB_ACL.to_string(),
        ];
        let more = vec![
            DISTRIBUTION.to_string(),
            WEB_ACL.to_string(),
            HOSTED_ZONE.to_string(),
        ];

        // (case, the resources the minting request named, the resources the replay names,
        //  whether the replay is that request)
        let rows: &[(&str, &Vec<String>, &Vec<String>, bool)] = &[
            ("the identical list", &pair, &pair, true),
            ("the other order", &pair, &reversed, true),
            ("one entry repeated", &pair, &repeated, true),
            ("recorded repeated, replayed once", &repeated, &pair, true),
            ("one resource more", &pair, &more, false),
            ("one resource fewer", &more, &pair, false),
        ];

        for (case, minting, replaying, expected) in rows {
            let recorded = request(minting).to_minted_request();
            let actual = request(replaying).matches(&recorded);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected matches == {expected}, got {actual} for \
                 {recorded:?} replayed over {replaying:?}"
            );
        }

        assert_eq!(
            request(&reversed).to_minted_request(),
            request(&repeated).to_minted_request(),
            "a resource set recorded from two wordings of the same request must be one value"
        );
    }

    /// RULE: the refusal states the fixed sentence and names the subscription the token
    /// already stands for.
    #[test]
    fn the_refusal_names_the_subscription_the_token_stands_for() {
        let arn = "arn:aws:pricingplanmanager:us-east-1:000000000000:subscription/sub_1";
        let refusal = client_token_parameters_differ(arn);
        assert_eq!(
            refusal.message,
            "The clientToken matches a previous request but the request parameters differ. \
             Reuse a clientToken only for an identical request.",
            "the sentence is fixed text, got {:?}",
            refusal.message
        );
        assert_eq!(
            refusal.resource_id, arn,
            "the refusal must name the subscription the token stands for, got {:?}",
            refusal.resource_id
        );
    }
}
