// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for ONE invariant of the batch membership add
//! (`BatchCreateChannelMembership`): a channel's membership set holds at most one membership
//! per member.
//!
//! Every case drives real HTTP through the production router — restJson1 request on the wire
//! in, restJson1 response out — so nothing here can pass by reading a handler's Rust types
//! directly, and every answer is computed from the one persisted channel store: what the
//! batch add wrote is what `ListChannelMemberships` and `DescribeChannelMembership` report
//! afterwards.
//!
//! The sibling suite `batch_channel_membership.rs` pins what a batch writes for members the
//! channel does not hold yet, and what it reports for members it refuses. This one pins what
//! a batch does with a member the channel ALREADY holds, over a table spanning how that
//! earlier membership was written (the single-member add, an earlier batch), the
//! `ChannelMembershipType` it was written with, the type the second batch asks for, who
//! issues it, both `ChannelMode` values, and where in the list the member the channel holds
//! sits.

use serde_json::{json, Value};

use crate::channel_membership::{Emulator, Reply, APP_INSTANCE, CREATOR, MEMBER};
use crate::channel_messaging::encode;

/// The ARN of the `AppInstanceUser` numbered `index`, so each row of a table names its own
/// member and no row can be satisfied by another row's write.
fn rejoining_member(index: usize) -> String {
    format!("{APP_INSTANCE}/user/rejoin{index}")
}

/// Add `who` to `channel` through the SINGLE-member add, the other writer of the same
/// membership set. `who` is registered in the family's shared identity directory first,
/// because a channel member has to BE an app instance identity.
async fn add_member(
    emulator: &Emulator,
    bearer: &str,
    channel: &str,
    who: &str,
    membership_type: &str,
) -> Reply {
    emulator.publish_identity(who);
    emulator
        .call(
            bearer,
            "POST",
            &format!("/channels/{}/memberships", encode(channel)),
            Some(&json!({ "MemberArn": who, "Type": membership_type })),
        )
        .await
}

/// `BatchCreateChannelMembership` on `channel` as `bearer`, naming `members` and asking for
/// `membership_type` only when the case names one.
async fn batch(
    emulator: &Emulator,
    bearer: &str,
    channel: &str,
    members: &[String],
    membership_type: Option<&str>,
) -> Reply {
    for member_arn in members {
        emulator.publish_identity(member_arn);
    }
    let mut body = json!({ "MemberArns": members });
    if let Some(membership_type) = membership_type {
        body["Type"] = json!(membership_type);
    }
    emulator
        .call(
            bearer,
            "POST",
            &format!(
                "/channels/{}/memberships?operation=batch-create",
                encode(channel)
            ),
            Some(&body),
        )
        .await
}

/// The ONE membership record `DescribeChannelMembership` reports for `who`.
async fn membership(emulator: &Emulator, channel: &str, who: &str, case: &str) -> Value {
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
        "case {case:?}: DescribeChannelMembership for {who:?} must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    reply.body["ChannelMembership"].clone()
}

/// The member ARNs `ListChannelMemberships` reports for `membership_type`, in the order the
/// listing pages them, so a case can count how many entries one member has.
async fn listed_members(
    emulator: &Emulator,
    channel: &str,
    membership_type: &str,
    case: &str,
) -> Vec<String> {
    let reply = emulator
        .call(
            CREATOR,
            "GET",
            &format!(
                "/channels/{}/memberships?type={membership_type}",
                encode(channel)
            ),
            None,
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: ListChannelMemberships must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    reply.body["ChannelMemberships"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: ListChannelMemberships must carry ChannelMemberships, got {:?}",
                reply.body
            )
        })
        .iter()
        .map(|summary| {
            summary["Member"]["Arn"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: every summary carries Member.Arn, got {summary:?}")
                })
                .to_string()
        })
        .collect()
}

/// The `Members` ARNs the batch reported, in the order it reported them.
fn reported_members(reply: &Reply, case: &str) -> Vec<String> {
    reply.body["BatchChannelMemberships"]["Members"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the answer must carry BatchChannelMemberships.Members, got {:?}",
                reply.body
            )
        })
        .iter()
        .map(|identity| {
            identity["Arn"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: every member carries Arn, got {identity:?}")
                })
                .to_string()
        })
        .collect()
}

/// One row of [`a_member_the_channel_already_holds_keeps_the_membership_it_has`]'s table.
struct Row {
    case: &'static str,
    /// The channel's `ChannelMode`, which decides whether a plain member may add members.
    mode: &'static str,
    /// The `ChannelMembershipType` the earlier membership was written with.
    existing_type: &'static str,
    /// Whether the earlier membership was written by a BATCH add rather than by the
    /// single-member add — both reach the one membership write.
    seeded_by_batch: bool,
    /// The caller that wrote the earlier membership, which is that membership's `InvitedBy`.
    seed_bearer: &'static str,
    /// The caller that issues the second batch, the one that names the member again.
    second_bearer: &'static str,
    /// The `Type` the second batch asks for, `None` for the omitted member.
    requested_type: Option<&'static str>,
    /// How many members the channel does NOT hold yet the second batch names beside it.
    new_members: usize,
    /// Where in that second request's `MemberArns` the member the channel already holds
    /// sits.
    position: usize,
}

/// RULE: a channel's membership set holds at most ONE membership per member, so a batch add
/// that names a member the channel already holds leaves that membership exactly as the
/// earlier add wrote it — the same `Type`, the same `InvitedBy` and the same timestamps — and
/// the channel gains no second entry for that member, while every other member the same call
/// names is added under the type the call asked for.
///
/// The rows span how the earlier membership was written (the single-member add, an earlier
/// batch), the `ChannelMembershipType` it carries, the type the second batch asks for (both
/// modelled values and the omitted member), the caller that issues it (a moderator, a plain
/// member), both `ChannelMode` values, and where in the list the member the channel already
/// holds sits (alone, first, middle, last).
#[tokio::test]
async fn a_member_the_channel_already_holds_keeps_the_membership_it_has() {
    let emulator = Emulator::new();

    let rows = [
        Row {
            case: "a DEFAULT member named again on its own, by a plain member",
            mode: "UNRESTRICTED",
            existing_type: "DEFAULT",
            seeded_by_batch: false,
            seed_bearer: CREATOR,
            second_bearer: MEMBER,
            requested_type: None,
            new_members: 0,
            position: 0,
        },
        Row {
            case: "a HIDDEN member named first, beside two new members",
            mode: "RESTRICTED",
            existing_type: "HIDDEN",
            seeded_by_batch: false,
            seed_bearer: CREATOR,
            second_bearer: CREATOR,
            requested_type: Some("DEFAULT"),
            new_members: 2,
            position: 0,
        },
        Row {
            case: "a DEFAULT member named last, while the batch asks for HIDDEN",
            mode: "RESTRICTED",
            existing_type: "DEFAULT",
            seeded_by_batch: false,
            seed_bearer: CREATOR,
            second_bearer: CREATOR,
            requested_type: Some("HIDDEN"),
            new_members: 1,
            position: 1,
        },
        Row {
            case: "a member an earlier batch wrote, named in the middle",
            mode: "UNRESTRICTED",
            existing_type: "DEFAULT",
            seeded_by_batch: true,
            seed_bearer: MEMBER,
            second_bearer: CREATOR,
            requested_type: Some("DEFAULT"),
            new_members: 2,
            position: 1,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let channel_arn = emulator
            .channel(
                &format!("rejoin-{index}"),
                &format!("rejoin-token-{index}"),
                row.mode,
                "PUBLIC",
            )
            .await;
        // The plain member every row gives the channel, so a row whose caller is one has a
        // membership to call with.
        let seeded = add_member(&emulator, CREATOR, &channel_arn, MEMBER, "DEFAULT").await;
        assert_eq!(
            seeded.status, 201,
            "case {case:?}: seeding the plain member must answer 201, got {} {:?}",
            seeded.status, seeded.body
        );

        // The membership the channel already holds, written either way.
        let held = rejoining_member(index * 10);
        let seeded = if row.seeded_by_batch {
            batch(
                &emulator,
                row.seed_bearer,
                &channel_arn,
                std::slice::from_ref(&held),
                Some(row.existing_type),
            )
            .await
        } else {
            add_member(
                &emulator,
                row.seed_bearer,
                &channel_arn,
                &held,
                row.existing_type,
            )
            .await
        };
        assert_eq!(
            seeded.status,
            if row.seeded_by_batch { 200 } else { 201 },
            "case {case:?}: seeding the membership the channel holds must succeed, got {} {:?}",
            seeded.status,
            seeded.body
        );
        let before = membership(&emulator, &channel_arn, &held, case).await;

        // The second batch names the member the channel holds at the row's position, among
        // members it does not hold yet.
        let mut members: Vec<String> = (0..row.new_members)
            .map(|slot| rejoining_member(index * 10 + 1 + slot))
            .collect();
        members.insert(row.position, held.clone());
        let reply = batch(
            &emulator,
            row.second_bearer,
            &channel_arn,
            &members,
            row.requested_type,
        )
        .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: BatchCreateChannelMembership must answer 200, got {} {:?}",
            reply.status, reply.body
        );
        // The batch answers for every member it names, and a member the channel already
        // holds is not a refusal: it is a member of the channel when the call returns, the
        // same answer the single-member add gives for a member it already holds.
        let actual = reported_members(&reply, case);
        assert_eq!(
            actual, members,
            "case {case:?}: expected the members reported to be {members:?}, got {actual:?}"
        );
        let actual = &reply.body["Errors"];
        assert_eq!(
            actual,
            &json!([]),
            "case {case:?}: expected no refused member, got {actual:?}"
        );

        // The membership the channel already held is untouched: the type it was written
        // with, the caller that invited it, and both of its timestamps.
        let after = membership(&emulator, &channel_arn, &held, case).await;
        let actual = (
            after["Type"].as_str().unwrap_or_default(),
            after["InvitedBy"]["Arn"].as_str().unwrap_or_default(),
        );
        assert_eq!(
            actual,
            (row.existing_type, row.seed_bearer),
            "case {case:?}: expected the held membership to keep its type and inviter, got \
             {actual:?} ({after:?})"
        );
        for field in ["CreatedTimestamp", "LastUpdatedTimestamp"] {
            // The membership carries both timestamps to begin with, so comparing them
            // cannot be satisfied by two absent values.
            assert!(
                before[field].is_number(),
                "case {case:?}: expected the held membership to carry {field}, got {:?}",
                before
            );
            assert_eq!(
                after[field], before[field],
                "case {case:?}: expected {field} unchanged at {:?}, got {:?}",
                before[field], after[field]
            );
        }

        // ONE membership per member: the held member has exactly one entry, in the view of
        // the type it was written with, and none in the other view — whatever the second
        // batch asked for.
        let other_type = if row.existing_type == "DEFAULT" {
            "HIDDEN"
        } else {
            "DEFAULT"
        };
        let listed = listed_members(&emulator, &channel_arn, row.existing_type, case).await;
        let actual = listed.iter().filter(|member| **member == held).count();
        assert_eq!(
            actual, 1,
            "case {case:?}: expected exactly one {} entry for {held:?}, got {actual} in \
             {listed:?}",
            row.existing_type
        );
        let listed = listed_members(&emulator, &channel_arn, other_type, case).await;
        let actual = listed.iter().filter(|member| **member == held).count();
        assert_eq!(
            actual, 0,
            "case {case:?}: expected no {other_type} entry for {held:?}, got {actual} in \
             {listed:?}"
        );

        // The call still did its other work: every member the channel did not hold is a
        // member now, under the type the call asked for.
        let requested_type = row.requested_type.unwrap_or("DEFAULT");
        let listed = listed_members(&emulator, &channel_arn, requested_type, case).await;
        for added in members.iter().filter(|member| **member != held) {
            assert!(
                listed.contains(added),
                "case {case:?}: expected {added:?} in the {requested_type} view, got {listed:?}"
            );
        }
    }
}
