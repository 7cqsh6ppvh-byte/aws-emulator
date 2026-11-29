// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the replayable window a topic with a message archive reports,
//! and for the replay a subscription of such a topic may be configured with.
//!
//! Every call goes over the wire through the router the emulator serves in production, so
//! nothing but persisted state carries information between calls.
//!
//! The rules under test:
//!
//! * a topic that holds an `ArchivePolicy` also reports `BeginningArchiveTime` — "the
//!   earliest starting point at which a message in the topic's archive can be replayed
//!   from. This point in time is based on the configured message retention period set by
//!   the topic's message archiving policy" (`GetTopicAttributesResponse$Attributes` doc) —
//!   and a topic that archives nothing reports no such point;
//! * an `ArchivePolicy` states the retention period of the archive it configures, so a
//!   document whose `MessageRetentionPeriod` is no whole count of days inside the published
//!   range is refused and the topic keeps the policy it held;
//! * a `ReplayPolicy` names a window of that archive, so it is refused on a subscription
//!   of a topic that holds no archive policy, and refused when it names a window SNS
//!   cannot read — a member of the window missing, a point type it does not define, or a
//!   point that is no point of that kind — in which case no subscription is created.
//!
//! The rows differ along what the rules generalise over: the retention period the policy
//! states (both published bounds, the forms a count of days can be written in and the forms
//! that are none), which call configured the archive, whether the archive policy was added,
//! kept or removed, which member of the replay policy names no readable point, and which
//! call wrote the replay policy.

use service_com_amazonaws_sns_amazonsimplenotificationservice::state::REPLAY_WITHOUT_ARCHIVE_REFUSAL;

use super::topics_subscriptions_publish::{attribute_map, Sns};

/// The attribute the archive window is reported under.
const BEGINNING: &str = "BeginningArchiveTime";

/// A replay policy, as the `ReplayPolicy` attribute carries one: the window of the
/// archive to redeliver from.
const REPLAY_POLICY: &str = r#"{"PointType":"Timestamp","StartingPoint":"2026-01-01T00:00:00Z"}"#;

/// An archive policy stating `days` of retention. The member is
/// `MessageRetentionPeriod`, "the configured message retention period set by the topic's
/// message archiving policy" (`GetTopicAttributesResponse$Attributes` doc), stated in
/// days.
fn archive_policy(days: &str) -> String {
    format!(r#"{{"MessageRetentionPeriod":"{days}"}}"#)
}

/// `GetTopicAttributes` for one topic, as a map.
async fn attributes(
    sns: &Sns,
    topic: &str,
) -> std::collections::HashMap<String, String> {
    let answer = sns
        .call("GetTopicAttributes", &[("TopicArn", topic)])
        .await;
    assert_eq!(
        answer.status, 200,
        "GetTopicAttributes expected 200, got {} / {}",
        answer.status, answer.body
    );
    attribute_map(&answer)
}

/// Write one topic attribute, answering the call's status and message.
async fn set_topic_attribute(
    sns: &Sns,
    topic: &str,
    name: &str,
    value: &str,
) -> (u16, String) {
    let answer = sns
        .call(
            "SetTopicAttributes",
            &[
                ("TopicArn", topic),
                ("AttributeName", name),
                ("AttributeValue", value),
            ],
        )
        .await;
    (answer.status, answer.body)
}

/// The instant `value` names, as seconds since the epoch, when it is the RFC 3339 instant
/// SNS reports a timestamp attribute as.
fn epoch_seconds(case: &str, value: &str) -> f64 {
    let parsed = ::aws_smithy_types::DateTime::from_str(
        value,
        ::aws_smithy_types::date_time::Format::DateTime,
    )
    .unwrap_or_else(|error| {
        panic!("case {case:?}: {BEGINNING} must be an RFC 3339 instant, got {value:?} ({error})")
    });
    parsed.as_secs_f64()
}

/// Now, as seconds since the epoch.
fn now_seconds() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64()
}

/// A topic that archives its messages reports where its replayable window starts; one
/// that archives nothing reports no such point, and a read reports the same document
/// twice.
#[tokio::test]
async fn an_archiving_topic_reports_where_its_replayable_window_starts() {
    let sns = Sns::new();
    // The retention period in days, on each published bound of the member's range (1 to
    // 365 days, SNS Developer Guide "Message archiving and replay") and inside it.
    let cases: &[(&str, &str)] = &[
        ("one day, the shortest retention", "1"),
        ("thirty days", "30"),
        ("three hundred and sixty five days, the longest retention", "365"),
    ];

    for (index, (case, days)) in cases.iter().enumerate() {
        let name = format!("archive-{index:02}.fifo");
        let before = now_seconds();
        let answer = sns
            .call(
                "CreateTopic",
                &[
                    ("Name", &name),
                    ("Attributes.entry.1.key", "FifoTopic"),
                    ("Attributes.entry.1.value", "true"),
                    ("Attributes.entry.2.key", "ArchivePolicy"),
                    ("Attributes.entry.2.value", &archive_policy(days)),
                ],
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: CreateTopic expected 200, got {} / {}",
            answer.status, answer.body
        );
        let topic = answer
            .element("TopicArn")
            .unwrap_or_else(|| panic!("case {case:?}: no TopicArn in {}", answer.body));

        let held = attributes(&sns, &topic).await;
        let reported = held
            .get(BEGINNING)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: no {BEGINNING} in {held:?}"));
        // Nothing older than the moment archiving came into force is in the archive, so
        // for a topic that has just been created that moment IS where the window starts,
        // whatever the retention period.
        let window = epoch_seconds(case, &reported);
        assert!(
            window >= before - 1.0 && window <= now_seconds() + 1.0,
            "case {case:?}: the window must start when archiving came into force, got \
             {reported:?} outside [{before}, {}]",
            now_seconds()
        );
        // A read reports the same document twice: it is reporting, not configuring.
        let again = attributes(&sns, &topic).await;
        assert_eq!(
            again.get(BEGINNING),
            held.get(BEGINNING),
            "case {case:?}: two reads must report one window, got {again:?} after {held:?}"
        );
    }

    // A topic with no archive policy reports no window; one given a policy afterwards
    // reports one; one whose policy is removed reports none again.
    let topic = sns.topic("archive-lifecycle.fifo").await;
    let held = attributes(&sns, &topic).await;
    assert_eq!(
        held.get(BEGINNING),
        None,
        "a topic that archives nothing has no replayable window, got {held:?}"
    );

    let (status, body) = set_topic_attribute(&sns, &topic, "ArchivePolicy", &archive_policy("7")).await;
    assert_eq!(
        status, 200,
        "SetTopicAttributes expected 200, got {status} / {body}"
    );
    let held = attributes(&sns, &topic).await;
    assert!(
        held.contains_key(BEGINNING),
        "a topic given an archive policy reports where its window starts, got {held:?}"
    );

    // An empty value removes the policy, and with it the window.
    let (status, body) = set_topic_attribute(&sns, &topic, "ArchivePolicy", "").await;
    assert_eq!(
        status, 200,
        "removing the archive policy expected 200, got {status} / {body}"
    );
    let held = attributes(&sns, &topic).await;
    assert_eq!(
        held.get("ArchivePolicy"),
        None,
        "a removed archive policy must not be reported, got {held:?}"
    );
    assert_eq!(
        held.get(BEGINNING),
        None,
        "a topic that archives nothing again has no window, got {held:?}"
    );
}

/// A `ReplayPolicy` names a window of the TOPIC's message archive, so it is accepted on a
/// subscription of an archiving topic and refused — with SNS's own sentence — on a
/// subscription of a topic that archives nothing, by whichever call wrote it.
#[tokio::test]
async fn a_replay_policy_needs_a_topic_that_archives_its_messages() {
    let sns = Sns::new();
    let archiving = {
        let answer = sns
            .call(
                "CreateTopic",
                &[
                    ("Name", "replay-archiving.fifo"),
                    ("Attributes.entry.1.key", "FifoTopic"),
                    ("Attributes.entry.1.value", "true"),
                    ("Attributes.entry.2.key", "ArchivePolicy"),
                    ("Attributes.entry.2.value", &archive_policy("1")),
                ],
            )
            .await;
        answer
            .element("TopicArn")
            .unwrap_or_else(|| panic!("no TopicArn in {}", answer.body))
    };
    let plain = sns.topic("replay-plain.fifo").await;

    // (case, the topic, whether the write is accepted)
    let cases: &[(&str, &str, bool)] = &[
        ("a topic with an archive policy", &archiving, true),
        ("a topic with none", &plain, false),
    ];

    for (index, (case, topic, accepted)) in cases.iter().enumerate() {
        let endpoint = format!("arn:aws:sqs:us-east-1:000000000000:replay-queue-{index:02}");
        // Written by `Subscribe`…
        let answer = sns
            .call(
                "Subscribe",
                &[
                    ("TopicArn", topic),
                    ("Protocol", "sqs"),
                    ("Endpoint", &endpoint),
                    ("Attributes.entry.1.key", "ReplayPolicy"),
                    ("Attributes.entry.1.value", REPLAY_POLICY),
                ],
            )
            .await;
        let expected_status = if *accepted { 200 } else { 400 };
        assert_eq!(
            answer.status, expected_status,
            "case {case:?}: Subscribe expected {expected_status}, got {} / {}",
            answer.status, answer.body
        );
        if !*accepted {
            assert_eq!(
                answer.code(),
                "InvalidParameter",
                "case {case:?}: expected the InvalidParameter code, got {}",
                answer.body
            );
            assert_eq!(
                answer.element("Message").as_deref(),
                Some(REPLAY_WITHOUT_ARCHIVE_REFUSAL),
                "case {case:?}: unexpected sentence in {}",
                answer.body
            );
        }

        // …and by `SetSubscriptionAttributes`, on a subscription of the same topic that
        // carried no policy: the same rule, the same sentence.
        let bare = format!("arn:aws:sqs:us-east-1:000000000000:replay-bare-{index:02}");
        let subscribed = sns
            .call(
                "Subscribe",
                &[
                    ("TopicArn", topic),
                    ("Protocol", "sqs"),
                    ("Endpoint", &bare),
                ],
            )
            .await;
        let arn = subscribed
            .element("SubscriptionArn")
            .unwrap_or_else(|| panic!("case {case:?}: no SubscriptionArn in {}", subscribed.body));
        let written = sns
            .call(
                "SetSubscriptionAttributes",
                &[
                    ("SubscriptionArn", &arn),
                    ("AttributeName", "ReplayPolicy"),
                    ("AttributeValue", REPLAY_POLICY),
                ],
            )
            .await;
        assert_eq!(
            written.status, expected_status,
            "case {case:?}: SetSubscriptionAttributes expected {expected_status}, got {} / {}",
            written.status, written.body
        );
        if !*accepted {
            assert_eq!(
                written.element("Message").as_deref(),
                Some(REPLAY_WITHOUT_ARCHIVE_REFUSAL),
                "case {case:?}: unexpected sentence in {}",
                written.body
            );
        }

        // Clearing the attribute is no configuration of a replay, so it is accepted
        // whatever the topic archives.
        let cleared = sns
            .call(
                "SetSubscriptionAttributes",
                &[
                    ("SubscriptionArn", &arn),
                    ("AttributeName", "ReplayPolicy"),
                    ("AttributeValue", ""),
                ],
            )
            .await;
        assert_eq!(
            cleared.status, 200,
            "case {case:?}: removing a replay policy expected 200, got {} / {}",
            cleared.status, cleared.body
        );
    }
}

/// The sentence SNS refuses an archive policy whose retention period is no period an
/// archive can keep with: it names the attribute and the member at fault, and nothing of
/// the value.
const INVALID_RETENTION_PERIOD: &str =
    "Invalid parameter: ArchivePolicy: MessageRetentionPeriod value is invalid";

/// The retention periods an archive policy may not state, each with the case it stands for
/// — what the rule generalises over: a count below the published range, one above it, a
/// count that is no whole number, text that is no number at all, and a document that states
/// no retention period at all.
///
/// The accepted side is the published range itself ("you can set the message retention
/// period to a value from 1 to 365 days", Amazon SNS Developer Guide, "Message archiving and
/// replay for FIFO topics"), which
/// [`an_archiving_topic_reports_where_its_replayable_window_starts`] drives on both bounds.
const REFUSED_RETENTION_PERIODS: &[(&str, &str)] = &[
    ("zero days, one below the range", r#"{"MessageRetentionPeriod":"0"}"#),
    (
        "one day past the range",
        r#"{"MessageRetentionPeriod":"366"}"#,
    ),
    (
        "far past the range",
        r#"{"MessageRetentionPeriod":"100000"}"#,
    ),
    (
        "a negative count",
        r#"{"MessageRetentionPeriod":"-1"}"#,
    ),
    (
        "a fraction of a day",
        r#"{"MessageRetentionPeriod":"1.5"}"#,
    ),
    (
        "text that is no number",
        r#"{"MessageRetentionPeriod":"abc"}"#,
    ),
    (
        "a count padded with blanks",
        r#"{"MessageRetentionPeriod":" 7 "}"#,
    ),
    (
        "a count written as a JSON number outside the range",
        r#"{"MessageRetentionPeriod":0}"#,
    ),
    (
        "a count that is no scalar at all",
        r#"{"MessageRetentionPeriod":["7"]}"#,
    ),
];

/// An `ArchivePolicy` whose `MessageRetentionPeriod` states no period an archive can keep
/// is refused — by whichever call carries it — and the topic keeps the policy it held, so a
/// later read still reports that policy and the window it implies.
#[tokio::test]
async fn an_archive_policy_outside_the_retention_range_is_refused_and_changes_nothing() {
    let sns = Sns::new();
    // The policy the topic is created with and must still hold after every refusal.
    let held = archive_policy("1");
    let answer = sns
        .call(
            "CreateTopic",
            &[
                ("Name", "archive-retention.fifo"),
                ("Attributes.entry.1.key", "FifoTopic"),
                ("Attributes.entry.1.value", "true"),
                ("Attributes.entry.2.key", "ArchivePolicy"),
                ("Attributes.entry.2.value", &held),
            ],
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "CreateTopic expected 200, got {} / {}",
        answer.status, answer.body
    );
    let topic = answer
        .element("TopicArn")
        .unwrap_or_else(|| panic!("no TopicArn in {}", answer.body));

    for (case, policy) in REFUSED_RETENTION_PERIODS {
        let answer = sns
            .call(
                "SetTopicAttributes",
                &[
                    ("TopicArn", &topic),
                    ("AttributeName", "ArchivePolicy"),
                    ("AttributeValue", policy),
                ],
            )
            .await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} / {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.code(),
            "InvalidParameter",
            "case {case:?}: expected the InvalidParameter code, got {}",
            answer.body
        );
        assert_eq!(
            answer.element("Message").as_deref(),
            Some(INVALID_RETENTION_PERIOD),
            "case {case:?}: unexpected sentence in {}",
            answer.body
        );
        // The refused write left the topic exactly as it was: the policy it held, and the
        // window that policy implies.
        let reported = attributes(&sns, &topic).await;
        assert_eq!(
            reported.get("ArchivePolicy").map(String::as_str),
            Some(held.as_str()),
            "case {case:?}: the topic must keep the policy it held, got {reported:?}"
        );
        assert!(
            reported.contains_key(BEGINNING),
            "case {case:?}: a topic that still archives still reports its window, got \
             {reported:?}"
        );

        // The SAME document through the call that CREATES a topic: one rule, one sentence,
        // and no topic is created.
        let creating = sns
            .call(
                "CreateTopic",
                &[
                    ("Name", "archive-retention-created.fifo"),
                    ("Attributes.entry.1.key", "FifoTopic"),
                    ("Attributes.entry.1.value", "true"),
                    ("Attributes.entry.2.key", "ArchivePolicy"),
                    ("Attributes.entry.2.value", policy),
                ],
            )
            .await;
        assert_eq!(
            creating.status, 400,
            "case {case:?}: CreateTopic expected HTTP 400, got {} / {}",
            creating.status, creating.body
        );
        assert_eq!(
            creating.element("Message").as_deref(),
            Some(INVALID_RETENTION_PERIOD),
            "case {case:?}: CreateTopic unexpected sentence in {}",
            creating.body
        );
    }

    // The accepted side, on the far bound of the published range and in the other form a
    // count of days is written in: the write lands and the topic reports it.
    for (case, accepted) in [
        ("the longest retention", archive_policy("365")),
        (
            "a count written as a JSON number",
            r#"{"MessageRetentionPeriod":30}"#.to_string(),
        ),
    ] {
        let answer = sns
            .call(
                "SetTopicAttributes",
                &[
                    ("TopicArn", &topic),
                    ("AttributeName", "ArchivePolicy"),
                    ("AttributeValue", &accepted),
                ],
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} / {}",
            answer.status, answer.body
        );
        let reported = attributes(&sns, &topic).await;
        assert_eq!(
            reported.get("ArchivePolicy").map(String::as_str),
            Some(accepted.as_str()),
            "case {case:?}: the accepted policy must be the one reported, got {reported:?}"
        );
    }

    // A document stating NO retention period is not a policy that cannot exist: it is the
    // policy a caller writes to stop archiving ("ArchivePolicy – The policy that sets the
    // retention period for messages stored in the message archive", the
    // `SetTopicAttributesInput$AttributeName` doc), so it is accepted and the topic's
    // archive is no longer active — there is no window to report.
    let (status, body) = set_topic_attribute(&sns, &topic, "ArchivePolicy", "{}").await;
    assert_eq!(
        status, 200,
        "an empty archive policy document stops the archiving, got {status} / {body}"
    );
    let reported = attributes(&sns, &topic).await;
    assert_eq!(
        reported.get("ArchivePolicy").map(String::as_str),
        Some("{}"),
        "the policy the write landed must be the one reported, got {reported:?}"
    );
    assert_eq!(
        reported.get(BEGINNING),
        None,
        "a topic whose archive is not active reports no window, got {reported:?}"
    );
}

/// The reason clause SNS refuses a replay policy naming a point type it does not define
/// The reason clause SNS refuses a replay policy whose window it cannot read with, for a
/// policy naming a point type it does not define. Fixed text: it names the attribute and
/// its member, and nothing of the value.
const INVALID_POINT_TYPE: &str = "ReplayPolicy: Invalid PointType";

/// The sibling reason for a document that leaves out a member a window is made of: fixed
/// text naming neither the member nor the value.
const MISSING_REQUIRED_MEMBER: &str = "ReplayPolicy: JSON is missing required fields";

/// The sibling reason for a point the policy STATES that is no point of the kind its point
/// type declares: fixed text around the member's own name.
fn invalid_point(point: &str) -> String {
    format!("ReplayPolicy: Invalid {point} value")
}

/// The replay policies naming a window SNS cannot read, each with the case it stands for
/// and the reason it is refused for — what the rule generalises over: which member of the
/// document is at fault, whether it is missing or merely unacceptable, a point type SNS
/// defines none for, the defined name in another case, an empty name, a member that is no
/// string, a starting point that is no instant, and an ending point that is none either
/// (the members a window is made of being judged before the values they carry).
fn refused_replay_policies() -> Vec<(&'static str, &'static str, String)> {
    vec![
        (
            "a point type SNS defines none",
            r#"{"PointType":"Offset","StartingPoint":"2026-01-01T00:00:00Z"}"#,
            INVALID_POINT_TYPE.to_string(),
        ),
        (
            "the defined point type in another case",
            r#"{"PointType":"timestamp","StartingPoint":"2026-01-01T00:00:00Z"}"#,
            INVALID_POINT_TYPE.to_string(),
        ),
        (
            "an empty point type",
            r#"{"PointType":"","StartingPoint":"2026-01-01T00:00:00Z"}"#,
            INVALID_POINT_TYPE.to_string(),
        ),
        (
            "a point type that is no string",
            r#"{"PointType":17,"StartingPoint":"2026-01-01T00:00:00Z"}"#,
            INVALID_POINT_TYPE.to_string(),
        ),
        (
            "an undefined point type beside an unreadable starting point",
            r#"{"PointType":"Offset","StartingPoint":"yesterday"}"#,
            INVALID_POINT_TYPE.to_string(),
        ),
        (
            "a document stating no point type",
            r#"{"StartingPoint":"2026-01-01T00:00:00Z"}"#,
            MISSING_REQUIRED_MEMBER.to_string(),
        ),
        (
            "a document stating no starting point",
            r#"{"PointType":"Timestamp"}"#,
            MISSING_REQUIRED_MEMBER.to_string(),
        ),
        (
            "a document stating neither",
            r#"{"EndingPoint":"2026-01-01T00:00:00Z"}"#,
            MISSING_REQUIRED_MEMBER.to_string(),
        ),
        (
            "a starting point that is no instant",
            r#"{"PointType":"Timestamp","StartingPoint":"yesterday"}"#,
            invalid_point("StartingPoint"),
        ),
        (
            "a starting point that is no string",
            r#"{"PointType":"Timestamp","StartingPoint":17}"#,
            invalid_point("StartingPoint"),
        ),
        (
            "an ending point that is no instant",
            r#"{"PointType":"Timestamp","StartingPoint":"2026-01-01T00:00:00Z","EndingPoint":"tomorrow"}"#,
            invalid_point("EndingPoint"),
        ),
    ]
}

/// Every subscription ARN the topic `topic` holds.
async fn subscriptions_of(sns: &Sns, topic: &str) -> Vec<String> {
    let answer = sns
        .call("ListSubscriptionsByTopic", &[("TopicArn", topic)])
        .await;
    assert_eq!(
        answer.status, 200,
        "ListSubscriptionsByTopic expected 200, got {} / {}",
        answer.status, answer.body
    );
    answer.elements("SubscriptionArn")
}

/// A `ReplayPolicy` naming a window SNS cannot read — a point type it does not define, or a
/// point that is no point of that kind — is refused before any subscription is created,
/// with the reason framed by the member the policy arrived in, by whichever call wrote it.
#[tokio::test]
async fn a_replay_policy_naming_an_unreadable_window_mints_no_subscription() {
    let sns = Sns::new();
    let answer = sns
        .call(
            "CreateTopic",
            &[
                ("Name", "replay-point-type.fifo"),
                ("Attributes.entry.1.key", "FifoTopic"),
                ("Attributes.entry.1.value", "true"),
                ("Attributes.entry.2.key", "ArchivePolicy"),
                ("Attributes.entry.2.value", &archive_policy("1")),
            ],
        )
        .await;
    let topic = answer
        .element("TopicArn")
        .unwrap_or_else(|| panic!("no TopicArn in {}", answer.body));
    // The subscription the write path rows below reconfigure, which carries no replay
    // policy of its own.
    let subscribed = sns
        .call(
            "Subscribe",
            &[
                ("TopicArn", &topic),
                ("Protocol", "sqs"),
                ("Endpoint", "arn:aws:sqs:us-east-1:000000000000:point-type-q"),
            ],
        )
        .await;
    let arn = subscribed
        .element("SubscriptionArn")
        .unwrap_or_else(|| panic!("no SubscriptionArn in {}", subscribed.body));
    let before = subscriptions_of(&sns, &topic).await;

    for (index, (case, policy, reason)) in refused_replay_policies().iter().enumerate() {
        // Through `Subscribe`, whose refusal names the `Attributes` map the policy arrived
        // in: no subscription is created.
        let endpoint = format!("arn:aws:sqs:us-east-1:000000000000:point-type-{index:02}");
        let answer = sns
            .call(
                "Subscribe",
                &[
                    ("TopicArn", &topic),
                    ("Protocol", "sqs"),
                    ("Endpoint", &endpoint),
                    ("Attributes.entry.1.key", "ReplayPolicy"),
                    ("Attributes.entry.1.value", policy),
                ],
            )
            .await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: Subscribe expected HTTP 400, got {} / {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.code(),
            "InvalidParameter",
            "case {case:?}: expected the InvalidParameter code, got {}",
            answer.body
        );
        assert_eq!(
            answer.element("Message").as_deref(),
            Some(format!("Invalid parameter: Attributes Reason: {reason}").as_str()),
            "case {case:?}: unexpected sentence in {}",
            answer.body
        );
        assert!(
            answer.element("SubscriptionArn").is_none(),
            "case {case:?}: a refused Subscribe mints no subscription ARN, got {}",
            answer.body
        );
        let after = subscriptions_of(&sns, &topic).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused Subscribe leaves the topic's subscriptions as they \
             were, got {after:?}"
        );

        // …and through `SetSubscriptionAttributes`, which was given the attribute BY NAME
        // and so states the same reason with no member frame.
        let written = sns
            .call(
                "SetSubscriptionAttributes",
                &[
                    ("SubscriptionArn", &arn),
                    ("AttributeName", "ReplayPolicy"),
                    ("AttributeValue", policy),
                ],
            )
            .await;
        assert_eq!(
            written.status, 400,
            "case {case:?}: SetSubscriptionAttributes expected HTTP 400, got {} / {}",
            written.status, written.body
        );
        assert_eq!(
            written.element("Message").as_deref(),
            Some(format!("Invalid parameter: {reason}").as_str()),
            "case {case:?}: unexpected sentence in {}",
            written.body
        );
    }

    // The accepted side: a window of the point type SNS defines, both ends readable, is
    // taken — so the rows above are about the window the policy names and nothing else.
    let accepted = sns
        .call(
            "SetSubscriptionAttributes",
            &[
                ("SubscriptionArn", &arn),
                ("AttributeName", "ReplayPolicy"),
                ("AttributeValue", REPLAY_POLICY),
            ],
        )
        .await;
    assert_eq!(
        accepted.status, 200,
        "the defined point type must be accepted, got {} / {}",
        accepted.status, accepted.body
    );
}

/// A topic whose message archive is ACTIVE cannot be deleted: the delete is refused with
/// `InvalidState`, the topic keeps its archive policy, and the same delete succeeds once
/// the policy no longer sets a retention period.
///
/// The rows differ along what the rule generalises over: the retention period the policy
/// states, which call configured the archive, and how the owner releases the topic — the
/// empty policy document, or clearing the attribute.
#[tokio::test]
async fn a_topic_whose_archive_is_active_cannot_be_deleted_until_the_policy_is_released() {
    let sns = Sns::new();
    // (case, the retention the archive policy states, whether CreateTopic carried it, the
    // value that releases the topic)
    let cases: &[(&str, &str, bool, &str)] = &[
        ("created archiving, released by the empty document", "2", true, "{}"),
        ("created archiving, released by clearing the attribute", "1", true, ""),
        ("set to archive afterwards, released by the empty document", "365", false, "{}"),
    ];

    for (index, (case, days, at_create, release)) in cases.iter().enumerate() {
        let name = format!("archive-delete-{index:02}.fifo");
        let policy = archive_policy(days);
        let mut params: Vec<(&str, &str)> = vec![
            ("Name", &name),
            ("Attributes.entry.1.key", "FifoTopic"),
            ("Attributes.entry.1.value", "true"),
        ];
        if *at_create {
            params.push(("Attributes.entry.2.key", "ArchivePolicy"));
            params.push(("Attributes.entry.2.value", &policy));
        }
        let created = sns.call("CreateTopic", &params).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateTopic expected 200, got {} / {}",
            created.status, created.body
        );
        let topic = created
            .element("TopicArn")
            .unwrap_or_else(|| panic!("case {case:?}: no TopicArn in {}", created.body));
        if !*at_create {
            let (status, body) = set_topic_attribute(&sns, &topic, "ArchivePolicy", &policy).await;
            assert_eq!(
                status, 200,
                "case {case:?}: SetTopicAttributes ArchivePolicy expected 200, got {status} / \
                 {body}"
            );
        }

        let refused = sns.call("DeleteTopic", &[("TopicArn", &topic)]).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: deleting an archiving topic expected 400, got {} / {}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.code(),
            "InvalidState",
            "case {case:?}: expected the InvalidState code, got {}",
            refused.body
        );
        // The refused delete left the topic and its archive policy exactly as they were.
        let held = attributes(&sns, &topic).await;
        assert_eq!(
            held.get("ArchivePolicy").map(String::as_str),
            Some(policy.as_str()),
            "case {case:?}: the refused delete must leave the archive policy, got {held:?}"
        );
        assert!(
            held.contains_key(BEGINNING),
            "case {case:?}: the topic still archives, so it still reports a window, got \
             {held:?}"
        );

        // Releasing the topic: a policy that sets no retention period archives nothing.
        let (status, body) = set_topic_attribute(&sns, &topic, "ArchivePolicy", release).await;
        assert_eq!(
            status, 200,
            "case {case:?}: releasing the archive policy expected 200, got {status} / {body}"
        );
        let deleted = sns.call("DeleteTopic", &[("TopicArn", &topic)]).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: deleting the released topic expected 200, got {} / {}",
            deleted.status, deleted.body
        );
        let gone = sns.call("GetTopicAttributes", &[("TopicArn", &topic)]).await;
        assert_eq!(
            gone.status, 404,
            "case {case:?}: the deleted topic must be gone, got {} / {}",
            gone.status, gone.body
        );
        assert_eq!(
            gone.code(),
            "NotFound",
            "case {case:?}: expected the NotFound code, got {}",
            gone.body
        );
    }

    // The rule is about the ARCHIVE, not about the topic kind: a FIFO topic that archives
    // nothing is deleted straight away.
    let plain = sns.topic("archive-delete-none.fifo").await;
    let deleted = sns.call("DeleteTopic", &[("TopicArn", &plain)]).await;
    assert_eq!(
        deleted.status, 200,
        "a topic with no archive policy must delete, got {} / {}",
        deleted.status, deleted.body
    );
}
