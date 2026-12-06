// SPDX-License-Identifier: CC0-1.0

//! The channel-membership PREFERENCES sub-resource against the KIND of channel it is
//! addressed on.
//!
//! The rule under test: a channel created with an `ElasticChannelConfiguration` carries no
//! membership preferences for any of its members, so both operations on the sub-resource —
//! `GetChannelMembershipPreferences` and `PutChannelMembershipPreferences` — refuse such a
//! channel with the modelled `BadRequestException` (HTTP 400, `Code` `BadRequest`,
//! "Elastic channels do not support membership preferences") instead of answering 200 with
//! no `Preferences`, which a caller could not tell from a member that has set none. A
//! channel created WITHOUT one keeps serving the sub-resource exactly as before.
//!
//! The rule is a property of the CHANNEL rather than of the caller or of the membership, so
//! the table spans what it generalises over: several `ElasticChannelConfiguration` shapes,
//! both operations, and every role the caller can hold (the member itself, the channel's
//! creator asking about another member, and an identity that is not a member at all) —
//! each of which is refused for its own reason on a standard channel and for the channel's
//! kind on an elastic one.
//!
//! Every case drives real HTTP through the production router, and the channels are created
//! through `CreateChannel` with the model's own bounds on the configuration, so the verdict
//! is computed from the stored channel.

use serde_json::{json, Value};

use crate::channel_membership::{Emulator, Reply, CREATOR, MEMBER, OUTSIDER};
use crate::channel_messaging::encode;
use crate::sub_channels::{channel, configuration};

/// The sentence a request addressing the preferences of a member of an ELASTIC channel is
/// refused with. Fixed text: neither the channel nor the member is interpolated into it.
const ELASTIC_CHANNEL_PREFERENCES: &str = "Elastic channels do not support membership preferences";

/// One `GetChannelMembershipPreferences` call.
async fn get(emulator: &Emulator, bearer: &str, channel_arn: &str, member: &str) -> Reply {
    emulator
        .call(
            bearer,
            "GET",
            &format!(
                "/channels/{}/memberships/{}/preferences",
                encode(channel_arn),
                encode(member)
            ),
            None,
        )
        .await
}

/// One `PutChannelMembershipPreferences` call.
async fn put(
    emulator: &Emulator,
    bearer: &str,
    channel_arn: &str,
    member: &str,
    preferences: &Value,
) -> Reply {
    emulator
        .call(
            bearer,
            "PUT",
            &format!(
                "/channels/{}/memberships/{}/preferences",
                encode(channel_arn),
                encode(member)
            ),
            Some(&json!({ "Preferences": preferences })),
        )
        .await
}

/// Preferences carrying `allow_notifications`, the shape both operations exchange
/// (`smithy_query(query="shape", shape="ChannelMembershipPreferences")`).
fn preferences(allow_notifications: &str) -> Value {
    json!({ "PushNotifications": { "AllowNotifications": allow_notifications } })
}

/// Add `member` to `channel_arn` as its creator, which moderates it.
async fn seed_member(emulator: &Emulator, case: &str, channel_arn: &str, member: &str) {
    let reply = emulator
        .call(
            CREATOR,
            "POST",
            &format!("/channels/{}/memberships", encode(channel_arn)),
            Some(&json!({ "MemberArn": member, "Type": "DEFAULT" })),
        )
        .await;
    assert_eq!(
        reply.status, 201,
        "case {case:?}: seeding the membership of {member} must answer 201, got {} {:?}",
        reply.status, reply.body
    );
}

/// RULE: on a channel created with an `ElasticChannelConfiguration`, both operations on the
/// membership-preferences sub-resource are refused HTTP 400 `BadRequestException` with the
/// fixed sentence — whichever caller asks and whichever member is addressed.
#[tokio::test]
async fn an_elastic_channel_refuses_the_membership_preferences_sub_resource() {
    let emulator = Emulator::new();

    // Rows: the `ElasticChannelConfiguration` shapes, inside the model's own bounds
    // (`smithy_query(query="shape", shape="ElasticChannelConfiguration")`:
    // `MaximumSubChannels` min 2, `TargetMembershipsPerSubChannel` min 2,
    // `MinimumMembershipPercentage` range 1..40).
    let configurations = [
        ("the smallest configuration the model admits", 2, 2),
        ("a configuration with room for more members", 2, 3),
        ("a configuration with more sub-channels", 4, 2),
    ];

    for (index, (configuration_case, maximum, target)) in configurations.iter().enumerate() {
        let elastic = channel(
            &emulator,
            &format!("elastic-preferences-{index}"),
            &format!("elastic-token-{index}"),
            "RESTRICTED",
            "PRIVATE",
            Some(configuration(*maximum, *target)),
        )
        .await;
        seed_member(&emulator, configuration_case, &elastic, MEMBER).await;

        // (case, the caller, the member addressed)
        let callers = [
            ("the member itself", MEMBER, MEMBER),
            ("the channel's creator, about another member", CREATOR, MEMBER),
            ("an identity that is not a member", OUTSIDER, OUTSIDER),
        ];
        for (caller_case, bearer, member) in callers {
            let case = format!("{configuration_case}, {caller_case}");
            for (operation, reply) in [
                (
                    "GetChannelMembershipPreferences",
                    get(&emulator, bearer, &elastic, member).await,
                ),
                (
                    "PutChannelMembershipPreferences",
                    put(
                        &emulator,
                        bearer,
                        &elastic,
                        member,
                        &preferences("FILTERED"),
                    )
                    .await,
                ),
            ] {
                let actual = (reply.status, reply.error_code(), reply.error_message());
                let expected = (400, "BadRequestException", ELASTIC_CHANNEL_PREFERENCES);
                assert_eq!(
                    actual, expected,
                    "case {case:?}: {operation} on an elastic channel must answer \
                     {expected:?}, got {actual:?} ({:?})",
                    reply.body
                );
            }
        }

        // The refused PUT wrote nothing a later read could report: the GET is still the
        // same refusal rather than a 200 carrying what the PUT carried.
        let again = get(&emulator, MEMBER, &elastic, MEMBER).await;
        let actual = (again.status, again.error_code(), again.error_message());
        assert_eq!(
            actual,
            (400, "BadRequestException", ELASTIC_CHANNEL_PREFERENCES),
            "case {configuration_case:?}: the read after a refused write must still be the \
             channel-kind refusal, got {actual:?} ({:?})",
            again.body
        );
    }
}

/// RULE (the other side of the same precondition): a channel created WITHOUT an
/// `ElasticChannelConfiguration` keeps serving the sub-resource, so the refusal above is
/// keyed to the channel's configuration and to nothing else — the preferences a member
/// writes are reported back to it.
#[tokio::test]
async fn a_standard_channel_still_round_trips_the_preferences_a_member_sets() {
    let emulator = Emulator::new();

    // Rows: the `AllowNotifications` values the enum admits
    // (`smithy_query(query="shape", shape="AllowNotifications")`: ALL | NONE | FILTERED),
    // each written and read back on a channel of its own.
    for (index, allow) in ["ALL", "NONE", "FILTERED"].iter().enumerate() {
        let standard = channel(
            &emulator,
            &format!("standard-preferences-{index}"),
            &format!("standard-token-{index}"),
            "RESTRICTED",
            "PRIVATE",
            None,
        )
        .await;
        seed_member(&emulator, allow, &standard, MEMBER).await;

        let written = put(
            &emulator,
            MEMBER,
            &standard,
            MEMBER,
            &preferences(allow),
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case {allow:?}: PutChannelMembershipPreferences must answer 200, got {} {:?}",
            written.status, written.body
        );

        let read = get(&emulator, MEMBER, &standard, MEMBER).await;
        assert_eq!(
            read.status, 200,
            "case {allow:?}: GetChannelMembershipPreferences must answer 200, got {} {:?}",
            read.status, read.body
        );
        let actual = read.body["Preferences"].clone();
        assert_eq!(
            actual,
            preferences(allow),
            "case {allow:?}: expected the stored preferences {:?}, got {actual:?}",
            preferences(allow)
        );
    }
}
