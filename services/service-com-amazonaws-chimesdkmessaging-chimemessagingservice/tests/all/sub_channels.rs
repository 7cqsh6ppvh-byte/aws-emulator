// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the Chime SDK Messaging SUB-CHANNEL slice: how an ELASTIC
//! channel's memberships are placed across its sub-channels, and what `ListSubChannels`
//! reports about them.
//!
//! Every case drives real HTTP through the production router — restJson1 request on the
//! wire in, restJson1 response out — and every answer is computed from the one persisted
//! channel store: the sub-channels `CreateChannel` and `CreateChannelMembership` placed
//! members in are the ones `ListSubChannels` pages, the `SubChannelId` a create reports is
//! the one `DescribeChannelMembership` reports back, and a `MembershipCount` is the number
//! of memberships the store still holds for that sub-channel.
//!
//! Each test states the RULE it pins and exercises a TABLE spanning what that rule
//! generalises over — several `ElasticChannelConfiguration` shapes (differing in
//! `MaximumSubChannels` and `TargetMembershipsPerSubChannel`), membership counts from one
//! to past the channel's whole capacity, every `MaxResults` page size that divides the
//! listing differently, both `ChannelMode` and both `ChannelPrivacy` values, and every
//! role a caller can hold — so a hardcoded answer cannot pass.

use serde_json::{json, Value};

use crate::channel_membership::{Emulator, Reply, APP_INSTANCE, CREATOR, MEMBER, OUTSIDER};
use crate::channel_messaging::encode;
// ONE statement of the sentence a non-elastic channel's listing is refused with: the
// refusal suite beside this one states it, and this suite reads it from there.
use crate::sub_channel_refusals::NOT_AN_ELASTIC_CHANNEL;

/// One `ElasticChannelConfiguration`, as the model's own bounds admit it
/// (`smithy_query(query="shape", shape="ElasticChannelConfiguration")`: `MaximumSubChannels`
/// min 2, `TargetMembershipsPerSubChannel` min 2, `MinimumMembershipPercentage` range
/// 1..40).
///
/// `pub(crate)` so the refusal suite beside this one builds its elastic channels from the
/// same statement of the model's bounds.
pub(crate) fn configuration(maximum_sub_channels: usize, target: usize) -> Value {
    json!({
        "MaximumSubChannels": maximum_sub_channels,
        "TargetMembershipsPerSubChannel": target,
        "MinimumMembershipPercentage": 40,
    })
}

/// The ARN of the `AppInstanceUser` numbered `index`, so a case can name as many distinct
/// members as its table needs.
pub(crate) fn member(index: usize) -> String {
    format!("{APP_INSTANCE}/user/member{index}")
}

/// Create a channel as [`CREATOR`], with `elastic` as its `ElasticChannelConfiguration`
/// when the case wants an elastic one, and answer its ARN.
///
/// `pub(crate)` so the refusal suite beside this one drives channels of both kinds through
/// one creator rather than copying it.
pub(crate) async fn channel(
    emulator: &Emulator,
    label: &str,
    token: &str,
    mode: &str,
    privacy: &str,
    elastic: Option<Value>,
) -> String {
    let mut body = json!({
        "AppInstanceArn": APP_INSTANCE,
        "Name": label,
        "Mode": mode,
        "Privacy": privacy,
        "ClientRequestToken": token,
    });
    if let Some(elastic) = elastic {
        body["ElasticChannelConfiguration"] = elastic;
    }
    let reply = emulator.call(CREATOR, "POST", "/channels", Some(&body)).await;
    assert_eq!(
        reply.status, 201,
        "case {label:?}: CreateChannel must answer 201, got {} {:?}",
        reply.status, reply.body
    );
    reply.body["ChannelArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {label:?}: CreateChannel must return a ChannelArn"))
        .to_string()
}

/// Add `who` to `channel` as a DEFAULT member, called by `bearer`.
pub(crate) async fn add_member(
    emulator: &Emulator,
    bearer: &str,
    channel: &str,
    who: &str,
) -> Reply {
    emulator
        .call(
            bearer,
            "POST",
            &format!("/channels/{}/memberships", encode(channel)),
            Some(&json!({ "MemberArn": who, "Type": "DEFAULT" })),
        )
        .await
}

/// `ListSubChannels` on `channel` as `bearer`, with the query the case appends.
pub(crate) async fn list_sub_channels(
    emulator: &Emulator,
    bearer: &str,
    channel: &str,
    query: &str,
) -> Reply {
    emulator
        .call(
            bearer,
            "GET",
            &format!("/channels/{}/subchannels{query}", encode(channel)),
            None,
        )
        .await
}

/// The `(SubChannelId, MembershipCount)` rows of a `ListSubChannels` answer, in the order
/// the listing reported them.
fn rows(reply: &Reply, case: &str) -> Vec<(String, i64)> {
    assert_eq!(
        reply.status, 200,
        "case {case}: ListSubChannels must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    reply.body["SubChannels"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case}: ListSubChannels must carry SubChannels, got {:?}",
                reply.body
            )
        })
        .iter()
        .map(|row| {
            let id = row["SubChannelId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: a row must carry a SubChannelId, got {row:?}"))
                .to_string();
            let count = row["MembershipCount"].as_i64().unwrap_or_else(|| {
                panic!("case {case}: a row must carry a MembershipCount, got {row:?}")
            });
            (id, count)
        })
        .collect()
}

/// The `SubChannelId` `DescribeChannelMembership` reports for `who`, read as `CREATOR`.
async fn described_sub_channel(
    emulator: &Emulator,
    channel: &str,
    who: &str,
    case: &str,
) -> Option<String> {
    let reply = emulator
        .call(
            CREATOR,
            "GET",
            &format!(
                "/channels/{}/memberships/{}",
                encode(channel),
                encode(who)
            ),
            None,
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case}: DescribeChannelMembership must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    reply.body["ChannelMembership"]["SubChannelId"]
        .as_str()
        .map(str::to_string)
}

/// Assert every reported sub-channel id fits the modelled `SubChannelId`
/// (`smithy_query(query="shape", shape="SubChannelId")`: `len 1..128`, pattern
/// `^[-_a-zA-Z0-9]*$`) and that no id is reported twice.
fn assert_ids_are_well_formed(listed: &[(String, i64)], case: &str) {
    for (id, _) in listed {
        assert!(
            (1..=128).contains(&id.chars().count())
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "case {case}: {id:?} is not a modelled SubChannelId (len 1..128, ^[-_a-zA-Z0-9]*$)"
        );
    }
    let mut ids: Vec<&String> = listed.iter().map(|(id, _)| id).collect();
    ids.sort_unstable();
    let unique = ids.len();
    ids.dedup();
    assert_eq!(
        ids.len(),
        unique,
        "case {case}: a sub-channel must be reported once, got {listed:?}"
    );
}

/// RULE: an elastic channel's members are placed across its SUB-CHANNELS as its
/// `ElasticChannelConfiguration` directs — a sub-channel holds at most
/// `TargetMembershipsPerSubChannel` members, the emptiest one under that target takes the
/// next member, and a further sub-channel is created only once every one of them is at the
/// target — and `ListSubChannels` reports each sub-channel of the channel with the number
/// of memberships placed in it. The placement a create reports is the one every later
/// reader of that membership reports, and listing changes nothing a later caller sees.
///
/// The rows span four configurations, differing in both `MaximumSubChannels` and
/// `TargetMembershipsPerSubChannel`, and the listing is re-checked after EVERY member is
/// added, so the sub-channel count, the per-sub-channel counts and the total all have to
/// follow the configuration rather than any one recorded number.
#[tokio::test]
async fn members_of_an_elastic_channel_are_placed_across_its_sub_channels() {
    struct Case {
        label: &'static str,
        maximum_sub_channels: usize,
        target: usize,
        members: usize,
    }
    let cases = [
        Case {
            label: "two sub-channels of two, filled to capacity",
            maximum_sub_channels: 2,
            target: 2,
            members: 4,
        },
        Case {
            label: "three sub-channels of two",
            maximum_sub_channels: 3,
            target: 2,
            members: 5,
        },
        Case {
            label: "two sub-channels of five",
            maximum_sub_channels: 2,
            target: 5,
            members: 7,
        },
        Case {
            label: "four sub-channels of three",
            maximum_sub_channels: 4,
            target: 3,
            members: 10,
        },
    ];

    let emulator = Emulator::new();
    for (index, case) in cases.iter().enumerate() {
        let label = case.label;
        let channel_arn = channel(
            &emulator,
            label,
            &format!("elastic-{index}"),
            "RESTRICTED",
            "PUBLIC",
            Some(configuration(case.maximum_sub_channels, case.target)),
        )
        .await;

        // The channel's creator MODERATES it, and the model makes a moderator's
        // sub-channel the one the request names, so the service places it in none: an
        // elastic channel whose only membership is its creator's has no sub-channel yet.
        let listed = rows(
            &list_sub_channels(&emulator, CREATOR, &channel_arn, "").await,
            label,
        );
        assert_eq!(
            listed,
            Vec::new(),
            "case {label}: before any member joins, the channel has no sub-channels, got {listed:?}"
        );
        assert_eq!(
            described_sub_channel(&emulator, &channel_arn, CREATOR, label).await,
            None,
            "case {label}: the creator moderates the channel, so no sub-channel is placed for it"
        );

        for joined in 1..=case.members {
            let who = member(joined);
            let added = add_member(&emulator, CREATOR, &channel_arn, &who).await;
            assert_eq!(
                added.status, 201,
                "case {label} / member {joined}: CreateChannelMembership must answer 201, got {} {:?}",
                added.status, added.body
            );
            let placed = added.body["SubChannelId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {label} / member {joined}: an elastic channel's membership must report \
                         the SubChannelId it was placed in, got {:?}",
                        added.body
                    )
                })
                .to_string();

            let reply = list_sub_channels(&emulator, CREATOR, &channel_arn, "").await;
            let listed = rows(&reply, label);
            assert_eq!(
                reply.body["ChannelArn"].as_str(),
                Some(channel_arn.as_str()),
                "case {label} / member {joined}: the listing must report the channel it was asked \
                 about, got {:?}",
                reply.body
            );
            assert_ids_are_well_formed(&listed, label);

            // The sub-channel count follows the target: every sub-channel but the newest
            // is at the target, so the channel holds exactly as many as the members need.
            let expected_sub_channels = joined.div_ceil(case.target);
            assert_eq!(
                listed.len(),
                expected_sub_channels,
                "case {label} / member {joined}: {joined} members at a target of {} need \
                 {expected_sub_channels} sub-channels, got {listed:?}",
                case.target
            );
            let total: i64 = listed.iter().map(|(_, count)| count).sum();
            assert_eq!(
                total,
                i64::try_from(joined).expect("the member count fits an i64"),
                "case {label} / member {joined}: the counts must total the members placed, got \
                 {listed:?}"
            );
            for (id, count) in &listed {
                assert!(
                    *count >= 1
                        && *count <= i64::try_from(case.target).expect("the target fits an i64"),
                    "case {label} / member {joined}: sub-channel {id:?} holds {count} members, \
                     outside 1..={}",
                    case.target
                );
            }
            assert!(
                listed.iter().any(|(id, _)| *id == placed),
                "case {label} / member {joined}: the sub-channel {placed:?} the create reported \
                 must be one the listing reports, got {listed:?}"
            );
            assert_eq!(
                described_sub_channel(&emulator, &channel_arn, &who, label).await,
                Some(placed.clone()),
                "case {label} / member {joined}: DescribeChannelMembership must report the \
                 sub-channel the create placed the member in"
            );

            // Listing is a READ: asking twice reports the same sub-channels and counts.
            let again = rows(
                &list_sub_channels(&emulator, CREATOR, &channel_arn, "").await,
                label,
            );
            assert_eq!(
                again, listed,
                "case {label} / member {joined}: listing the sub-channels must not change what a \
                 later caller sees"
            );
        }
    }
}

/// RULE: the capacity an `ElasticChannelConfiguration` sets is `MaximumSubChannels` ×
/// `TargetMembershipsPerSubChannel` members; a member the channel has nowhere to place is
/// refused with the modelled `ResourceLimitExceededException` and nothing is written for
/// it, so the listing still reports the capacity the channel was filled to.
///
/// The rows span three configurations whose capacities are reached with different numbers of
/// sub-channels and different targets.
#[tokio::test]
async fn a_member_past_the_configured_capacity_is_refused() {
    let cases = [
        ("two sub-channels of two", 2usize, 2usize),
        ("three sub-channels of two", 3, 2),
        ("two sub-channels of three", 2, 3),
    ];

    let emulator = Emulator::new();
    for (index, (label, maximum_sub_channels, target)) in cases.iter().enumerate() {
        let capacity = maximum_sub_channels * target;
        let channel_arn = channel(
            &emulator,
            label,
            &format!("capacity-{index}"),
            "RESTRICTED",
            "PUBLIC",
            Some(configuration(*maximum_sub_channels, *target)),
        )
        .await;
        for joined in 1..=capacity {
            let added = add_member(&emulator, CREATOR, &channel_arn, &member(joined)).await;
            assert_eq!(
                added.status, 201,
                "case {label} / member {joined}: a member inside the capacity must be accepted, \
                 got {} {:?}",
                added.status, added.body
            );
        }

        let refused = add_member(&emulator, CREATOR, &channel_arn, &member(capacity + 1)).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (400, "ResourceLimitExceededException"),
            "case {label}: the member past the {capacity}-member capacity must be the modelled \
             quota refusal, got {} {:?}",
            refused.status,
            refused.body
        );

        let listed = rows(
            &list_sub_channels(&emulator, CREATOR, &channel_arn, "").await,
            label,
        );
        let total: i64 = listed.iter().map(|(_, count)| count).sum();
        assert_eq!(
            (listed.len(), total),
            (
                *maximum_sub_channels,
                i64::try_from(capacity).expect("the capacity fits an i64")
            ),
            "case {label}: the refused member must leave the channel at its capacity, got \
             {listed:?}"
        );
    }
}

/// RULE: only an ELASTIC channel has sub-channels, so a channel created without an
/// `ElasticChannelConfiguration` places no membership in one — and the sub-channel listing,
/// which the model documents over an elastic channel, refuses such a channel with the
/// modelled `ForbiddenException` instead of reporting a page.
///
/// The rows span both `ChannelMode` and both `ChannelPrivacy` values: elasticity is the
/// only property that decides this.
#[tokio::test]
async fn a_channel_without_an_elastic_configuration_has_no_sub_channel_listing() {
    let emulator = Emulator::new();
    for (index, (mode, privacy)) in [
        ("UNRESTRICTED", "PUBLIC"),
        ("UNRESTRICTED", "PRIVATE"),
        ("RESTRICTED", "PUBLIC"),
        ("RESTRICTED", "PRIVATE"),
    ]
    .iter()
    .enumerate()
    {
        let label = format!("{mode} {privacy}");
        let channel_arn = channel(
            &emulator,
            &label,
            &format!("standard-{index}"),
            mode,
            privacy,
            None,
        )
        .await;
        for joined in 1..=3 {
            let added = add_member(&emulator, CREATOR, &channel_arn, &member(joined)).await;
            assert_eq!(
                added.status, 201,
                "case {label} / member {joined}: CreateChannelMembership must answer 201, got {} {:?}",
                added.status, added.body
            );
            assert_eq!(
                added.body["SubChannelId"].as_str(),
                None,
                "case {label} / member {joined}: a channel with no sub-channels places the member \
                 in none, got {:?}",
                added.body
            );
            assert_eq!(
                described_sub_channel(&emulator, &channel_arn, &member(joined), &label).await,
                None,
                "case {label} / member {joined}: no membership of a standard channel carries a \
                 SubChannelId"
            );
        }

        let reply = list_sub_channels(&emulator, CREATOR, &channel_arn, "").await;
        assert_eq!(
            (
                reply.status,
                reply.error_code(),
                reply.error_message(),
                reply.body["SubChannels"].as_array(),
            ),
            (403, "ForbiddenException", NOT_AN_ELASTIC_CHANNEL, None),
            "case {label}: a channel with no ElasticChannelConfiguration must refuse the \
             sub-channel listing, got {} {:?}",
            reply.status,
            reply.body
        );
    }
}

/// RULE: a `MembershipCount` is COUNTED from the memberships the store holds, so a member
/// removed from the channel leaves its sub-channel by the same act — and the sub-channel it
/// left, now under the target, is where the next member is placed.
#[tokio::test]
async fn removing_a_member_drops_it_from_its_sub_channels_count() {
    let emulator = Emulator::new();
    let channel_arn = channel(
        &emulator,
        "removal",
        "removal-token",
        "RESTRICTED",
        "PUBLIC",
        Some(configuration(3, 2)),
    )
    .await;
    // Three members at a target of two: two sub-channels, holding two and one.
    let mut placed = Vec::new();
    for joined in 1..=3 {
        let added = add_member(&emulator, CREATOR, &channel_arn, &member(joined)).await;
        placed.push(
            added.body["SubChannelId"]
                .as_str()
                .unwrap_or_else(|| panic!("member {joined} must be placed, got {:?}", added.body))
                .to_string(),
        );
    }
    let before = rows(
        &list_sub_channels(&emulator, CREATOR, &channel_arn, "").await,
        "before the removal",
    );
    assert_eq!(
        before.iter().map(|(_, count)| *count).collect::<Vec<i64>>(),
        vec![2, 1],
        "three members at a target of two fill the first sub-channel and start a second, got \
         {before:?}"
    );

    let removed = emulator
        .call(
            CREATOR,
            "DELETE",
            &format!(
                "/channels/{}/memberships/{}",
                encode(&channel_arn),
                encode(&member(1))
            ),
            None,
        )
        .await;
    assert_eq!(
        removed.status, 204,
        "DeleteChannelMembership must answer 204, got {} {:?}",
        removed.status, removed.body
    );
    let after = rows(
        &list_sub_channels(&emulator, CREATOR, &channel_arn, "").await,
        "after the removal",
    );
    assert_eq!(
        after,
        vec![(placed[0].clone(), 1), (placed[2].clone(), 1)],
        "the removed member must leave its sub-channel's count, got {after:?}"
    );

    // The sub-channel the member left is under the target again, so it takes the next
    // member rather than a third sub-channel being created.
    let rejoined = add_member(&emulator, CREATOR, &channel_arn, &member(4)).await;
    assert_eq!(
        rejoined.body["SubChannelId"].as_str(),
        Some(placed[0].as_str()),
        "the emptiest sub-channel under the target must take the next member, got {:?}",
        rejoined.body
    );
    let refilled = rows(
        &list_sub_channels(&emulator, CREATOR, &channel_arn, "").await,
        "after the rejoin",
    );
    assert_eq!(
        refilled,
        vec![(placed[0].clone(), 2), (placed[2].clone(), 1)],
        "the rejoined member must be counted in the sub-channel that took it, got {refilled:?}"
    );
}

/// RULE: `ListSubChannels` pages its view in one stable order — the order the channel's
/// sub-channels were created — reporting at most `MaxResults` rows and a `NextToken` only
/// while rows remain; a token it ISSUED resumes the listing after the row it ended, and a
/// token this service did not issue is refused HTTP 400 `ValidationException` naming the
/// operation and the reason the token failed.
///
/// The rows span every page size that divides a four-sub-channel listing differently,
/// including one past its length, and four unusable tokens — one that is not the token
/// encoding at all, one too short to carry an envelope id, one wrapped under an envelope
/// this service never issues, and a token it issued with its tail altered.
#[tokio::test]
async fn the_sub_channel_listing_pages_in_a_stable_order_under_its_own_tokens() {
    let emulator = Emulator::new();
    let channel_arn = channel(
        &emulator,
        "paged",
        "paged-token",
        "RESTRICTED",
        "PUBLIC",
        Some(configuration(4, 2)),
    )
    .await;
    for joined in 1..=8 {
        let added = add_member(&emulator, CREATOR, &channel_arn, &member(joined)).await;
        assert_eq!(
            added.status, 201,
            "seeding member {joined}: CreateChannelMembership must answer 201, got {} {:?}",
            added.status, added.body
        );
    }
    let whole = rows(
        &list_sub_channels(&emulator, CREATOR, &channel_arn, "").await,
        "the whole listing",
    );
    assert_eq!(
        whole.len(),
        4,
        "eight members at a target of two fill four sub-channels, got {whole:?}"
    );

    for page_size in [1usize, 2, 3, 4, 50] {
        let case = format!("max-results={page_size}");
        let mut walked: Vec<(String, i64)> = Vec::new();
        let mut query = format!("?max-results={page_size}");
        loop {
            let reply = list_sub_channels(&emulator, CREATOR, &channel_arn, &query).await;
            let page = rows(&reply, &case);
            assert!(
                page.len() <= page_size,
                "case {case}: a page must hold at most {page_size} rows, got {page:?}"
            );
            walked.extend(page);
            match reply.body["NextToken"].as_str() {
                Some(token) => {
                    assert!(
                        walked.len() < whole.len(),
                        "case {case}: a NextToken must be handed out only while rows remain, got \
                         {walked:?}"
                    );
                    query = format!("?max-results={page_size}&next-token={}", encode(token));
                }
                None => break,
            }
        }
        assert_eq!(
            walked, whole,
            "case {case}: walking the pages must report the whole listing, in the listing's own \
             order"
        );
    }

    // A token this store ISSUED, and the same token with its tail replaced: still base64 of
    // the same length, so only the sealed payload behind it fails to open.
    let first_page = list_sub_channels(&emulator, CREATOR, &channel_arn, "?max-results=1").await;
    let issued = first_page.body["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a partial listing must hand out a NextToken, got {first_page:?}"))
        .to_string();
    let altered = format!("{}AAAAAAAA", &issued[..issued.len() - 8]);

    // (case, the token the request carries, the reason the refusal owes it) — the three
    // steps of reading a token back, as this service words each one.
    let unissued: [(&str, &str, &str); 4] = [
        (
            "text that is not a token encoding at all",
            "unissued-00000000000000000000000000000000",
            "decoding error; possible tampering detected",
        ),
        (
            "a token too short to carry an envelope id",
            // base64 of the single byte 0x00.
            "AA==",
            "decoding error; possible tampering detected",
        ),
        (
            "a token wrapped under an envelope schema this service never issues",
            // base64 of the three bytes `zzz`, whose leading two read as 0x7a7a.
            "enp6",
            "invalid payload wrapping schema 31354",
        ),
        (
            "a token this service issued, with its tail altered",
            altered.as_str(),
            "decryption error",
        ),
    ];
    for (case, token, reason) in unissued {
        let reply = list_sub_channels(
            &emulator,
            CREATOR,
            &channel_arn,
            &format!("?next-token={}", encode(token)),
        )
        .await;
        let expected = format!("Pagination token exception in operation 'ListSubChannels': {reason}");
        let message = reply
            .body
            .get("Message")
            .or_else(|| reply.body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("<no message>");
        assert_eq!(
            (reply.status, message),
            (400, expected.as_str()),
            "case {case:?} ({token}): expected HTTP 400 {expected:?}, got {} {:?}",
            reply.status,
            reply.body
        );
    }
}

/// RULE: the model reserves the sub-channel listing for the app instance's admins and the
/// channel's MODERATORS, so a caller that only belongs to the channel — or belongs to
/// nothing — is refused the modelled `ForbiddenException`, and so is a channel ARN this
/// service holds no channel for. The verdict follows the caller's role in the store: a
/// member promoted to moderator lists the sub-channels it was refused a moment earlier.
///
/// (An `AppInstanceAdmin` is the Chime SDK Identity service's resource, so this suite —
/// which mounts the messaging service alone — can only drive the moderator half of the
/// rule.)
#[tokio::test]
async fn only_a_moderator_lists_an_elastic_channels_sub_channels() {
    let emulator = Emulator::new();
    let channel_arn = channel(
        &emulator,
        "roles",
        "roles-token",
        "UNRESTRICTED",
        "PUBLIC",
        Some(configuration(2, 2)),
    )
    .await;
    let added = add_member(&emulator, CREATOR, &channel_arn, MEMBER).await;
    assert_eq!(
        added.status, 201,
        "seeding the member must answer 201, got {} {:?}",
        added.status, added.body
    );

    // (case, the caller, the channel it asks about, the status it is owed)
    let cases: [(&str, &str, String, u16); 4] = [
        ("the creator, which moderates", CREATOR, channel_arn.clone(), 200),
        ("a plain member", MEMBER, channel_arn.clone(), 403),
        ("an outsider", OUTSIDER, channel_arn.clone(), 403),
        (
            "a channel ARN this service holds no channel for",
            CREATOR,
            format!("{APP_INSTANCE}/channel/absent"),
            403,
        ),
    ];
    for (case, caller, asked, status) in &cases {
        let reply = list_sub_channels(&emulator, caller, asked, "").await;
        assert_eq!(
            reply.status, *status,
            "case {case}: expected HTTP {status}, got {} {:?}",
            reply.status, reply.body
        );
        if *status == 403 {
            assert_eq!(
                (reply.error_code(), reply.error_message()),
                (
                    "ForbiddenException",
                    "You do not have sufficient access to perform this action."
                ),
                "case {case}: the refusal must be the modelled ForbiddenException, got {:?}",
                reply.body
            );
        }
    }

    // The member is promoted, and the same call it was refused now reports the listing.
    let promoted = emulator
        .call(
            CREATOR,
            "POST",
            &format!("/channels/{}/moderators", encode(&channel_arn)),
            Some(&json!({ "ChannelModeratorArn": MEMBER })),
        )
        .await;
    assert_eq!(
        promoted.status, 201,
        "CreateChannelModerator must answer 201, got {} {:?}",
        promoted.status, promoted.body
    );
    let listed = rows(
        &list_sub_channels(&emulator, MEMBER, &channel_arn, "").await,
        "the promoted moderator",
    );
    assert_eq!(
        listed.iter().map(|(_, count)| *count).collect::<Vec<i64>>(),
        vec![1],
        "the promoted moderator must read the one sub-channel the member was placed in, got \
         {listed:?}"
    );
}
