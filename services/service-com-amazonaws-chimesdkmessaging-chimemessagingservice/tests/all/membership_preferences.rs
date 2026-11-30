// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the Chime SDK Messaging channel-membership PREFERENCES
//! sub-resource: `PutChannelMembershipPreferences` and the
//! `GetChannelMembershipPreferences` that reads what it wrote back.
//!
//! Every case drives real HTTP through the production router — restJson1 request on the wire
//! in, restJson1 response out — so nothing here passes by reading a handler's Rust types,
//! and every answer is computed from the one persisted channel store.
//!
//! The rules pinned here:
//!
//! 1. A PUT of a membership's preferences by its OWN member persists them on that
//!    membership, and a following GET reports exactly what was accepted — over every
//!    `AllowNotifications` value and every form of `FilterRule`.
//! 2. The sub-resource belongs to ONE membership: another channel's membership of the same
//!    member, and a membership deleted and created again, carry none of it.
//! 3. Only the member itself reaches its preferences: a moderator (the channel's creator),
//!    another member, an outsider and a banned member are all refused HTTP 403.
//! 4. A `FilterRule` the service cannot parse is refused HTTP 400 with the parser's reading
//!    of where the rule stopped being JSON, and nothing is written.

use serde_json::{json, Value};

use crate::channel_membership::{
    Emulator, Reply, BANNED, CREATOR, INSUFFICIENT_ACCESS, MEMBER, OUTSIDER,
};
use crate::channel_messaging::encode;

/// A second identity the creator adds, so a channel holds more than one plain member.
const OTHER_MEMBER: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai1/user/carol";

/// The `Message` a WRITE of another member's preferences is refused with, as AWS words it.
const ANOTHER_MEMBERS_PREFERENCES: &str =
    "Not allowed to update preferences for another app instance user";

/// One `PutChannelMembershipPreferences` call: the preferences go in the body, the channel
/// and the member in the path, the caller in the `x-amz-chime-bearer` header.
async fn put(
    emulator: &Emulator,
    bearer: &str,
    channel: &str,
    member: &str,
    preferences: &Value,
) -> Reply {
    emulator
        .call(
            bearer,
            "PUT",
            &format!(
                "/channels/{}/memberships/{}/preferences",
                encode(channel),
                encode(member)
            ),
            Some(&json!({ "Preferences": preferences })),
        )
        .await
}

/// One `GetChannelMembershipPreferences` call.
async fn get(emulator: &Emulator, bearer: &str, channel: &str, member: &str) -> Reply {
    emulator
        .call(
            bearer,
            "GET",
            &format!(
                "/channels/{}/memberships/{}/preferences",
                encode(channel),
                encode(member)
            ),
            None,
        )
        .await
}

/// Add `member` to `channel` as its creator, which moderates it.
async fn seed_member(emulator: &Emulator, case: &str, channel: &str, member: &str) {
    let reply = emulator
        .call(
            CREATOR,
            "POST",
            &format!("/channels/{}/memberships", encode(channel)),
            Some(&json!({ "MemberArn": member, "Type": "DEFAULT" })),
        )
        .await;
    assert_eq!(
        reply.status, 201,
        "case {case:?}: seeding the membership of {member} must answer 201, got {} {:?}",
        reply.status, reply.body
    );
}

/// Preferences carrying `allow_notifications` and, when there is one, `filter_rule`.
fn preferences(allow_notifications: &str, filter_rule: Option<&str>) -> Value {
    let mut push_notifications = json!({ "AllowNotifications": allow_notifications });
    if let Some(rule) = filter_rule {
        push_notifications["FilterRule"] = json!(rule);
    }
    json!({ "PushNotifications": push_notifications })
}

// ---------------------------------------------------------------------------
// PutChannelMembershipPreferences -> GetChannelMembershipPreferences
// ---------------------------------------------------------------------------

/// RULE: the preferences a member sets on its own membership are PERSISTED on that
/// membership, so the PUT echoes them beside the channel's ARN and the member's identity and
/// a following GET reports exactly the same — whatever the preferences say.
///
/// The rows span every value of `AllowNotifications`
/// (`smithy_query(query="shape",shape="AllowNotifications")` reports `[ALL, NONE,
/// FILTERED]`) and the forms a `FilterRule` takes: none at all, one condition, two
/// conditions, an operator over a condition's values, and a rule carrying the escapes and
/// non-ASCII text free text can hold.
#[tokio::test]
async fn preferences_a_member_sets_are_reported_by_the_reader_that_serves_them() {
    struct Case {
        label: &'static str,
        allow_notifications: &'static str,
        filter_rule: Option<&'static str>,
    }
    let cases = [
        Case {
            label: "all notifications, no rule",
            allow_notifications: "ALL",
            filter_rule: None,
        },
        Case {
            label: "no notifications, no rule",
            allow_notifications: "NONE",
            filter_rule: None,
        },
        Case {
            label: "filtered on one attribute",
            allow_notifications: "FILTERED",
            filter_rule: Some(
                r#"{"chime.mobile.pushNotification.messageAttributes.sport":["basketball"]}"#,
            ),
        },
        Case {
            label: "filtered on two attributes",
            allow_notifications: "FILTERED",
            filter_rule: Some(
                r#"{"chime.mobile.pushNotification.messageAttributes.sport":["basketball","hockey"],"chime.mobile.pushNotification.messageAttributes.team":["red"]}"#,
            ),
        },
        Case {
            label: "filtered with an operator over the values",
            allow_notifications: "FILTERED",
            filter_rule: Some(
                r#"{"chime.mobile.pushNotification.messageAttributes.role":[{"anything-but":["ADMIN"]}]}"#,
            ),
        },
        Case {
            label: "filtered on text carrying escapes and non-ASCII",
            allow_notifications: "FILTERED",
            filter_rule: Some(r#"{"attribute\u00e9":["tabbed\tvalue","quo\"ted"]}"#),
        },
    ];

    let emulator = Emulator::new();
    for (index, case) in cases.iter().enumerate() {
        let channel = emulator
            .channel(case.label, &format!("prefs-{index}"), "UNRESTRICTED", "PUBLIC")
            .await;
        seed_member(&emulator, case.label, &channel, MEMBER).await;
        let wanted = preferences(case.allow_notifications, case.filter_rule);

        let written = put(&emulator, MEMBER, &channel, MEMBER, &wanted).await;
        assert_eq!(
            written.status, 200,
            "case {:?}: the member's own PUT must answer 200, got {} {:?}",
            case.label, written.status, written.body
        );
        assert_eq!(
            written.body["ChannelArn"].as_str(),
            Some(channel.as_str()),
            "case {:?}: the PUT must echo the channel, body {:?}",
            case.label,
            written.body
        );
        assert_eq!(
            written.body["Member"]["Arn"].as_str(),
            Some(MEMBER),
            "case {:?}: the PUT must report the member it wrote, body {:?}",
            case.label,
            written.body
        );
        assert_eq!(
            written.body["Preferences"], wanted,
            "case {:?}: the PUT must echo the preferences it accepted, body {:?}",
            case.label, written.body
        );

        let read = get(&emulator, MEMBER, &channel, MEMBER).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: the member's own GET must answer 200, got {} {:?}",
            case.label, read.status, read.body
        );
        assert_eq!(
            read.body["Preferences"], wanted,
            "case {:?}: the GET must report the stored preferences, body {:?}",
            case.label, read.body
        );
        assert_eq!(
            read.body["ChannelArn"].as_str(),
            Some(channel.as_str()),
            "case {:?}: the GET must report the channel, body {:?}",
            case.label,
            read.body
        );
        assert_eq!(
            read.body["Member"]["Arn"].as_str(),
            Some(MEMBER),
            "case {:?}: the GET must report the member, body {:?}",
            case.label,
            read.body
        );
    }
}

/// RULE: a PUT REPLACES the preferences the membership held — what the request leaves out is
/// left unset — and a membership nobody has set preferences on reports none at all.
#[tokio::test]
async fn a_put_replaces_what_the_membership_held_and_an_unset_membership_reports_nothing() {
    let emulator = Emulator::new();
    let channel = emulator
        .channel("replacement", "prefs-replace", "UNRESTRICTED", "PUBLIC")
        .await;
    seed_member(&emulator, "replacement", &channel, MEMBER).await;

    let before = get(&emulator, MEMBER, &channel, MEMBER).await;
    assert_eq!(
        before.status, 200,
        "case \"unset\": the GET of an unset membership must answer 200, got {} {:?}",
        before.status, before.body
    );
    assert_eq!(
        before.body.get("Preferences"),
        None,
        "case \"unset\": a membership nobody set preferences on must report none, body {:?}",
        before.body
    );

    // Each PUT is the whole sub-resource: the rule the second one carries appears, and the
    // third one, which carries no rule, drops it.
    let rule = r#"{"chime.mobile.pushNotification.messageAttributes.sport":["hockey"]}"#;
    for (case, wanted) in [
        ("first write", preferences("ALL", None)),
        ("filtered write", preferences("FILTERED", Some(rule))),
        ("write without a rule", preferences("NONE", None)),
    ] {
        let written = put(&emulator, MEMBER, &channel, MEMBER, &wanted).await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the PUT must answer 200, got {} {:?}",
            written.status, written.body
        );
        let read = get(&emulator, MEMBER, &channel, MEMBER).await;
        assert_eq!(
            read.body["Preferences"], wanted,
            "case {case:?}: the GET must report the LAST preferences written, body {:?}",
            read.body
        );
    }
}

/// RULE: the preferences belong to ONE membership of ONE channel, so the same member's
/// membership of another channel carries its own, and a membership that is deleted and
/// created again starts with none.
#[tokio::test]
async fn preferences_belong_to_the_membership_that_set_them() {
    let emulator = Emulator::new();
    let first = emulator
        .channel("first channel", "prefs-one", "UNRESTRICTED", "PUBLIC")
        .await;
    let second = emulator
        .channel("second channel", "prefs-two", "UNRESTRICTED", "PUBLIC")
        .await;
    seed_member(&emulator, "two channels", &first, MEMBER).await;
    seed_member(&emulator, "two channels", &second, MEMBER).await;

    let only_here = preferences(
        "FILTERED",
        Some(r#"{"chime.mobile.pushNotification.messageAttributes.sport":["basketball"]}"#),
    );
    let written = put(&emulator, MEMBER, &first, MEMBER, &only_here).await;
    assert_eq!(
        written.status, 200,
        "case \"two channels\": the PUT must answer 200, got {} {:?}",
        written.status, written.body
    );
    assert_eq!(
        get(&emulator, MEMBER, &second, MEMBER)
            .await
            .body
            .get("Preferences"),
        None,
        "case \"two channels\": the other channel's membership must carry no preferences"
    );
    assert_eq!(
        get(&emulator, MEMBER, &first, MEMBER).await.body["Preferences"],
        only_here,
        "case \"two channels\": the channel that was written must still report its own"
    );

    // A membership removed takes its preferences with it: the one created again is a new
    // membership, which has none.
    let removed = emulator
        .call(
            CREATOR,
            "DELETE",
            &format!(
                "/channels/{}/memberships/{}",
                encode(&first),
                encode(MEMBER)
            ),
            None,
        )
        .await;
    assert_eq!(
        removed.status, 204,
        "case \"re-created membership\": removing the member must answer 204, got {} {:?}",
        removed.status, removed.body
    );
    seed_member(&emulator, "re-created membership", &first, MEMBER).await;
    assert_eq!(
        get(&emulator, MEMBER, &first, MEMBER)
            .await
            .body
            .get("Preferences"),
        None,
        "case \"re-created membership\": a membership created again must carry no preferences"
    );
}

/// RULE: a membership's preferences are reachable by exactly one caller — the member itself,
/// for as long as it belongs to the channel. Every other caller is refused HTTP 403
/// `ForbiddenException`: the WRITE of another member's preferences carries the sentence AWS
/// answers for it, a caller banned from the channel carries the ban's sentence, and every
/// other refusal carries this service's insufficient-access sentence.
///
/// The rows span every role a caller can hold while asking about a membership: the channel's
/// creator (its moderator), another plain member, an identity in no channel, the member
/// asking about someone else, a non-member asking about itself, and a banned member asking
/// about itself.
#[tokio::test]
async fn only_the_member_itself_reaches_its_own_preferences() {
    struct Case {
        label: &'static str,
        /// `x-amz-chime-bearer`: who calls.
        caller: &'static str,
        /// The `MemberArn` in the path: whose preferences the request addresses.
        member: &'static str,
        /// Whether the caller is banned from the channel before the call.
        banned: bool,
        /// The `Message` the PUT is refused with.
        put_message: &'static str,
        /// The `Message` the GET is refused with.
        get_message: &'static str,
    }
    let cases = [
        Case {
            label: "the channel's moderator, for a member",
            caller: CREATOR,
            member: MEMBER,
            banned: false,
            put_message: ANOTHER_MEMBERS_PREFERENCES,
            get_message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "another member, for a member",
            caller: OTHER_MEMBER,
            member: MEMBER,
            banned: false,
            put_message: ANOTHER_MEMBERS_PREFERENCES,
            get_message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "an outsider, for a member",
            caller: OUTSIDER,
            member: MEMBER,
            banned: false,
            put_message: ANOTHER_MEMBERS_PREFERENCES,
            get_message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "a member, for another member",
            caller: MEMBER,
            member: OTHER_MEMBER,
            banned: false,
            put_message: ANOTHER_MEMBERS_PREFERENCES,
            get_message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "an outsider, for itself",
            caller: OUTSIDER,
            member: OUTSIDER,
            banned: false,
            put_message: INSUFFICIENT_ACCESS,
            get_message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "a banned member, for itself",
            caller: MEMBER,
            member: MEMBER,
            banned: true,
            put_message: BANNED,
            get_message: BANNED,
        },
    ];

    let emulator = Emulator::new();
    for (index, case) in cases.iter().enumerate() {
        let channel = emulator
            .channel(case.label, &format!("prefs-role-{index}"), "UNRESTRICTED", "PUBLIC")
            .await;
        seed_member(&emulator, case.label, &channel, MEMBER).await;
        seed_member(&emulator, case.label, &channel, OTHER_MEMBER).await;
        if case.banned {
            let banned = emulator
                .call(
                    CREATOR,
                    "POST",
                    &format!("/channels/{}/bans", encode(&channel)),
                    Some(&json!({ "MemberArn": case.caller })),
                )
                .await;
            assert_eq!(
                banned.status, 201,
                "case {:?}: banning the caller must answer 201, got {} {:?}",
                case.label, banned.status, banned.body
            );
        }

        let refused_write = put(
            &emulator,
            case.caller,
            &channel,
            case.member,
            &preferences("ALL", None),
        )
        .await;
        assert_eq!(
            refused_write.status, 403,
            "case {:?}: the PUT must answer 403, got {} {:?}",
            case.label, refused_write.status, refused_write.body
        );
        assert_eq!(
            refused_write.error_code(),
            "ForbiddenException",
            "case {:?}: wrong error code on the PUT, body {:?}",
            case.label,
            refused_write.body
        );
        assert_eq!(
            refused_write.error_message(),
            case.put_message,
            "case {:?}: wrong refusal message on the PUT, body {:?}",
            case.label,
            refused_write.body
        );

        let refused_read = get(&emulator, case.caller, &channel, case.member).await;
        assert_eq!(
            refused_read.status, 403,
            "case {:?}: the GET must answer 403, got {} {:?}",
            case.label, refused_read.status, refused_read.body
        );
        assert_eq!(
            refused_read.error_code(),
            "ForbiddenException",
            "case {:?}: wrong error code on the GET, body {:?}",
            case.label,
            refused_read.body
        );
        assert_eq!(
            refused_read.error_message(),
            case.get_message,
            "case {:?}: wrong refusal message on the GET, body {:?}",
            case.label,
            refused_read.body
        );

        // A refused write leaves the addressed membership exactly as it was: its own member
        // still reads no preferences on it.
        if !case.banned {
            let owner_reads = get(&emulator, case.member, &channel, case.member).await;
            if owner_reads.status == 200 {
                assert_eq!(
                    owner_reads.body.get("Preferences"),
                    None,
                    "case {:?}: the refused PUT must have written nothing, body {:?}",
                    case.label,
                    owner_reads.body
                );
            }
        }
    }
}

/// RULE: a `FilterRule` larger than this emulator holds for one membership is refused with
/// HTTP 400 `BadRequestException` naming the bound, and a rule inside it is accepted — the
/// bound is this emulator's own, because the model states no maximum for the member.
#[tokio::test]
async fn a_filter_rule_past_what_the_emulator_holds_is_refused_naming_the_bound() {
    /// The bound the service states, read from the one place that owns it.
    const BOUND: usize =
        service_com_amazonaws_chimesdkmessaging_chimemessagingservice::state::MAX_FILTER_RULE_BYTES;

    let emulator = Emulator::new();
    let channel = emulator
        .channel("rule size", "prefs-size", "UNRESTRICTED", "PUBLIC")
        .await;
    seed_member(&emulator, "rule size", &channel, MEMBER).await;

    // A readable rule whose length is the case: one condition whose single value is padded
    // to the length the row asks for, so only the SIZE differs between the rows.
    let rule_of = |bytes: usize| {
        let fixed = r#"{"chime.mobile.pushNotification.messageAttributes.sport":[""#.len() + 3;
        format!(
            r#"{{"chime.mobile.pushNotification.messageAttributes.sport":["{}"]}}"#,
            "b".repeat(bytes.saturating_sub(fixed))
        )
    };
    for (case, bytes, expected_status) in [
        ("inside the bound", BOUND - 1, 200),
        ("at the bound", BOUND, 200),
        ("one byte past the bound", BOUND + 1, 400),
    ] {
        let rule = rule_of(bytes);
        assert_eq!(
            rule.len(),
            bytes,
            "case {case:?}: the row's rule must be exactly {bytes} bytes"
        );
        let reply = put(
            &emulator,
            MEMBER,
            &channel,
            MEMBER,
            &preferences("FILTERED", Some(&rule)),
        )
        .await;
        assert_eq!(
            reply.status, expected_status,
            "case {case:?}: expected {expected_status}, got {} {:?}",
            reply.status, reply.body
        );
        if expected_status == 400 {
            assert_eq!(
                reply.error_code(),
                "BadRequestException",
                "case {case:?}: wrong error code, body {:?}",
                reply.body
            );
            assert_eq!(
                reply.error_message(),
                format!(
                    "this emulator holds at most {BOUND} bytes of FilterRule per channel \
                     membership"
                ),
                "case {case:?}: the refusal must name the bound, body {:?}",
                reply.body
            );
        }
    }
}

/// RULE: a `FilterRule` the service cannot parse as JSON is refused with HTTP 400
/// `BadRequestException`, whose `Message` states that the rule is invalid and then the
/// parser's reading of the first position at which it stopped being JSON — and the refused
/// request writes nothing.
///
/// The rows span the ways a rule stops being JSON: a bare word where a value belongs, a
/// bare word that is an incomplete literal, a character where a value belongs, a container
/// and a string that never close, and text that carries no document at all.
#[tokio::test]
async fn a_filter_rule_that_is_not_json_is_refused_with_the_parsers_reading() {
    struct Case {
        label: &'static str,
        filter_rule: &'static str,
        /// The whole `Message` the refusal carries, parser's reading included.
        message: String,
    }
    // What a JSON value may begin with, from the family's one reading of a submitted JSON
    // document, so this expectation and the refusal quote the same list.
    let classes = ::service_common::json_parse_fault::VALUE_CLASSES;
    let cases = [
        Case {
            label: "a bare word",
            filter_rule: "not json",
            message: format!(
                "Filter rule is invalid: Unrecognized token 'not': was expecting ({classes})."
            ),
        },
        Case {
            label: "an incomplete literal",
            filter_rule: "nul",
            message: "Filter rule is invalid: Unexpected end-of-input: expected a value."
                .to_string(),
        },
        Case {
            label: "a character where a value belongs",
            filter_rule: r#"{"a": }"#,
            message: format!(
                "Filter rule is invalid: Unexpected character ('}}' (code 125)): was expecting a \
                 valid value ({classes})."
            ),
        },
        Case {
            label: "an object that never closes",
            filter_rule: r#"{"a": ["b"]"#,
            message: "Filter rule is invalid: Unexpected end-of-input: expected close marker for Object."
                .to_string(),
        },
        Case {
            label: "an array that never closes",
            filter_rule: r#"["b""#,
            message: "Filter rule is invalid: Unexpected end-of-input: expected close marker for Array."
                .to_string(),
        },
        Case {
            label: "a string that never closes",
            filter_rule: r#"{"a": "b"#,
            message: "Filter rule is invalid: Unexpected end-of-input: expected close marker for String."
                .to_string(),
        },
        Case {
            label: "no document at all",
            filter_rule: "   ",
            message: "Filter rule is invalid: Unexpected end-of-input: expected a value."
                .to_string(),
        },
    ];

    let emulator = Emulator::new();
    for (index, case) in cases.iter().enumerate() {
        let channel = emulator
            .channel(case.label, &format!("prefs-rule-{index}"), "UNRESTRICTED", "PUBLIC")
            .await;
        seed_member(&emulator, case.label, &channel, MEMBER).await;

        let refused = put(
            &emulator,
            MEMBER,
            &channel,
            MEMBER,
            &preferences("FILTERED", Some(case.filter_rule)),
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {:?}: an unreadable FilterRule must answer 400, got {} {:?}",
            case.label, refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "BadRequestException",
            "case {:?}: wrong error code, body {:?}",
            case.label,
            refused.body
        );
        assert_eq!(
            refused.error_message(),
            case.message.as_str(),
            "case {:?}: wrong refusal message, body {:?}",
            case.label,
            refused.body
        );
        assert_eq!(
            get(&emulator, MEMBER, &channel, MEMBER)
                .await
                .body
                .get("Preferences"),
            None,
            "case {:?}: the refused PUT must have written nothing",
            case.label
        );

        // The membership still takes a rule the service can parse, so the refusal is about
        // the rule it was given and nothing else.
        let accepted = preferences(
            "FILTERED",
            Some(r#"{"chime.mobile.pushNotification.messageAttributes.sport":["hockey"]}"#),
        );
        let written = put(&emulator, MEMBER, &channel, MEMBER, &accepted).await;
        assert_eq!(
            written.status, 200,
            "case {:?}: a readable rule must still be accepted, got {} {:?}",
            case.label, written.status, written.body
        );
        assert_eq!(
            get(&emulator, MEMBER, &channel, MEMBER).await.body["Preferences"],
            accepted,
            "case {:?}: the readable rule must be the one reported",
            case.label
        );
    }
}
