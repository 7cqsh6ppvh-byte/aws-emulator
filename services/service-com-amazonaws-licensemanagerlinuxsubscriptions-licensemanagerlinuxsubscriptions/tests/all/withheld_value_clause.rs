// SPDX-License-Identifier: CC0-1.0

//! The VALUE half of a refusal clause for a member whose value this service WITHHOLDS,
//! over the real wire path: every call goes through the router's `dispatch`, so what is
//! asserted is the status line, the wire error code and the message an SDK client reads.
//!
//! The rule: a clause of this service's modelled `ValidationException` envelope states NO
//! value half for a member the model marks `@sensitive` — such a value is one the service
//! never discloses, so the clause names the member and the requirement and states neither
//! the submitted value nor the validating walk's own summary of it (`<n> entries` for a
//! map, `<n> items` for a list). `Value null` is NOT that clause: it is what the framework
//! writes for a member the request did not carry at all, which is a different fact about
//! the request and stays as it is.
//!
//! This service's `@sensitive` input members are the tag selections
//! (`smithy_query(query="shape",shape="Tags")` and the same for `TagKeyList` both report
//! `"sensitive": true`), and the envelope is the refusal a tag selection takes when it is
//! not the FIRST thing the walk found wrong: the tagging surface's own size refusal
//! (`tag_selection_limit.rs`) answers a request whose only offending value is the
//! selection, so the envelope is reached by a request that is invalid in two places at
//! once. `RegisterSubscriptionProvider` is the operation that can be: its input declares
//! constrained non-sensitive members before the tag map
//! (`SubscriptionProviderSource`, an enum; `SecretArn`, a `@pattern`; then `Tags`,
//! `@length 0..50`).
//!
//! The table spans what the rule generalises over rather than one request:
//!
//! * WHICH other member is invalid, and so which clause precedes the withheld one: the
//!   enum, the `@pattern`, and both at once;
//! * the SIZE of the selection past the bound — one past it and well past it — since the
//!   withheld half is about the member and not about how far past the bound it sits;
//! * the FORM of the keys and values it carries, including a key spelling a collection
//!   step, since none of it may reach the response;
//! * the BOUNDARY of the rule: a selection WITHIN the bound states no clause at all, a
//!   member the request did not carry keeps its `Value null`, and the non-sensitive
//!   clause of the same envelope still quotes the value it refused.

use serde_json::{json, Map, Value};
use smithy_server_runtime::{Violation, ViolationKind};

use crate::harness::{
    harness, percent_encode, provider_arn_for, register, seed_provider, send, stored_provider_count,
    Reply, ACCOUNT, RED_HAT, REGION,
};

/// The most tags one request may select: the `@length` maximum of every member a tag
/// selection travels in (`smithy_query(query="operation",
/// operation="RegisterSubscriptionProvider")` reports `Tags` as `length {min: 0, max: 50}`).
const MAX_TAG_SELECTION: i64 = 50;

/// The member path a tag MAP is reported at, as the walk spells a member (lowerCamel), for
/// `RegisterSubscriptionProvider`'s `Tags` as much as for `TagResource`'s `tags`.
const TAG_MAP_MEMBER: &str = "tags";

/// A `SecretArn` outside the modelled `@pattern`, and the member it sits at: a
/// non-sensitive value, so the envelope quotes it.
const BAD_SECRET_ARN: &str = "not-an-arn";
const SECRET_ARN_MEMBER: &str = "secretArn";

/// A `SubscriptionProviderSource` outside the modelled value set (`one of: RedHat`), and
/// the member it sits at.
const BAD_SOURCE: &str = "Ubuntu";
const SOURCE_MEMBER: &str = "subscriptionProviderSource";

/// The prefix of every generated tag key and value, so an assertion can check that no part
/// of the withheld selection reaches the response.
const TAG_TEXT: &str = "withheld-tag";

/// A Secrets Manager ARN satisfying the modelled `SecretArn` pattern, for the rows whose
/// secret is well-formed.
fn good_secret_arn(label: &str) -> String {
    format!("arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:rhel-token-{label}")
}

/// `count` distinct tag pairs, as the JSON map a registration carries.
///
/// One key per row shape spells a collection STEP (`<key>.member`) and one is digits only,
/// because the walk spells a map entry's path with the caller's own key: neither may reach
/// the response through the withheld clause.
fn tag_map(count: usize) -> Value {
    // The two shaped keys are added only where there is room for them, so a row naming one
    // pair carries one pair.
    let shaped: usize = if count >= 2 { 2 } else { 0 };
    let mut map: Map<String, Value> = (0..count - shaped)
        .map(|index| {
            (
                format!("{TAG_TEXT}-key-{index:03}"),
                Value::String(format!("{TAG_TEXT}-value-{index:03}")),
            )
        })
        .collect();
    if shaped == 2 {
        map.insert(
            format!("{TAG_TEXT}.1.member"),
            Value::String(format!("{TAG_TEXT}-step")),
        );
        map.insert(
            "2024".to_string(),
            Value::String(format!("{TAG_TEXT}-digits")),
        );
    }
    assert_eq!(
        map.len(),
        count,
        "a row asking for {count} tag pairs must carry {count} of them"
    );
    Value::Object(map)
}

/// The clause a withheld member's `@length` violation states, built from the SHARED drop of
/// the value half (`service_common::validation_message::valueless_clause`) rather than
/// transcribed here — so this suite fails if the service's formatter ever grows a second
/// spelling of a clause that states no value.
fn expected_withheld_clause(member: &str, max: i64) -> String {
    service_common::validation_message::valueless_clause(&Violation {
        path: member.to_string(),
        kind: ViolationKind::MaxLength(max),
        value: None,
        sensitive: false,
    })
    .expect("the shared drop states the clause of a violation carrying no value")
}

/// One request that is invalid in two places at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OtherOffender {
    /// The `@pattern`-constrained `SecretArn`.
    Secret,
    /// The enum-constrained `SubscriptionProviderSource`.
    Source,
    /// Both of them, so the withheld clause is the third of three.
    Both,
}

impl OtherOffender {
    /// The member paths this row makes invalid beside the tag map, in walk order.
    fn members(self) -> &'static [&'static str] {
        match self {
            Self::Secret => &[SECRET_ARN_MEMBER],
            Self::Source => &[SOURCE_MEMBER],
            Self::Both => &[SOURCE_MEMBER, SECRET_ARN_MEMBER],
        }
    }

    /// The values those members carry, which the envelope must quote back: they are not
    /// withheld.
    fn quoted_values(self) -> &'static [&'static str] {
        match self {
            Self::Secret => &[BAD_SECRET_ARN],
            Self::Source => &[BAD_SOURCE],
            Self::Both => &[BAD_SOURCE, BAD_SECRET_ARN],
        }
    }

    /// The registration body this row sends, carrying `tags` tag pairs.
    fn body(self, label: &str, tags: usize) -> Value {
        let source = match self {
            Self::Secret => RED_HAT,
            Self::Source | Self::Both => BAD_SOURCE,
        };
        let secret = match self {
            Self::Source => good_secret_arn(label),
            Self::Secret | Self::Both => BAD_SECRET_ARN.to_string(),
        };
        json!({
            "SubscriptionProviderSource": source,
            "SecretArn": secret,
            "Tags": tag_map(tags),
        })
    }
}

/// Assert the envelope `reply` carries states the withheld clause for `tags` and nothing of
/// the selection it refused.
fn assert_withheld(reply: &Reply, case: &str, tags: usize) {
    reply.error(case, 400, "ValidationException");
    let message = reply.message();
    let withheld = expected_withheld_clause(TAG_MAP_MEMBER, MAX_TAG_SELECTION);
    assert!(
        message.contains(&withheld),
        "case {case:?}: expected the clause {withheld:?}, got {message:?}"
    );
    // The `null` of a member the request did not carry is not the clause of a value it
    // carried and this service withholds.
    let claimed_absent = format!("Value null at '{TAG_MAP_MEMBER}'");
    assert!(
        !message.contains(&claimed_absent),
        "case {case:?}: a selection the request carried must not be reported as \
         {claimed_absent:?}, got {message:?}"
    );
    // Nor the walk's own summary of it, nor any key or value out of it.
    for disclosed in [
        format!("{tags} entries"),
        format!("{tags} items"),
        TAG_TEXT.to_string(),
    ] {
        assert!(
            !message.contains(&disclosed),
            "case {case:?}: the refusal must state nothing of the withheld selection, got \
             {disclosed:?} in {message:?}"
        );
    }
}

/// The rule: the clause for a tag selection the walk refused states the member and the
/// requirement with no value half, whichever other member is invalid beside it, however far
/// past the bound the selection sits and whatever it carries — while the clauses of the
/// non-sensitive members in the same envelope still quote the values they refused.
#[tokio::test]
async fn a_withheld_tag_selection_is_stated_with_no_value_half() {
    let h = harness();
    let over_the_bound = [
        usize::try_from(MAX_TAG_SELECTION).expect("the modelled maximum is a count") + 1,
        60,
        120,
    ];
    for tags in over_the_bound {
        for other in [
            OtherOffender::Secret,
            OtherOffender::Source,
            OtherOffender::Both,
        ] {
            let case = format!("{tags} tags with {other:?} invalid");
            let body = other.body(&format!("{tags}-{other:?}"), tags);
            let reply = register(&h, &body).await;
            assert_withheld(&reply, &case, tags);

            let message = reply.message().to_string();
            // One clause per offending member, the withheld one included, and the count the
            // envelope states is that number.
            let clauses = other.members().len() + 1;
            let opening = format!("{clauses} validation errors detected: ");
            assert!(
                message.starts_with(&opening),
                "case {case:?}: expected the envelope {opening:?}, got {message:?}"
            );
            // The other half of the rule: a member whose value this service does NOT
            // withhold keeps the value half it carried, in the same envelope.
            for (member, value) in other.members().iter().zip(other.quoted_values()) {
                let quoted = format!("Value '{value}' at '{member}' failed to satisfy constraint: ");
                assert!(
                    message.contains(&quoted),
                    "case {case:?}: expected the clause {quoted:?}, got {message:?}"
                );
            }
            assert_eq!(
                stored_provider_count(&h),
                0,
                "case {case:?}: a refused registration must register nothing"
            );
        }
    }
}

/// The BOUNDARY of the rule, over the wire: a tag selection WITHIN the modelled bound is no
/// violation at all, so the envelope of a request whose other member is invalid states that
/// member alone — the withheld clause appears because the selection broke a constraint, not
/// because the request carried one.
#[tokio::test]
async fn a_selection_within_the_bound_states_no_clause_of_its_own() {
    let h = harness();
    let within = [
        0_usize,
        1,
        usize::try_from(MAX_TAG_SELECTION).expect("the modelled maximum is a count"),
    ];
    for tags in within {
        let case = format!("{tags} tags with an invalid secret");
        let body = OtherOffender::Secret.body(&format!("within-{tags}"), tags);
        let reply = register(&h, &body).await;
        reply.error(&case, 400, "ValidationException");
        let message = reply.message();
        let expected = format!(
            "1 validation error detected: Value '{BAD_SECRET_ARN}' at '{SECRET_ARN_MEMBER}' \
             failed to satisfy constraint: "
        );
        assert!(
            message.starts_with(&expected),
            "case {case:?}: expected the envelope {expected:?}, got {message:?}"
        );
        assert!(
            !message.contains(&format!("at '{TAG_MAP_MEMBER}'")),
            "case {case:?}: a selection within the bound states no clause, got {message:?}"
        );
        assert_eq!(
            stored_provider_count(&h),
            0,
            "case {case:?}: a refused registration must register nothing"
        );
    }
}

/// The other boundary: a withheld member the request did not carry AT ALL keeps the `null`
/// the framework writes for an absent member, because that reports what nobody sent rather
/// than anything about a value the request carried.
///
/// `tag_api_refusal_code.rs` owns which code that refusal takes; what this row adds is that
/// the value half of its clause is unchanged by the withholding rule.
#[tokio::test]
async fn an_absent_withheld_member_keeps_the_null_of_an_absent_member() {
    let h = harness();
    let arn = seed_provider(
        &h,
        "00000000-0000-4000-8000-0000000000aa",
        &good_secret_arn("absent-member"),
        &[("owner", "platform")],
    );
    // Inside the label's grammar, addressing nothing: the refusal of an absent member is
    // settled before the ARN is resolved, so both rows answer the same clause.
    let unregistered = provider_arn_for("00000000-0000-4000-8000-0000000000bb");
    for (case, target) in [
        ("a registered provider", arn.as_str()),
        ("an unregistered provider", unregistered.as_str()),
    ] {
        let reply = send(
            &h,
            "PUT",
            REGION,
            &format!("/tags/{}", percent_encode(target)),
            Some(&json!({})),
        )
        .await;
        reply.error(case, 400, "ValidationException");
        let message = reply.message();
        let expected = format!(
            "1 validation error detected: Value null at '{TAG_MAP_MEMBER}' failed to satisfy \
             constraint: Member must not be null"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}
