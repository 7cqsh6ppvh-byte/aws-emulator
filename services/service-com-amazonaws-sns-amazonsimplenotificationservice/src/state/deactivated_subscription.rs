// SPDX-License-Identifier: CC0-1.0

//! The subscription an `Unsubscribe` BY SOMEONE OTHER THAN ITS OWNER deactivated, held so the
//! token SNS sent its endpoint can restore it.
//!
//! "If the `Unsubscribe` call does not require authentication and the requester is not the
//! subscription owner, a final cancellation message is delivered to the endpoint, so that the
//! endpoint owner can easily resubscribe to the topic if the `Unsubscribe` request was
//! unintended" (`Unsubscribe`). The cancellation message carries a token, and
//! `ConfirmSubscription` "verifies an endpoint owner's intent to receive messages by
//! validating the token sent to the endpoint by an earlier `Subscribe` action. If the token is
//! valid, the action creates a new subscription" — so the ONE thing the endpoint owner needs
//! to restore an unintended cancellation is that token, and this is where what it restores is
//! kept.
//!
//! The record is the subscription as it was, taken out of the live store by the call that
//! deactivated it: restoring it is therefore the subscription that was cancelled rather than
//! a new one built from the request, which is what "restore the subscription" means. A
//! cancellation is only kept for a subscription whose endpoint was SENT the token (an HTTP/S
//! endpoint), because nobody else can present it.
//!
//! A subscription held HERE is still a subscription this service holds, so the listings report
//! it ([`DELETED_LISTED`], [`listed_deactivated_subscription`]): a client reading a topic sees
//! that the subscription ended and that it can still come back, and sees it gone once nothing
//! holds it — the owner's own `Unsubscribe` keeps nothing, and neither does one whose endpoint
//! no such message could be POSTed to.
//!
//! Bounded like every other caller-grown store here ([`super::MAX_RECORDS_PER_STORE`]): a
//! cancellation is one call's work, so the oldest is dropped once the store is full — a
//! dropped one simply cannot be restored, exactly as an expired token cannot.

use super::*;

/// Whether the request `ctx` is serving presents NO Amazon Web Services credential at all.
///
/// SigV4 has two presentations and a request uses one of them, so both are read through the
/// tree's one reading of that question
/// ([`::service_common::sigv4_presentation::presents_a_credential`]).
///
/// A call one emulated service makes of another through the in-process callback is never
/// unauthenticated however it is signed: it is Amazon Web Services acting inside itself
/// ([`super::authorization::is_in_process_call`]), so a stack tearing a subscription down is
/// an authenticated call of the account's own and not an endpoint owner following a link.
#[must_use]
pub fn presents_no_credential(ctx: &::smithy_server_runtime::OperationContext<'_>) -> bool {
    if super::authorization::is_in_process_call(ctx) {
        return false;
    }
    let parts = ctx.parts();
    let authorization = parts
        .headers
        .get("authorization")
        .and_then(|value| value.to_str().ok());
    !::service_common::sigv4_presentation::presents_a_credential(authorization, parts.uri.query())
}

/// Whether the requester of an `Unsubscribe` is NOT the subscription's owner, which is the
/// condition the final cancellation is delivered under.
///
/// "If the subscription requires authentication for deletion, only the owner of the
/// subscription or the topic's owner can unsubscribe, and an Amazon Web Services signature is
/// required. If the Unsubscribe call does not require authentication and the requester is not
/// the subscription owner, a final cancellation message is delivered to the endpoint"
/// (`Unsubscribe`). So two kinds of requester are not the owner: one that authenticated NOBODY
/// (`unauthenticated`), which is what an endpoint owner following a link SNS delivered is, and
/// one speaking for ANOTHER principal than the one the subscription records as its own
/// (`owner_principal`, what `SubscriptionPrincipal` reports) — a role session, say. A request
/// signed by the principal that created the subscription is the owner's own.
#[must_use]
pub fn requester_is_not_the_owner(
    unauthenticated: bool,
    requester_principal: &str,
    owner_principal: &str,
) -> bool {
    unauthenticated || requester_principal != owner_principal
}

/// Whether the requester of an `Unsubscribe` may not delete a subscription that REQUIRES
/// authentication for deletion: "only the owner of the subscription or the topic's owner can
/// unsubscribe, and an Amazon Web Services signature is required" (`Unsubscribe`).
///
/// Two requesters are admitted, which is the other half of the sentence the cancellation rests
/// on: the principal the subscription records as its own, and the TOPIC's owner — the account
/// that holds the topic (`owner_account`, what a topic's `Owner` attribute reports), named by
/// whichever principal of it signed the call, since every principal of an account acts for
/// that account's ownership of its own topic. A call that authenticated nobody is neither, so
/// the requirement is exactly what the member asks for: "disallows unauthenticated
/// unsubscribes of the subscription".
#[must_use]
pub fn requester_may_not_delete(
    unauthenticated: bool,
    requester_principal: &str,
    owner_principal: &str,
    owner_account: &str,
) -> bool {
    if unauthenticated {
        return true;
    }
    if requester_principal == owner_principal {
        return false;
    }
    ::service_common::arn::parse(requester_principal)
        .is_none_or(|parsed| parsed.account != owner_account)
}

/// The subscriptions an `Unsubscribe` by someone other than their owner deactivated, keyed by
/// the token its cancellation message carried, oldest first.
#[derive(Debug, Default)]
pub struct Deactivated {
    held: HashMap<String, SubscriptionRecord>,
    order: VecDeque<String>,
}

impl Deactivated {
    /// Keep `subscription` as the one `token` restores, dropping the oldest cancellation
    /// once the store holds [`super::MAX_RECORDS_PER_STORE`] of them.
    pub fn keep(&mut self, token: String, subscription: SubscriptionRecord) {
        if self.held.insert(token.clone(), subscription).is_none() {
            self.order.push_back(token);
        }
        while self.order.len() > MAX_RECORDS_PER_STORE {
            if let Some(oldest) = self.order.pop_front() {
                self.held.remove(&oldest);
            }
        }
    }

    /// The subscriptions held here, in the order they were deactivated — which is the
    /// order they were kept in, oldest first.
    ///
    /// What a LISTING reports them as is [`listed_deactivated_subscription`]: the record is
    /// still held, so it is still reported.
    pub fn held_subscriptions(&self) -> impl Iterator<Item = &SubscriptionRecord> {
        self.order.iter().filter_map(|token| self.held.get(token))
    }

    /// Forget every cancellation held for a subscription of `topic_arn`: the topic is gone, so
    /// there is nothing left to restore a subscription of it to.
    pub fn forget_topic(&mut self, topic_arn: &str) {
        let dropped: Vec<String> = self
            .held
            .iter()
            .filter(|(_token, sub)| sub.topic_arn == topic_arn)
            .map(|(token, _sub)| token.clone())
            .collect();
        for token in dropped {
            self.held.remove(&token);
            self.order.retain(|held| *held != token);
        }
    }

    /// The subscription `token` restores, taken out of this store — so one cancellation is
    /// restored once and the token then confirms nothing.
    ///
    /// Keyed on the TOKEN alone: a confirmation token identifies the subscription that minted
    /// it, whatever `TopicArn` the `ConfirmSubscription` presenting it names
    /// ([`crate::ops::confirm_subscription`]).
    pub fn take(&mut self, token: &str) -> Option<SubscriptionRecord> {
        let taken = self.held.remove(token)?;
        self.order.retain(|held| held != token);
        Some(taken)
    }
}

/// The value a subscription LISTING carries in place of the ARN of a subscription that was
/// deactivated this way.
///
/// Recorded behavior: a subscription ended by an `Unsubscribe` that was not its owner's — the
/// one whose endpoint is POSTed the final cancellation — is still reported by the topic's
/// listing, with this value where its ARN was, and `ConfirmSubscription` presenting that
/// message's token lists it under its own ARN again. It is the same kind of value
/// [`super::PENDING_CONFIRMATION_LISTED`] is: a word in the place of an ARN, naming the state
/// the subscription is in rather than a resource, which is why the listing can report a
/// subscription whose ARN no caller may use.
pub const DELETED_LISTED: &str = "Deleted";

/// One deactivated subscription as a LISTING reports it: the record as it was, with
/// [`DELETED_LISTED`] in place of its ARN.
///
/// The counterpart of [`super::listed_subscription`] for a record this store holds, so the two
/// agree member for member about everything but the one member the state decides.
pub fn listed_deactivated_subscription(sub: &SubscriptionRecord) -> Subscription {
    Subscription {
        subscription_arn: Some(DELETED_LISTED.to_string()),
        owner: Some(sub.owner.clone()),
        protocol: Some(sub.protocol.clone()),
        endpoint: sub.endpoint.clone(),
        topic_arn: Some(sub.topic_arn.clone()),
    }
}

impl ComAmazonawsSnsAmazonsimplenotificationserviceState {
    /// Every subscription a listing of `topic_arn` reports, in the order every subscription
    /// listing reports its records: the ones this topic holds, and the ones a non-owner's
    /// `Unsubscribe` deactivated and this service still holds against the token that restores
    /// them ([`DELETED_LISTED`]).
    pub fn listed_subscriptions_of(&self, topic_arn: &str) -> Vec<Subscription> {
        reported(
            self.subscriptions_of(topic_arn),
            self.deactivated_subscriptions
                .held_subscriptions()
                .filter(|sub| sub.topic_arn == topic_arn),
        )
    }

    /// The same for the ACCOUNT-WIDE listing of `region`: what a subscription looks like in a
    /// list does not depend on which listing selected it, so a deactivated subscription is
    /// reported by both ([`super::listed_subscription`] states that rule for a live one).
    pub fn listed_subscriptions_in_region(&self, region: &str) -> Vec<Subscription> {
        reported(
            self.subscriptions_in_region(region),
            self.deactivated_subscriptions
                .held_subscriptions()
                .filter(|sub| belongs_to_region(&sub.topic_arn, region)),
        )
    }
}

/// `live` and `deactivated` reported as ONE sequence, each record in the form its own state
/// has.
///
/// Ordered the way both selections already order their records — oldest first, ARN breaking a
/// tie — so a page boundary falls in the same place however many times a listing is read, and
/// a subscription that is restored is reported where it always was rather than at the end.
fn reported<'a>(
    live: Vec<&'a SubscriptionRecord>,
    deactivated: impl Iterator<Item = &'a SubscriptionRecord>,
) -> Vec<Subscription> {
    let mut all: Vec<(&SubscriptionRecord, bool)> =
        live.into_iter().map(|sub| (sub, false)).collect();
    all.extend(deactivated.map(|sub| (sub, true)));
    all.sort_by(|(a, _), (b, _)| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.arn.cmp(&b.arn))
    });
    all.into_iter()
        .map(|(sub, deactivated)| {
            if deactivated {
                listed_deactivated_subscription(sub)
            } else {
                super::listed_subscription(sub)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the requester of an `Unsubscribe` is not the subscription's owner when it
    /// authenticated nobody, or when it speaks for another principal than the one the
    /// subscription records. The rows differ along both: whether a credential was presented,
    /// and which principal it speaks for.
    #[test]
    fn only_another_requester_than_the_owner_is_sent_the_cancellation() {
        let owner = "arn:aws:iam::000000000000:user/emulator";
        let session = "arn:aws:sts::000000000000:assumed-role/teardown/a-session";
        // (case, whether the call authenticated nobody, the requester, whether it is not the
        // owner)
        let rows: &[(&str, bool, &str, bool)] = &[
            ("the owner's own signed call", false, owner, false),
            ("a call that authenticated nobody", true, owner, true),
            ("a signed call of another principal", false, session, true),
            (
                "a call that authenticated nobody, speaking for another principal",
                true,
                session,
                true,
            ),
        ];
        for (case, unauthenticated, requester, expected) in rows {
            let read = requester_is_not_the_owner(*unauthenticated, requester, owner);
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected:?} for {requester:?}, got {read:?}"
            );
        }
    }

    /// RULE: a subscription that requires authentication for deletion admits two requesters —
    /// its own principal and the account that owns the topic — and nobody else. The rows
    /// differ along both: whether a credential was presented, and which account the
    /// requester's principal belongs to.
    #[test]
    fn only_the_subscriptions_own_account_may_delete_a_protected_subscription() {
        let owner = "arn:aws:iam::000000000000:user/emulator";
        let account = "000000000000";
        // (case, whether the call authenticated nobody, the requester, whether it may NOT
        // delete)
        let rows: &[(&str, bool, &str, bool)] = &[
            ("the subscription's own principal", false, owner, false),
            (
                "a session of the account that owns the topic",
                false,
                "arn:aws:sts::000000000000:assumed-role/teardown/a-session",
                false,
            ),
            (
                "a principal of another account",
                false,
                "arn:aws:iam::111122223333:user/elsewhere",
                true,
            ),
            ("a call that authenticated nobody", true, owner, true),
            (
                "a requester whose principal is no ARN at all",
                false,
                "nobody",
                true,
            ),
        ];
        for (case, unauthenticated, requester, expected) in rows {
            let read = requester_may_not_delete(*unauthenticated, requester, owner, account);
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected:?} for {requester:?}, got {read:?}"
            );
        }
    }

    /// RULE: a cancellation is restored by the token it carried, once, and by no other value —
    /// the token identifies the subscription it cancelled, so the topic the confirmation names
    /// is no part of the match.
    #[test]
    fn a_cancellation_is_restored_by_its_own_token_once() {
        let mut deactivated = Deactivated::default();
        let record = SubscriptionRecord {
            arn: "arn:aws:sns:us-east-1:000000000000:topic:0123".to_string(),
            topic_arn: "arn:aws:sns:us-east-1:000000000000:topic".to_string(),
            protocol: "https".to_string(),
            endpoint: Some("https://hooks.example.test/notify".to_string()),
            owner: "000000000000".to_string(),
            principal: "arn:aws:iam::000000000000:user/emulator".to_string(),
            attributes: HashMap::new(),
            pending_confirmation: false,
            confirmation_token: None,
            authenticate_on_unsubscribe: false,
            created_at: SystemTime::now(),
            replay: None,
        };
        deactivated.keep("a-token".to_string(), record.clone());
        assert!(
            deactivated.take("not-the-token").is_none(),
            "case 'another token': only the token the cancellation carried restores it"
        );
        let restored = deactivated.take("a-token");
        assert_eq!(
            restored.map(|held| held.arn),
            Some(record.arn.clone()),
            "case 'the cancellation's own token': expected the subscription it cancelled"
        );
        assert!(
            deactivated.take("a-token").is_none(),
            "case 'the same token twice': a cancellation is restored once"
        );
    }
}
