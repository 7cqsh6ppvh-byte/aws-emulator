// SPDX-License-Identifier: CC0-1.0

//! A filter policy `cidr` operand that READS as a CIDR block is judged by the MASK-BITS
//! rule, not by the reader's grammar — driven end-to-end over the awsQuery wire.
//!
//! The RULE asserted here: "IP address matching" matches an address against a BLOCK
//! (Amazon SNS Developer Guide, "Amazon SNS subscription filter policy"), so a `cidr`
//! operand whose address and mask are both well formed is held to a rule about what it
//! MEANS: its mask bits have to stay below the width of its own address family, or the
//! write is refused `400` / `InvalidParameter` (the modelled `InvalidParameterException`,
//! `smithy_query(query="operation",operation="Subscribe,SetSubscriptionAttributes")` —
//! neither operation has a `FilterPolicy` member, the document arriving in `Subscribe`'s
//! `Attributes` map and by name on `SetSubscriptionAttributes`) with that rule as the
//! whole reason: `<family> mask bits must be < <width>`, carrying neither the property
//! name a reader diagnostic prefixes nor a `[Source: …]` position, there being no
//! character the reader stopped on. Only the member the document arrived in frames it.
//! An operand that is NOT an address with a mask at all stays a reader grammar fault,
//! with its own sentence and its position; a mask that leaves more than one address is
//! accepted and round-trips.
//!
//! The rows differ along what the rule generalises over: the address family (and so the
//! bound and the width the sentence names), the address the mask covers (the lowest, the
//! highest, a documentation address, a link-local one), where in the document the
//! condition sits (a bare property, one of several conditions, a nested policy, a `$or`
//! branch), the write path the document arrived through, and both sides of each family's
//! bound plus the length one past it. Which addresses an accepted narrow block then
//! DELIVERS to is asserted in `filter_policy_delivery`.

use super::filter_policy_grammar_refusals::{reader_sentence, set_policy, stored_policy};
use super::topics_subscriptions_publish::{Answer, Sns};
use super::validation_rules::subscribe_queue;

/// The status and awsQuery code SNS refuses a filter policy it would not apply with.
const REFUSAL_STATUS: u16 = 400;
const REFUSAL_CODE: &str = "InvalidParameter";

/// The sentence the reader states for an operand that is no CIDR block at all, as it
/// stands under the property `source` these documents write.
const GRAMMAR_REASON: &str = "source: cidr takes an IPv4 or IPv6 CIDR block";

/// The policy a subscription of this suite holds before each refused write, so a refusal
/// is seen to leave the stored policy standing: a block one bit WIDER than the IPv4
/// bound, which is the narrowest block the operand takes.
const HELD: &str = r#"{"source":[{"cidr":"192.168.40.6/31"}]}"#;

/// The queue the control subscription of a suite's topic delivers to.
const CONTROL_QUEUE: &str = "arn:aws:sqs:us-east-1:000000000000:mask-bits-control";

/// One row of either refusal table: the case, the policy document, and the whole reason
/// the service states for it.
type Row<'a> = (&'a str, &'a str, String);

/// A policy whose `source` property matches the single block `operand`.
fn policy_of(operand: &str) -> String {
    format!(r#"{{"source":[{{"cidr":"{operand}"}}]}}"#)
}

/// Assert that `answer` refuses a filter-policy write with `message`, and that it states
/// NOTHING else: no reader position, and no sentence about the operand's grammar.
fn assert_refusal(case: &str, path: &str, answer: &Answer, message: &str) {
    assert_eq!(
        answer.status, REFUSAL_STATUS,
        "case {case:?}: {path} expected HTTP {REFUSAL_STATUS}, got {} / {}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.code(),
        REFUSAL_CODE,
        "case {case:?}: {path} expected the {REFUSAL_CODE} code, got {}",
        answer.body
    );
    let stated = answer.element("Message").unwrap_or_default();
    assert_eq!(
        stated, message,
        "case {case:?}: {path} expected {message:?}, got {stated:?}"
    );
}

/// The ARNs the topic lists subscriptions under.
async fn listed(sns: &Sns, topic: &str) -> Vec<String> {
    sns.call("ListSubscriptionsByTopic", &[("TopicArn", topic)])
        .await
        .elements("SubscriptionArn")
}

/// A topic with one control subscription holding [`HELD`]: the topic ARN and the
/// subscription's.
async fn given_subscription(sns: &Sns, name: &str) -> (String, String) {
    let topic = sns.topic(name).await;
    let subscribed = subscribe_queue(
        sns,
        &topic,
        CONTROL_QUEUE,
        &[("RawMessageDelivery", "true")],
    )
    .await;
    let arn = subscribed
        .element("SubscriptionArn")
        .unwrap_or_else(|| panic!("setup: no SubscriptionArn in {}", subscribed.body));
    let stored = set_policy(sns, &arn, HELD).await;
    assert_eq!(
        stored.status, 200,
        "setup: the policy the refusals are judged against must be stored, got {} / {}",
        stored.status, stored.body
    );
    (topic, arn)
}

/// Drive `policy` through BOTH write paths and assert each refuses it with `reason`,
/// leaving nothing behind: the topic still lists the control subscription alone, and the
/// subscription still reads back the policy it held.
async fn assert_refused_on_both_paths(
    sns: &Sns,
    topic: &str,
    control: &str,
    index: usize,
    case: &str,
    policy: &str,
    reason: &str,
) {
    // Given the attribute BY NAME, the reason is the whole sentence after the opening
    // clause: the name is the whole input, so there is no member to name.
    let by_name = set_policy(sns, control, policy).await;
    assert_refusal(
        case,
        "SetSubscriptionAttributes",
        &by_name,
        &format!("Invalid parameter: FilterPolicy: {reason}"),
    );
    let held = stored_policy(sns, control).await;
    assert_eq!(
        held.as_deref(),
        Some(HELD),
        "case {case:?}: a refused write must leave the stored policy as it was, got \
         {held:?}"
    );

    // Carried in the `Attributes` MAP, the same reason is framed by that member: it is
    // the member a caller of `Subscribe` has to change.
    let through_the_map = subscribe_queue(
        sns,
        topic,
        &format!("arn:aws:sqs:us-east-1:000000000000:mask-bits-queue-{index:02}"),
        &[("RawMessageDelivery", "true"), ("FilterPolicy", policy)],
    )
    .await;
    assert_refusal(
        case,
        "Subscribe",
        &through_the_map,
        &format!("Invalid parameter: Attributes Reason: FilterPolicy: {reason}"),
    );
    let subscriptions = listed(sns, topic).await;
    assert_eq!(
        subscriptions,
        vec![control.to_string()],
        "case {case:?}: a refused Subscribe must leave no subscription behind, got \
         {subscriptions:?}"
    );
}

/// RULE: a `cidr` operand whose mask covers the whole address is refused with the
/// mask-bits rule for its own address family, on either write path, and the refusal
/// leaves nothing behind.
#[tokio::test]
async fn a_cidr_operand_whose_mask_covers_the_whole_address_states_the_mask_bits_rule() {
    // The bound is the width of the address family, so the sentence names that family
    // and that width: 32 bits for IPv4, 128 for IPv6.
    let ipv4 = "IPv4 mask bits must be < 32".to_string();
    let ipv6 = "IPv6 mask bits must be < 128".to_string();

    let rows: &[Row<'_>] = &[
        (
            "a bare property's only condition",
            r#"{"source":[{"cidr":"10.0.0.1/32"}]}"#,
            ipv4.clone(),
        ),
        (
            "the lowest address of the family",
            r#"{"source":[{"cidr":"0.0.0.0/32"}]}"#,
            ipv4.clone(),
        ),
        (
            "the highest address of the family",
            r#"{"source":[{"cidr":"255.255.255.255/32"}]}"#,
            ipv4.clone(),
        ),
        (
            // The sentence carries no property name, so a condition under ANOTHER
            // property states the identical reason.
            "a condition under another property name",
            r#"{"origin":[{"cidr":"203.0.113.9/32"}]}"#,
            ipv4.clone(),
        ),
        (
            "the second condition of a property's list",
            r#"{"source":[{"cidr":"10.0.0.0/24"},{"cidr":"198.51.100.4/32"}]}"#,
            ipv4.clone(),
        ),
        (
            "a condition inside a nested policy",
            r#"{"detail":{"source":[{"cidr":"192.0.2.33/32"}]}}"#,
            ipv4.clone(),
        ),
        (
            "a condition inside one branch of the $or relationship",
            r#"{"$or":[{"kind":["alert"]},{"source":[{"cidr":"192.0.2.44/32"}]}]}"#,
            ipv4.clone(),
        ),
        (
            "an IPv6 documentation address",
            r#"{"source":[{"cidr":"2001:db8::1/128"}]}"#,
            ipv6.clone(),
        ),
        (
            "the lowest address of the IPv6 family",
            r#"{"source":[{"cidr":"::/128"}]}"#,
            ipv6.clone(),
        ),
        (
            "an IPv6 link-local address",
            r#"{"source":[{"cidr":"fe80::1/128"}]}"#,
            ipv6.clone(),
        ),
    ];

    let sns = Sns::new();
    let (topic, control) = given_subscription(&sns, "cidr-mask-bits").await;
    for (index, (case, policy, reason)) in rows.iter().enumerate() {
        assert_refused_on_both_paths(
            &sns, &topic, &control, index, case, policy, reason,
        )
        .await;
        // The rule is a SEMANTIC one, so the reason states it alone: no position in the
        // document, and nothing about the operand's grammar.
        let stated = set_policy(&sns, &control, policy)
            .await
            .element("Message")
            .unwrap_or_default();
        assert!(
            !stated.contains("[Source:"),
            "case {case:?}: the reason must report no parse position, got {stated:?}"
        );
        assert!(
            !stated.contains("cidr takes"),
            "case {case:?}: the reason must not state the grammar rule, got {stated:?}"
        );
    }
}

/// RULE: the bound is the width of the operand's own address family — one bit wider is
/// accepted and round-trips, the width itself breaks the mask-bits rule, and a mask past
/// the width is no CIDR block at all and keeps the reader's own sentence and position.
#[tokio::test]
async fn the_mask_bits_bound_is_the_width_of_the_operands_own_address_family() {
    // (the family as the sentence names it, an address of it, the family's width in
    // bits — IPv4 addresses are 32 bits wide and IPv6 addresses 128)
    let families: &[(&str, &str, u8)] = &[("IPv4", "10.0.0.0", 32), ("IPv6", "2001:db8::", 128)];

    let sns = Sns::new();
    let (_, control) = given_subscription(&sns, "cidr-mask-bits-bounds").await;
    for (family, address, width) in families {
        // One bit wider than the bound: the narrowest block the operand takes, which is
        // accepted and reads back exactly as it was written.
        let accepted = policy_of(&format!("{address}/{}", width - 1));
        let case = format!("{family} at one bit wider than its bound");
        let answer = set_policy(&sns, &control, &accepted).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the narrowest block the operand takes must be accepted, got \
             {} / {}",
            answer.status, answer.body
        );
        let held = stored_policy(&sns, &control).await;
        assert_eq!(
            held.as_deref(),
            Some(accepted.as_str()),
            "case {case:?}: the accepted policy must read back as it was written, got \
             {held:?}"
        );

        // The bound itself: a mask as wide as the address names one host rather than a
        // network, which is the mask-bits rule.
        let at_the_bound = policy_of(&format!("{address}/{width}"));
        let case = format!("{family} at its bound");
        let answer = set_policy(&sns, &control, &at_the_bound).await;
        assert_refusal(
            &case,
            "SetSubscriptionAttributes",
            &answer,
            &format!("Invalid parameter: FilterPolicy: {family} mask bits must be < {width}"),
        );

        // One past the width: an operand the reader cannot make a block of at all, which
        // keeps its own sentence and the position it stopped at.
        let operand = format!("{address}/{}", width + 1);
        let past_the_width = policy_of(&operand);
        let case = format!("{family} one bit past its width");
        let answer = set_policy(&sns, &control, &past_the_width).await;
        assert_refusal(
            &case,
            "SetSubscriptionAttributes",
            &answer,
            &format!(
                "Invalid parameter: FilterPolicy: {}",
                reader_sentence(&past_the_width, GRAMMAR_REASON, &format!("\"{operand}\""))
            ),
        );

        // Neither refusal disturbed the accepted policy.
        let held = stored_policy(&sns, &control).await;
        assert_eq!(
            held.as_deref(),
            Some(accepted.as_str()),
            "case {case:?}: the refusals must leave the stored policy standing, got \
             {held:?}"
        );
    }
}

/// RULE: an operand that is not an address with a mask at all is a fault in how the
/// condition READS, so it keeps the reader's own sentence and the position in the
/// document the reader stopped at — the mask-bits rule is for operands that do read as a
/// block.
#[tokio::test]
async fn a_cidr_operand_that_is_no_block_at_all_keeps_the_readers_own_sentence() {
    // (case, the operand as it is written in the document, the node the reader stopped
    // on)
    let rows: &[(&str, &str, &str)] = &[
        (
            "a value that names no address",
            r#"{"source":[{"cidr":"not-an-address"}]}"#,
            r#""not-an-address""#,
        ),
        (
            "an address with no mask",
            r#"{"source":[{"cidr":"10.0.0.0"}]}"#,
            r#""10.0.0.0""#,
        ),
        (
            "a mask that is not a number",
            r#"{"source":[{"cidr":"10.0.0.0/eight"}]}"#,
            r#""10.0.0.0/eight""#,
        ),
        (
            "an operand with nothing in it",
            r#"{"source":[{"cidr":""}]}"#,
            r#""""#,
        ),
        (
            "an operand that is not a string",
            r#"{"source":[{"cidr":7}]}"#,
            "7",
        ),
    ];

    let sns = Sns::new();
    let (topic, control) = given_subscription(&sns, "cidr-grammar-controls").await;
    for (index, (case, policy, node)) in rows.iter().enumerate() {
        let reason = reader_sentence(policy, GRAMMAR_REASON, node);
        assert_refused_on_both_paths(
            &sns, &topic, &control, index, case, policy, &reason,
        )
        .await;
    }
}
