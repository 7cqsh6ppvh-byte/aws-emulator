// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the BATCH membership add: `BatchCreateChannelMembership`.
//!
//! Every case drives real HTTP through the production router — restJson1 request on the
//! wire in, restJson1 response out — so nothing here can pass by reading a handler's Rust
//! types directly, and every answer is computed from the one persisted channel store: the
//! members a batch reports as added are the members `ListChannelMemberships`,
//! `DescribeChannelMembership` and `ListSubChannels` report afterwards, and a batch the
//! service refuses leaves that store exactly as it was.
//!
//! Each test states the RULE it pins and exercises a TABLE spanning what the rule
//! generalises over — the number of members in one call, the `ChannelMembershipType` asked
//! for (both values and the omitted member), both `ChannelMode` and both `ChannelPrivacy`
//! values, where in the list a refused member sits, and every role a caller can hold on the
//! channel — so a hardcoded answer cannot pass.

use serde_json::{json, Value};

use crate::channel_membership::{Emulator, Reply, APP_INSTANCE, CREATOR, MEMBER, OUTSIDER};
use crate::channel_messaging::encode;

/// The sentence a member BANNED from the channel is refused with, which the batch reports
/// as that member's `ErrorMessage`.
const BANNED: &str = "App instance user is banned from Channel.";

/// The sentence a `MemberArns` naming the same member more than once is refused with. Fixed
/// text: no repeated ARN and no channel is interpolated into it.
const DUPLICATE_MEMBER_ARNS: &str = "Provided list of member arns contains duplicates.";

/// The sentence a `SubChannelId` on a channel that is NOT elastic is refused with on this
/// path.
const NON_ELASTIC_CHANNEL_ARN: &str = "The Channel ARN supplied is not an Elastic Channel.";

/// The sentence a caller whose role on the channel does not carry the action is refused
/// with.
const INSUFFICIENT_ACCESS: &str = "You do not have sufficient access to perform this action.";

/// The ARN of the `AppInstanceUser` numbered `index`, so a case can name as many distinct
/// members as its table needs.
fn member(index: usize) -> String {
    format!("{APP_INSTANCE}/user/batch{index}")
}

/// One `ElasticChannelConfiguration`, inside the model's own bounds
/// (`smithy_query(query="shape", shape="ElasticChannelConfiguration")`:
/// `MaximumSubChannels` min 2, `TargetMembershipsPerSubChannel` min 2,
/// `MinimumMembershipPercentage` range 1..40).
fn configuration(maximum_sub_channels: usize, target: usize) -> Value {
    json!({
        "MaximumSubChannels": maximum_sub_channels,
        "TargetMembershipsPerSubChannel": target,
        "MinimumMembershipPercentage": 40,
    })
}

/// Create a channel as [`CREATOR`], elastic when the case asks for a configuration, and
/// answer its ARN.
async fn channel(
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

/// `BatchCreateChannelMembership` on `channel` as `bearer`, with the request body the case
/// supplies.
///
/// Every member the body names is first registered in the family's shared identity
/// directory, the way Chime SDK Identity registers an `AppInstanceUser` its caller created:
/// a channel member has to BE an identity, and the rows below are about what the channel
/// does with members that exist. The suite that pins the answer for a member no identity was
/// ever created for is `unregistered_channel_members.rs`.
async fn batch(emulator: &Emulator, bearer: &str, channel: &str, body: &Value) -> Reply {
    for member_arn in body["MemberArns"].as_array().into_iter().flatten() {
        if let Some(member_arn) = member_arn.as_str() {
            emulator.publish_identity(member_arn);
        }
    }
    emulator
        .call(
            bearer,
            "POST",
            &format!(
                "/channels/{}/memberships?operation=batch-create",
                encode(channel)
            ),
            Some(body),
        )
        .await
}

/// The batch request body for `members`, with `Type` named only when the case names one.
fn request(members: &[String], membership_type: Option<&str>) -> Value {
    let mut body = json!({ "MemberArns": members });
    if let Some(membership_type) = membership_type {
        body["Type"] = json!(membership_type);
    }
    body
}

/// Add `who` to `channel` as a DEFAULT member through the SINGLE-member add, which is the
/// other writer of the same membership set. `who` is registered as an identity first, for
/// the reason [`batch`] gives.
async fn add_member(emulator: &Emulator, bearer: &str, channel: &str, who: &str) -> Reply {
    emulator.publish_identity(who);
    emulator
        .call(
            bearer,
            "POST",
            &format!("/channels/{}/memberships", encode(channel)),
            Some(&json!({ "MemberArn": who, "Type": "DEFAULT" })),
        )
        .await
}

/// Ban `who` from `channel`, called by a moderator.
async fn ban(emulator: &Emulator, bearer: &str, channel: &str, who: &str) -> Reply {
    emulator
        .call(
            bearer,
            "POST",
            &format!("/channels/{}/bans", encode(channel)),
            Some(&json!({ "MemberArn": who })),
        )
        .await
}

/// The member ARNs `ListChannelMemberships` reports for `membership_type`, sorted so a case
/// compares SETS rather than one listing order.
async fn listed_members(
    emulator: &Emulator,
    bearer: &str,
    channel: &str,
    membership_type: &str,
    case: &str,
) -> Vec<String> {
    let reply = emulator
        .call(
            bearer,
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
        "case {case}: ListChannelMemberships must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    let mut members: Vec<String> = reply.body["ChannelMemberships"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case}: ListChannelMemberships must carry ChannelMemberships, got {:?}",
                reply.body
            )
        })
        .iter()
        .map(|summary| {
            summary["Member"]["Arn"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case}: every summary carries Member.Arn, got {summary:?}")
                })
                .to_string()
        })
        .collect();
    members.sort();
    members
}

/// The `Members` ARNs the batch reported, in the order it reported them.
fn reported_members(reply: &Reply, case: &str) -> Vec<String> {
    reply.body["BatchChannelMemberships"]["Members"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case}: the answer must carry BatchChannelMemberships.Members, got {:?}",
                reply.body
            )
        })
        .iter()
        .map(|identity| {
            identity["Arn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: every member carries Arn, got {identity:?}"))
                .to_string()
        })
        .collect()
}

/// The `(MemberArn, ErrorCode, ErrorMessage)` rows of the batch's `Errors`, in the order it
/// reported them.
fn reported_errors(reply: &Reply, case: &str) -> Vec<(String, String, String)> {
    reply.body["Errors"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: the answer must carry Errors, got {:?}", reply.body))
        .iter()
        .map(|row| {
            (
                row["MemberArn"].as_str().unwrap_or_default().to_string(),
                row["ErrorCode"].as_str().unwrap_or_default().to_string(),
                row["ErrorMessage"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// One row of [`every_member_a_batch_reports_as_added_is_read_back_from_the_store`]'s
/// table: the case, how many members the call names, the `Type` the request names (`None`
/// for the omitted member), the type the memberships take, and the channel's `Mode` and
/// `Privacy`.
type AddedRow = (
    &'static str,
    usize,
    Option<&'static str>,
    &'static str,
    &'static str,
    &'static str,
);

/// RULE: a batch membership add writes every member it reports as added into the same
/// membership set the single-member add writes, so the next read of the channel —
/// `ListChannelMemberships`, `DescribeChannelMembership` — reports each of them with the
/// type the batch asked for and the caller as the member that invited it.
///
/// The rows span how many members one call names (one, two, three), the
/// `ChannelMembershipType` asked for (both modelled values and the OMITTED member, which
/// adds DEFAULT members) and both `ChannelMode` values beside both `ChannelPrivacy` values,
/// because the write is the same write for all of them.
#[tokio::test]
async fn every_member_a_batch_reports_as_added_is_read_back_from_the_store() {
    let emulator = Emulator::new();

    // (case, how many members, the Type named, the type the memberships take, mode, privacy)
    let rows: [AddedRow; 5] = [
        ("one member, DEFAULT", 1, Some("DEFAULT"), "DEFAULT", "UNRESTRICTED", "PUBLIC"),
        ("two members, DEFAULT", 2, Some("DEFAULT"), "DEFAULT", "RESTRICTED", "PRIVATE"),
        ("three members, DEFAULT", 3, Some("DEFAULT"), "DEFAULT", "UNRESTRICTED", "PRIVATE"),
        ("two members, HIDDEN", 2, Some("HIDDEN"), "HIDDEN", "RESTRICTED", "PUBLIC"),
        ("two members, no Type", 2, None, "DEFAULT", "UNRESTRICTED", "PUBLIC"),
    ];

    for (index, (case, count, named_type, expected_type, mode, privacy)) in
        rows.iter().enumerate()
    {
        let channel_arn = channel(
            &emulator,
            &format!("batch-{index}"),
            &format!("batch-token-{index}"),
            mode,
            privacy,
            None,
        )
        .await;
        // Each row names its OWN members, so one row cannot be satisfied by another's
        // write.
        let members: Vec<String> = (0..*count).map(|slot| member(index * 10 + slot)).collect();

        let reply = batch(
            &emulator,
            CREATOR,
            &channel_arn,
            &request(&members, *named_type),
        )
        .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: BatchCreateChannelMembership must answer 200, got {} {:?}",
            reply.status, reply.body
        );
        let actual = reported_members(&reply, case);
        assert_eq!(
            actual, members,
            "case {case:?}: expected the members added to be {members:?}, got {actual:?}"
        );
        let actual = reported_errors(&reply, case);
        assert!(
            actual.is_empty(),
            "case {case:?}: expected no refused member, got {actual:?}"
        );
        let batch_memberships = &reply.body["BatchChannelMemberships"];
        let actual = (
            batch_memberships["ChannelArn"].as_str().unwrap_or_default(),
            batch_memberships["InvitedBy"]["Arn"].as_str().unwrap_or_default(),
            batch_memberships["Type"].as_str().unwrap_or_default(),
            batch_memberships["SubChannelId"].as_str(),
        );
        assert_eq!(
            actual,
            (channel_arn.as_str(), CREATOR, *expected_type, None),
            "case {case:?}: expected the channel, the inviting caller, the membership type \
             and no sub-channel on a non-elastic channel, got {actual:?}"
        );

        // The listing of the type the batch wrote: the creator is the channel's own first
        // DEFAULT member, so it joins the batch's members in the DEFAULT view and is
        // absent from the HIDDEN one.
        let mut expected = members.clone();
        if *expected_type == "DEFAULT" {
            expected.push(CREATOR.to_string());
        }
        expected.sort();
        let actual = listed_members(&emulator, CREATOR, &channel_arn, expected_type, case).await;
        assert_eq!(
            actual, expected,
            "case {case:?}: expected ListChannelMemberships to report {expected:?}, got \
             {actual:?}"
        );
        // The other view holds none of the batch's members, so the type the batch asked for
        // is the type the store kept.
        let other_type = if *expected_type == "DEFAULT" {
            "HIDDEN"
        } else {
            "DEFAULT"
        };
        let actual = listed_members(&emulator, CREATOR, &channel_arn, other_type, case).await;
        for added in &members {
            assert!(
                !actual.contains(added),
                "case {case:?}: expected {added:?} out of the {other_type} view, got {actual:?}"
            );
        }

        // Round trip through the per-membership read: the batch's write is one membership
        // record each, carrying the type asked for and the caller that invited it.
        for added in &members {
            let described = emulator
                .call(
                    CREATOR,
                    "GET",
                    &format!(
                        "/channels/{}/memberships/{}",
                        encode(&channel_arn),
                        encode(added)
                    ),
                    None,
                )
                .await;
            let membership = &described.body["ChannelMembership"];
            let actual = (
                described.status,
                membership["ChannelArn"].as_str().unwrap_or_default(),
                membership["Member"]["Arn"].as_str().unwrap_or_default(),
                membership["Type"].as_str().unwrap_or_default(),
                membership["InvitedBy"]["Arn"].as_str().unwrap_or_default(),
            );
            assert_eq!(
                actual,
                (200, channel_arn.as_str(), added.as_str(), *expected_type, CREATOR),
                "case {case:?} / {added:?}: expected the membership read back, got {actual:?} \
                 ({:?})",
                described.body
            );
        }
    }
}

/// RULE: a batch answers for EVERY member it names — a member the channel will not take is
/// reported in `Errors` keyed to that member's ARN with the family's `ErrorCode` and the
/// sentence that refusal owes, while every other member of the same call is added, so one
/// refused member neither fails the call nor hides the members that were added.
///
/// The rows span where the refused member sits in the list (first, middle, last) and the
/// batch in which EVERY member is refused, which still answers 200 with an empty `Members`.
#[tokio::test]
async fn a_member_the_channel_refuses_is_reported_in_errors_beside_the_members_added() {
    let emulator = Emulator::new();

    // (case, how many members, which of them are banned)
    let rows: [(&str, usize, &[usize]); 4] = [
        ("the refused member first", 3, &[0]),
        ("the refused member in the middle", 3, &[1]),
        ("the refused member last", 3, &[2]),
        ("every member refused", 2, &[0, 1]),
    ];

    for (index, (case, count, banned)) in rows.iter().enumerate() {
        let channel_arn = channel(
            &emulator,
            &format!("refused-{index}"),
            &format!("refused-token-{index}"),
            "RESTRICTED",
            "PUBLIC",
            None,
        )
        .await;
        let members: Vec<String> = (0..*count)
            .map(|slot| member(100 + index * 10 + slot))
            .collect();
        for slot in *banned {
            let reply = ban(&emulator, CREATOR, &channel_arn, &members[*slot]).await;
            assert_eq!(
                reply.status, 201,
                "case {case:?}: seeding the ban must answer 201, got {} {:?}",
                reply.status, reply.body
            );
        }

        let reply = batch(
            &emulator,
            CREATOR,
            &channel_arn,
            &request(&members, Some("DEFAULT")),
        )
        .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: the batch must still answer 200, got {} {:?}",
            reply.status, reply.body
        );

        let expected_added: Vec<String> = members
            .iter()
            .enumerate()
            .filter(|(slot, _)| !banned.contains(slot))
            .map(|(_, arn)| arn.clone())
            .collect();
        let actual = reported_members(&reply, case);
        assert_eq!(
            actual, expected_added,
            "case {case:?}: expected the members added to be {expected_added:?}, got {actual:?}"
        );
        let expected_errors: Vec<(String, String, String)> = banned
            .iter()
            .map(|slot| {
                (
                    members[*slot].clone(),
                    "Forbidden".to_string(),
                    BANNED.to_string(),
                )
            })
            .collect();
        let actual = reported_errors(&reply, case);
        assert_eq!(
            actual, expected_errors,
            "case {case:?}: expected the refused members reported as {expected_errors:?}, got \
             {actual:?}"
        );

        // The store holds exactly the members the answer reported as added.
        let mut expected = expected_added.clone();
        expected.push(CREATOR.to_string());
        expected.sort();
        let actual = listed_members(&emulator, CREATOR, &channel_arn, "DEFAULT", case).await;
        assert_eq!(
            actual, expected,
            "case {case:?}: expected ListChannelMemberships to report {expected:?}, got \
             {actual:?}"
        );
    }
}

/// RULE: `MemberArns` names a SET of members, so a list that names the same member more
/// than once is refused on the input with HTTP 400 `BadRequestException` and the fixed
/// sentence [`DUPLICATE_MEMBER_ARNS`] — nothing from the request interpolated — and the
/// channel's membership set is left exactly as it was.
///
/// The rows span where the repeat sits (adjacent, apart), how many times it repeats, and a
/// repeat of a member the channel ALREADY holds, because the verdict is a property of the
/// list rather than of the members it names.
#[tokio::test]
async fn a_batch_that_names_the_same_member_twice_is_refused_and_writes_nothing() {
    let emulator = Emulator::new();
    let channel_arn = channel(
        &emulator,
        "duplicates",
        "duplicates-token",
        "RESTRICTED",
        "PUBLIC",
        None,
    )
    .await;
    let seeded = add_member(&emulator, CREATOR, &channel_arn, MEMBER).await;
    assert_eq!(
        seeded.status, 201,
        "seeding the existing member must answer 201, got {} {:?}",
        seeded.status, seeded.body
    );
    let (one, two) = (member(200), member(201));

    let rows: [(&str, Vec<String>); 4] = [
        ("the repeat adjacent", vec![one.clone(), one.clone()]),
        (
            "the repeat apart",
            vec![one.clone(), two.clone(), one.clone()],
        ),
        (
            "the same member three times",
            vec![two.clone(), two.clone(), two.clone()],
        ),
        (
            "a repeat of a member the channel already holds",
            vec![MEMBER.to_string(), one.clone(), MEMBER.to_string()],
        ),
    ];

    for (case, members) in &rows {
        let reply = batch(
            &emulator,
            CREATOR,
            &channel_arn,
            &request(members, Some("DEFAULT")),
        )
        .await;
        let actual = (
            reply.status,
            reply.error_code(),
            reply.error_message(),
            reply.error_type.as_str(),
        );
        assert_eq!(
            actual,
            (
                400,
                "BadRequestException",
                DUPLICATE_MEMBER_ARNS,
                "BadRequestException"
            ),
            "case {case:?} ({members:?}): expected HTTP 400 BadRequestException \
             {DUPLICATE_MEMBER_ARNS:?}, got {actual:?}"
        );

        // Nothing was written: the channel still holds only its creator and the member
        // seeded through the single-member add.
        let expected = {
            let mut expected = vec![CREATOR.to_string(), MEMBER.to_string()];
            expected.sort();
            expected
        };
        let actual = listed_members(&emulator, CREATOR, &channel_arn, "DEFAULT", case).await;
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the membership set unchanged at {expected:?}, got {actual:?}"
        );
    }
}

/// RULE: a `SubChannelId` addresses a SUB-CHANNEL of the channel the request names, and only
/// an ELASTIC channel has any — so a batch that names one on a channel carrying no
/// `ElasticChannelConfiguration` is refused with HTTP 400 `BadRequestException` and the
/// fixed sentence [`NON_ELASTIC_CHANNEL_ARN`], while a batch on an elastic channel places
/// each member it adds in one of that channel's sub-channels and the placement is what every
/// reader of the membership reports.
///
/// The refusal rows span the modelled `SubChannelId` shape (`smithy_query(query="shape",
/// shape="SubChannelId")`: `len 1..128`, pattern `^[-_a-zA-Z0-9]*$`) — the shortest id, one
/// carrying both admitted punctuation characters, and one at the modelled maximum length —
/// because no value from the request reaches the sentence.
#[tokio::test]
async fn a_sub_channel_id_is_refused_on_a_standard_channel_and_an_elastic_batch_is_placed() {
    let emulator = Emulator::new();
    let standard = channel(
        &emulator,
        "standard",
        "standard-token",
        "RESTRICTED",
        "PUBLIC",
        None,
    )
    .await;

    for sub in ["a", "sub-channel_7B", &"s".repeat(128)] {
        let mut body = request(&[member(300)], Some("DEFAULT"));
        body["SubChannelId"] = json!(sub);
        let reply = batch(&emulator, CREATOR, &standard, &body).await;
        let actual = (reply.status, reply.error_code(), reply.error_message());
        assert_eq!(
            actual,
            (400, "BadRequestException", NON_ELASTIC_CHANNEL_ARN),
            "case {sub:?}: expected HTTP 400 BadRequestException {NON_ELASTIC_CHANNEL_ARN:?}, \
             got {actual:?}"
        );
    }
    let actual = listed_members(&emulator, CREATOR, &standard, "DEFAULT", "the refused batches")
        .await;
    assert_eq!(
        actual,
        vec![CREATOR.to_string()],
        "case {:?}: expected the refused batches to have written nothing, got {actual:?}",
        "the refused batches"
    );

    // An ELASTIC channel: every member the batch adds is placed in a sub-channel of it, and
    // the sub-channels the placements created are the ones `ListSubChannels` counts.
    for (index, (case, maximum, target, count)) in [
        ("one sub-channel takes the batch", 4, 4, 3),
        ("the batch spills into a second sub-channel", 4, 2, 3),
    ]
    .into_iter()
    .enumerate()
    {
        let elastic = channel(
            &emulator,
            &format!("elastic-{index}"),
            &format!("elastic-token-{index}"),
            "RESTRICTED",
            "PUBLIC",
            Some(configuration(maximum, target)),
        )
        .await;
        let members: Vec<String> = (0..count)
            .map(|slot| member(400 + index * 10 + slot))
            .collect();
        let reply = batch(
            &emulator,
            CREATOR,
            &elastic,
            &request(&members, Some("DEFAULT")),
        )
        .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: the batch must answer 200, got {} {:?}",
            reply.status, reply.body
        );
        let actual = reported_members(&reply, case);
        assert_eq!(
            actual, members,
            "case {case:?}: expected the members added to be {members:?}, got {actual:?}"
        );

        // Each membership carries the sub-channel it was placed in, and the whole batch
        // fits in `ceil(count / target)` of them.
        let mut placements: Vec<String> = Vec::new();
        for added in &members {
            let described = emulator
                .call(
                    CREATOR,
                    "GET",
                    &format!(
                        "/channels/{}/memberships/{}",
                        encode(&elastic),
                        encode(added)
                    ),
                    None,
                )
                .await;
            let placed = described.body["ChannelMembership"]["SubChannelId"]
                .as_str()
                .map(str::to_string);
            let placed = placed.unwrap_or_else(|| {
                panic!(
                    "case {case:?} / {added:?}: an elastic channel's membership must carry a \
                     SubChannelId, got {:?}",
                    described.body
                )
            });
            placements.push(placed);
        }
        let reported = reply.body["BatchChannelMemberships"]["SubChannelId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            placements.contains(&reported),
            "case {case:?}: expected the reported SubChannelId {reported:?} among the \
             placements {placements:?}"
        );
        let mut distinct = placements.clone();
        distinct.sort();
        distinct.dedup();
        let expected = count.div_ceil(target);
        assert_eq!(
            distinct.len(),
            expected,
            "case {case:?}: expected {expected} sub-channel(s) to hold the batch, got \
             {distinct:?}"
        );

        let sub_channels = emulator
            .call(
                CREATOR,
                "GET",
                &format!("/channels/{}/subchannels", encode(&elastic)),
                None,
            )
            .await;
        let total: i64 = sub_channels.body["SubChannels"]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: ListSubChannels must carry SubChannels, got {:?}",
                    sub_channels.body
                )
            })
            .iter()
            .filter_map(|row| row["MembershipCount"].as_i64())
            .sum();
        let expected = i64::try_from(count).unwrap_or_default();
        assert_eq!(
            (sub_channels.status, total),
            (200, expected),
            "case {case:?}: expected the sub-channels to hold the batch's {expected} \
             memberships, got {} {:?}",
            sub_channels.status,
            sub_channels.body
        );
    }
}

/// RULE: who may add members is the caller's role on the channel — a moderator always, a
/// plain member only on an UNRESTRICTED channel, and a HIDDEN membership only a moderator —
/// so a batch by a caller whose role does not carry the action is refused with HTTP 403
/// `ForbiddenException` and writes nothing, whatever the members it named.
///
/// The rows span every role a caller can hold (the creating moderator, a plain member, an
/// outsider), both `ChannelMode` values and both `ChannelMembershipType` values, because the
/// verdict depends on the caller and the mode and on nothing else about the request.
#[tokio::test]
async fn only_a_caller_whose_role_carries_the_add_may_batch_add() {
    let emulator = Emulator::new();

    // (case, mode, the caller, the Type asked for, the status expected)
    let rows: [(&str, &str, &str, &str, u16); 8] = [
        ("the moderator on UNRESTRICTED", "UNRESTRICTED", CREATOR, "DEFAULT", 200),
        ("the moderator on RESTRICTED", "RESTRICTED", CREATOR, "DEFAULT", 200),
        ("the moderator asking for HIDDEN", "RESTRICTED", CREATOR, "HIDDEN", 200),
        ("a plain member on UNRESTRICTED", "UNRESTRICTED", MEMBER, "DEFAULT", 200),
        ("a plain member on RESTRICTED", "RESTRICTED", MEMBER, "DEFAULT", 403),
        ("a plain member asking for HIDDEN", "UNRESTRICTED", MEMBER, "HIDDEN", 403),
        ("an outsider on UNRESTRICTED", "UNRESTRICTED", OUTSIDER, "DEFAULT", 403),
        ("an outsider on RESTRICTED", "RESTRICTED", OUTSIDER, "DEFAULT", 403),
    ];

    for (index, (case, mode, caller, membership_type, expected_status)) in rows.iter().enumerate()
    {
        let channel_arn = channel(
            &emulator,
            &format!("role-{index}"),
            &format!("role-token-{index}"),
            mode,
            "PUBLIC",
            None,
        )
        .await;
        let seeded = add_member(&emulator, CREATOR, &channel_arn, MEMBER).await;
        assert_eq!(
            seeded.status, 201,
            "case {case:?}: seeding the plain member must answer 201, got {} {:?}",
            seeded.status, seeded.body
        );
        let members = vec![member(500 + index)];

        let reply = batch(
            &emulator,
            caller,
            &channel_arn,
            &request(&members, Some(membership_type)),
        )
        .await;
        assert_eq!(
            reply.status, *expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {} {:?}",
            reply.status, reply.body
        );

        if *expected_status == 403 {
            let actual = (reply.error_code(), reply.error_message());
            assert_eq!(
                actual,
                ("ForbiddenException", INSUFFICIENT_ACCESS),
                "case {case:?}: expected the modelled refusal, got {actual:?}"
            );
        }
        // Written exactly when the role carried the action.
        let listed = listed_members(&emulator, CREATOR, &channel_arn, membership_type, case).await;
        let present = listed.contains(&members[0]);
        assert_eq!(
            present,
            *expected_status == 200,
            "case {case:?}: expected the member present = {}, got {listed:?}",
            *expected_status == 200
        );
    }
}
