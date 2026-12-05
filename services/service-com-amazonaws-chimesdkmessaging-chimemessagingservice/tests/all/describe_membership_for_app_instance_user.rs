// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `DescribeChannelMembershipForAppInstanceUser`: ONE channel read by
//! the membership an app instance identity holds on it.
//!
//! RULE under test: the read reports the channel the request addresses as `ListChannels`
//! summarises it, beside the TYPE of the membership the named identity holds on that
//! channel and the sub-channel that membership was placed in — exactly the row
//! `ListChannelMembershipsForAppInstanceUser` reports for the same channel — and refuses
//! with the modelled 403 when the caller may not read the channel or the identity holds no
//! membership on it.
//!
//! Every case drives real HTTP through the production router — restJson1 request on the
//! wire in, restJson1 response out — and every answer is computed from the one persisted
//! channel store: what `CreateChannel`, `CreateChannelMembership` and `CreateChannelBan`
//! wrote is what this read reports.
//!
//! Each table spans what the rule generalises over: both `ChannelMode` values, both
//! `ChannelPrivacy` values, both `ChannelMembershipType` values, both identity kinds an app
//! instance owns (`AppInstanceUser` and `AppInstanceBot`), an elastic channel beside a
//! channel with no `ElasticChannelConfiguration`, every way a read of a membership can be
//! refused, and every way an ARN-typed member can fail to name the kind it addresses.

use serde_json::{json, Value};

use crate::channel_membership::{APP_INSTANCE, CREATOR, Emulator, MEMBER, OUTSIDER, Reply};
use crate::channel_messaging::encode;

/// An `AppInstanceBot` of the same app instance: the model documents both an
/// `AppInstanceUser` and an `AppInstanceBot` as what this operation reports a membership
/// for, so both kinds are exercised.
const BOT: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai1/bot/scribe";

/// The `Message` every authorization refusal of this service carries.
const INSUFFICIENT_ACCESS: &str = "You do not have sufficient access to perform this action.";
/// The `Message` a caller BANNED from the channel it reads is refused with.
const BANNED: &str = "App instance user is banned from Channel.";
/// The `Message` an `x-amz-chime-bearer` that names no app instance identity is refused
/// with.
const INVALID_BEARER: &str =
    "An invalid app instance user ARN was supplied for the x-amz-chime-bearer HTTP header.";
/// The `Message` a value whose resource path names a CHANNEL is refused with where the
/// member it arrived in needs an identity — and the one a `ChannelArn` member that names
/// anything else is refused with.
const INVALID_CHANNEL_ARN: &str = "An invalid Channel ARN was supplied for the input parameter.";
/// The `Message` a value that names no resource in this service's app-instance scope at all
/// is refused with.
const INVALID_ARN: &str = "An invalid ARN was supplied for the input parameter.";
/// The `Message` a value inside that scope that names the wrong kind is refused with.
const INVALID_APP_INSTANCE_USER_ARN: &str =
    "An invalid app instance user ARN was supplied for the input parameter.";

/// Call `DescribeChannelMembershipForAppInstanceUser`, which is bound to `GET
/// /channels/{ChannelArn}?scope=app-instance-user-membership` with the identity in the
/// query string (`smithy_query(query="operation",
/// operation="DescribeChannelMembershipForAppInstanceUser")`).
async fn describe(emulator: &Emulator, bearer: &str, channel: &str, user: &str) -> Reply {
    emulator
        .call(
            bearer,
            "GET",
            &format!(
                "/channels/{}?scope=app-instance-user-membership&app-instance-user-arn={}",
                encode(channel),
                encode(user)
            ),
            None,
        )
        .await
}

/// Call `ListChannelMembershipsForAppInstanceUser`, the operation that reports the SAME row
/// for every channel the identity is a part of, so the read of one channel can be asserted
/// against it.
async fn list(emulator: &Emulator, bearer: &str, user: &str) -> Reply {
    emulator
        .call(
            bearer,
            "GET",
            &format!(
                "/channels?scope=app-instance-user-memberships&app-instance-user-arn={}",
                encode(user)
            ),
            None,
        )
        .await
}

/// Add `member` to `channel` as the channel's creator — its first moderator, the one role
/// that may add a member of either membership type — and answer the `SubChannelId` the
/// create placed the membership in, if any.
async fn join(
    emulator: &Emulator,
    case: &str,
    channel: &str,
    member: &str,
    kind: &str,
) -> Option<String> {
    let reply = emulator
        .call(
            CREATOR,
            "POST",
            &format!("/channels/{}/memberships", encode(channel)),
            Some(&json!({ "MemberArn": member, "Type": kind })),
        )
        .await;
    assert_eq!(
        reply.status, 201,
        "case {case:?}: CreateChannelMembership must answer 201, got {} {:?}",
        reply.status, reply.body
    );
    reply.body["SubChannelId"].as_str().map(str::to_string)
}

/// The row the listing reports for `channel`, so the read of one channel is asserted
/// against the listing of every channel the identity is a part of.
fn listed_row(reply: &Reply, channel: &str) -> Option<Value> {
    reply.body["ChannelMemberships"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|row| row["ChannelSummary"]["ChannelArn"].as_str() == Some(channel))
        })
        .cloned()
}

/// RULE: the read reports the addressed channel's own summary beside the TYPE of the
/// membership the named identity holds on it, for every kind of channel and every kind of
/// identity — and the row it reports is the one the listing reports for that channel.
///
/// The rows span both `ChannelMode` values, both `ChannelPrivacy` values, both
/// `ChannelMembershipType` values and both identity kinds an app instance owns.
#[tokio::test]
async fn the_read_reports_the_membership_the_identity_holds_on_the_addressed_channel() {
    let cases = [
        (
            "unrestricted public, DEFAULT membership, an AppInstanceUser",
            "UNRESTRICTED",
            "PUBLIC",
            "DEFAULT",
            MEMBER,
        ),
        (
            "unrestricted private, HIDDEN membership, an AppInstanceUser",
            "UNRESTRICTED",
            "PRIVATE",
            "HIDDEN",
            MEMBER,
        ),
        (
            "restricted public, HIDDEN membership, an AppInstanceBot",
            "RESTRICTED",
            "PUBLIC",
            "HIDDEN",
            BOT,
        ),
        (
            "restricted private, DEFAULT membership, an AppInstanceBot",
            "RESTRICTED",
            "PRIVATE",
            "DEFAULT",
            BOT,
        ),
    ];

    let emulator = Emulator::new();
    for (index, (case, mode, privacy, kind, member)) in cases.into_iter().enumerate() {
        let channel = emulator
            .channel(case, &format!("described-{index}"), mode, privacy)
            .await;
        join(&emulator, case, &channel, member, kind).await;

        let reply = describe(&emulator, CREATOR, &channel, member).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: the read must answer 200, got {} {:?}",
            reply.status, reply.body
        );
        let row = &reply.body["ChannelMembership"];
        assert_eq!(
            row["ChannelSummary"]["ChannelArn"].as_str(),
            Some(channel.as_str()),
            "case {case:?}: wrong ChannelArn on the channel summary, body {:?}",
            reply.body
        );
        assert_eq!(
            row["ChannelSummary"]["Name"].as_str(),
            Some(case),
            "case {case:?}: wrong Name on the channel summary, body {:?}",
            reply.body
        );
        assert_eq!(
            row["ChannelSummary"]["Mode"].as_str(),
            Some(mode),
            "case {case:?}: wrong Mode on the channel summary, body {:?}",
            reply.body
        );
        assert_eq!(
            row["ChannelSummary"]["Privacy"].as_str(),
            Some(privacy),
            "case {case:?}: wrong Privacy on the channel summary, body {:?}",
            reply.body
        );
        assert_eq!(
            row["AppInstanceUserMembershipSummary"]["Type"].as_str(),
            Some(kind),
            "case {case:?}: wrong membership Type, body {:?}",
            reply.body
        );
        // The channel has no `ElasticChannelConfiguration`, so its memberships are placed
        // in no sub-channel; and nothing has marked the channel read, which is the only
        // thing that gives a membership a `ReadMarkerTimestamp`.
        assert!(
            row["AppInstanceUserMembershipSummary"]["SubChannelId"].is_null(),
            "case {case:?}: a membership of a channel with no sub-channels must report no \
             SubChannelId, body {:?}",
            reply.body
        );
        assert!(
            row["AppInstanceUserMembershipSummary"]["ReadMarkerTimestamp"].is_null(),
            "case {case:?}: a channel nothing marked as read must report no \
             ReadMarkerTimestamp, body {:?}",
            reply.body
        );

        // The listing of every channel the identity is a part of reports the SAME row for
        // this channel: one projection answers both. The listing is asked AS the identity,
        // because reading another identity's memberships is reserved for an administrator
        // of its app instance — a rule the model states on the listing and on no part of
        // this channel-scoped read.
        let listing = list(&emulator, member, member).await;
        assert_eq!(
            listing.status, 200,
            "case {case:?}: the listing must answer 200, got {} {:?}",
            listing.status, listing.body
        );
        assert_eq!(
            listed_row(&listing, &channel).as_ref(),
            Some(row),
            "case {case:?}: the read and the listing must report the same row, read {:?}, \
             listing {:?}",
            reply.body,
            listing.body
        );

        // The member reads its OWN membership the same way, and the read changes nothing a
        // later reader sees: the same request answers the same way.
        let own = describe(&emulator, member, &channel, member).await;
        assert_eq!(
            own.status, 200,
            "case {case:?}: the identity must read its own membership, got {} {:?}",
            own.status, own.body
        );
        let again = describe(&emulator, CREATOR, &channel, member).await;
        assert_eq!(
            again.body["ChannelMembership"], *row,
            "case {case:?}: a repeated read must report the same row, body {:?}",
            again.body
        );
    }
}

/// RULE: the row reports the SUB-CHANNEL the membership was placed in, which only an
/// ELASTIC channel's memberships have; on a channel with no `ElasticChannelConfiguration`
/// the row carries no `SubChannelId`.
///
/// The rows span the two kinds of channel that differ along the rule: an ELASTIC one, whose
/// members are placed in sub-channels, and a channel with no elastic configuration.
#[tokio::test]
async fn the_read_reports_the_sub_channel_the_membership_was_placed_in() {
    let emulator = Emulator::new();
    let mut placements: Vec<(&str, String, Option<String>)> = Vec::new();
    for (case, token, elastic) in [
        (
            "an elastic channel, whose members are placed in sub-channels",
            "elastic-described",
            // The bounds the model admits on `ElasticChannelConfiguration`
            // (`smithy_query(query="shape", shape="ElasticChannelConfiguration")`:
            // `MaximumSubChannels` min 2, `TargetMembershipsPerSubChannel` min 2,
            // `MinimumMembershipPercentage` range 1..40).
            Some(json!({
                "MaximumSubChannels": 2,
                "TargetMembershipsPerSubChannel": 2,
                "MinimumMembershipPercentage": 40,
            })),
        ),
        (
            "a channel with no elastic configuration, which has no sub-channels",
            "plain-described",
            None,
        ),
    ] {
        let mut body = json!({
            "AppInstanceArn": APP_INSTANCE,
            "Name": case,
            "Mode": "UNRESTRICTED",
            "Privacy": "PUBLIC",
            "ClientRequestToken": token,
        });
        if let Some(elastic) = elastic {
            body["ElasticChannelConfiguration"] = elastic;
        }
        let created = emulator.call(CREATOR, "POST", "/channels", Some(&body)).await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: CreateChannel must answer 201, got {} {:?}",
            created.status, created.body
        );
        let channel = created.body["ChannelArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: CreateChannel must return a ChannelArn"))
            .to_string();
        // The placement is the create's own answer, so the read is asserted against what
        // the write reported rather than against a value this test chose.
        let placed = join(&emulator, case, &channel, MEMBER, "DEFAULT").await;
        placements.push((case, channel, placed));
    }
    // The elastic channel placed the member somewhere and the plain one placed it nowhere:
    // without that the assertions below would agree trivially.
    assert!(
        placements[0].2.is_some() && placements[1].2.is_none(),
        "the elastic channel must place the member in a sub-channel and the plain one must \
         not, got {placements:?}"
    );

    for (case, channel, placed) in &placements {
        let reply = describe(&emulator, MEMBER, channel, MEMBER).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: the read must answer 200, got {} {:?}",
            reply.status, reply.body
        );
        let reported = reply.body["ChannelMembership"]["AppInstanceUserMembershipSummary"]
            ["SubChannelId"]
            .as_str()
            .map(str::to_string);
        assert_eq!(
            reported.as_deref(),
            placed.as_deref(),
            "case {case:?}: the read must report the sub-channel the membership was placed \
             in, body {:?}",
            reply.body
        );
    }
}

/// RULE: a membership the addressed channel does not hold, and a channel the caller may not
/// read, are the modelled 403 — the read discloses nothing about either.
///
/// The rows span every way such a read fails: an identity that never joined the channel, a
/// membership the channel no longer holds because its member was banned, an identity whose
/// membership was removed, a PRIVATE channel the caller is not in, a caller banned from the
/// channel it reads, and a channel ARN this store never minted.
#[tokio::test]
async fn a_membership_the_channel_does_not_hold_and_a_channel_the_caller_cannot_read_are_refused()
{
    let emulator = Emulator::new();

    // An identity that never joined a channel the caller CAN read.
    let public = emulator
        .channel("a public channel", "refusal-public", "UNRESTRICTED", "PUBLIC")
        .await;
    join(&emulator, "the member of the public channel", &public, MEMBER, "DEFAULT").await;

    // A membership the channel no longer holds because its member was BANNED out of it.
    let banned_out = emulator
        .channel("a channel with a banned member", "refusal-ban", "UNRESTRICTED", "PUBLIC")
        .await;
    join(&emulator, "the member about to be banned", &banned_out, MEMBER, "DEFAULT").await;
    let ban = emulator
        .call(
            CREATOR,
            "POST",
            &format!("/channels/{}/bans", encode(&banned_out)),
            Some(&json!({ "MemberArn": MEMBER })),
        )
        .await;
    assert_eq!(
        ban.status, 201,
        "CreateChannelBan must answer 201, got {} {:?}",
        ban.status, ban.body
    );

    // A membership the channel no longer holds because it was REMOVED.
    let removed = emulator
        .channel("a channel a member left", "refusal-removed", "UNRESTRICTED", "PUBLIC")
        .await;
    join(&emulator, "the member about to be removed", &removed, MEMBER, "DEFAULT").await;
    let left = emulator
        .call(
            CREATOR,
            "DELETE",
            &format!(
                "/channels/{}/memberships/{}",
                encode(&removed),
                encode(MEMBER)
            ),
            None,
        )
        .await;
    assert_eq!(
        left.status, 204,
        "DeleteChannelMembership must answer 204, got {} {:?}",
        left.status, left.body
    );

    // A PRIVATE channel, readable only by its own members and moderators.
    let private = emulator
        .channel("a private channel", "refusal-private", "UNRESTRICTED", "PRIVATE")
        .await;
    join(&emulator, "the member of the private channel", &private, MEMBER, "DEFAULT").await;

    // A channel ARN of the right shape that this store never minted.
    let unminted = format!("{APP_INSTANCE}/channel/never-created");

    for (case, bearer, channel, user, message) in [
        (
            "an identity that never joined the channel",
            CREATOR,
            public.clone(),
            OUTSIDER,
            INSUFFICIENT_ACCESS,
        ),
        (
            "a member banned out of the channel",
            CREATOR,
            banned_out.clone(),
            MEMBER,
            INSUFFICIENT_ACCESS,
        ),
        (
            "a membership that was removed",
            CREATOR,
            removed.clone(),
            MEMBER,
            INSUFFICIENT_ACCESS,
        ),
        (
            "a private channel the caller is not in",
            OUTSIDER,
            private.clone(),
            MEMBER,
            INSUFFICIENT_ACCESS,
        ),
        (
            "a caller banned from the channel it reads",
            MEMBER,
            banned_out.clone(),
            MEMBER,
            BANNED,
        ),
        (
            "a channel ARN this store never minted",
            CREATOR,
            unminted.clone(),
            MEMBER,
            INSUFFICIENT_ACCESS,
        ),
    ] {
        let reply = describe(&emulator, bearer, &channel, user).await;
        assert_eq!(
            reply.status, 403,
            "case {case:?}: the read must answer 403, got {} {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "ForbiddenException",
            "case {case:?}: wrong error code, body {:?}",
            reply.body
        );
        assert_eq!(
            reply.error_message(),
            message,
            "case {case:?}: wrong refusal sentence, body {:?}",
            reply.body
        );
    }
}

/// RULE: an ARN-typed member whose value cannot name the KIND it addresses is refused on the
/// input — the identity and channel members with the modelled 400, the `x-amz-chime-bearer`
/// header with the modelled 401 — before anything about a channel is decided.
///
/// The rows span what such a value can name: a channel of this service, the app instance
/// itself, another resource of this family, and an ARN outside this service's app-instance
/// scope altogether.
#[tokio::test]
async fn an_arn_that_names_the_wrong_kind_is_refused_on_the_input() {
    let emulator = Emulator::new();
    let channel = emulator
        .channel("a channel to read a membership on", "arn-kinds-read", "UNRESTRICTED", "PUBLIC")
        .await;
    join(&emulator, "the member read about", &channel, MEMBER, "DEFAULT").await;

    for (case, value, message) in [
        ("a channel of this service", channel.clone(), INVALID_CHANNEL_ARN),
        (
            "the app instance itself",
            APP_INSTANCE.to_string(),
            INVALID_APP_INSTANCE_USER_ARN,
        ),
        (
            "another resource of this family",
            "arn:aws:chime:us-east-1:111122223333:meeting/m-1".to_string(),
            INVALID_ARN,
        ),
        (
            "another vendor's resource",
            "arn:aws:s3:::a-bucket".to_string(),
            INVALID_ARN,
        ),
    ] {
        let as_user = describe(&emulator, CREATOR, &channel, &value).await;
        assert_eq!(
            as_user.status, 400,
            "case {case:?}: an AppInstanceUserArn naming that must answer 400, got {} {:?}",
            as_user.status, as_user.body
        );
        assert_eq!(
            as_user.error_code(),
            "BadRequestException",
            "case {case:?}: wrong error code, body {:?}",
            as_user.body
        );
        assert_eq!(
            as_user.error_message(),
            message,
            "case {case:?}: wrong refusal sentence, body {:?}",
            as_user.body
        );

        // The same value in the BEARER leaves the request with no caller at all, which is
        // the 401 rather than a decision about the member.
        let as_bearer = describe(&emulator, &value, &channel, MEMBER).await;
        assert_eq!(
            as_bearer.status, 401,
            "case {case:?}: a bearer naming that must answer 401, got {} {:?}",
            as_bearer.status, as_bearer.body
        );
        assert_eq!(
            as_bearer.error_code(),
            "UnauthorizedClientException",
            "case {case:?}: wrong error code for the bearer, body {:?}",
            as_bearer.body
        );
        assert_eq!(
            as_bearer.error_message(),
            INVALID_BEARER,
            "case {case:?}: wrong refusal sentence for the bearer, body {:?}",
            as_bearer.body
        );
    }

    // A `ChannelArn` member that names anything but a channel is refused for the kind it
    // had to name, whatever it does name.
    for (case, value) in [
        ("an app instance identity", MEMBER.to_string()),
        ("the app instance itself", APP_INSTANCE.to_string()),
        (
            "a channel flow of this service",
            format!("{APP_INSTANCE}/channel-flow/cf-1"),
        ),
        ("another vendor's resource", "arn:aws:s3:::a-bucket".to_string()),
    ] {
        let reply = describe(&emulator, CREATOR, &value, MEMBER).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: a ChannelArn naming that must answer 400, got {} {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "BadRequestException",
            "case {case:?}: wrong error code for the channel member, body {:?}",
            reply.body
        );
        assert_eq!(
            reply.error_message(),
            INVALID_CHANNEL_ARN,
            "case {case:?}: wrong refusal sentence for the channel member, body {:?}",
            reply.body
        );
    }
}
