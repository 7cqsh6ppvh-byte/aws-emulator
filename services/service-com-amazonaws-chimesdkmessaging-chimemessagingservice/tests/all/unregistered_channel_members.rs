// SPDX-License-Identifier: CC0-1.0

//! A channel admits only members that ARE app instance identities.
//!
//! The rule under test: a `MemberArn` inside the app-instance identity grammar that names
//! no `AppInstanceUser` or `AppInstanceBot` this emulator holds is NOT made a member of a
//! channel — the single-member add fails with the modelled `ForbiddenException` (HTTP 403,
//! `Code` `Forbidden`, "An invalid app instance user ARN was supplied for the input
//! parameter."), and the batch add answers HTTP 200 and reports that member in `Errors`
//! keyed to its own ARN with the same `ErrorCode` and sentence, beside the members it did
//! add. Either way the channel's roster is unchanged for that member, so no later read of
//! the channel reports a member nothing ever created.
//!
//! The rule is not about one member or one call shape, so every case drives a TABLE
//! spanning what it generalises over: both identity kinds a member can be (`/user/<id>`
//! and `/bot/<id>`), an identity that was created and then DELETED, the number of members
//! in one call, where in `MemberArns` the refused entry sits (first, middle, last), a batch
//! in which every entry is refused, a batch that mixes an unregistered member with a BANNED
//! one (whose refusal keeps its own sentence), both `ChannelMembershipType` values and both
//! `ChannelMode` values.
//!
//! Every case drives real HTTP through the production router, and every answer is checked
//! against the persisted roster that `ListChannelMemberships` pages, so a response that
//! reports a member the store does not hold cannot pass. The identities that DO exist are
//! registered in the family's shared identity directory the way Chime SDK Identity
//! registers them ([`crate::channel_membership::Emulator::publish_identity`]); the
//! cross-service suite `core/router/tests/all/chime_identity_name_projection.rs` drives the
//! other half of that hand-off, where the identity travels from a real
//! `CreateAppInstanceUser`.

use serde_json::{json, Value};

use crate::channel_membership::{Emulator, Reply, APP_INSTANCE, CREATOR};
use crate::channel_messaging::encode;

/// One row of the batch table: the case, the members in request order, which of them the
/// channel admits, and which of them are banned.
type BatchRow = (&'static str, Vec<String>, Vec<bool>, Vec<usize>);

/// The sentence a `MemberArn` that names no app instance identity is refused with. Fixed
/// text: neither the ARN nor the channel nor the member is interpolated into it.
const INVALID_APP_INSTANCE_USER_ARN: &str =
    "An invalid app instance user ARN was supplied for the input parameter.";

/// The sentence a member BANNED from the channel is refused with — the other per-member
/// refusal a batch reports, which keeps its own wording.
const BANNED: &str = "App instance user is banned from Channel.";

/// The `ErrorCode` both per-member refusals carry
/// (`smithy_query(query="shape", shape="ErrorCode")`).
const FORBIDDEN: &str = "Forbidden";

/// The ARN of an identity this emulator never created, numbered so a case can name as many
/// distinct ones as its table needs. `kind` is the identity segment an app instance's
/// identities are written under — `user` for an `AppInstanceUser`, `bot` for an
/// `AppInstanceBot` (`smithy_query(query="shape", shape="ChimeArn")` admits both).
fn unregistered(kind: &str, index: usize) -> String {
    format!("{APP_INSTANCE}/{kind}/ghost-{index}")
}

/// The ARN of an identity the case REGISTERS before using it, numbered the same way.
fn registered(emulator: &Emulator, index: usize) -> String {
    let arn = format!("{APP_INSTANCE}/user/real-{index}");
    emulator.publish_identity(&arn);
    arn
}

/// Create a channel as [`CREATOR`] and answer its ARN.
async fn channel(emulator: &Emulator, label: &str, token: &str, mode: &str) -> String {
    emulator.channel(label, token, mode, "PRIVATE").await
}

/// `BatchCreateChannelMembership` on `channel` as `bearer`, with `members` and `Type` named
/// only when the case names one. Nothing here registers an identity: whether each member
/// exists is what the case decides.
async fn batch(
    emulator: &Emulator,
    bearer: &str,
    channel: &str,
    members: &[String],
    membership_type: Option<&str>,
) -> Reply {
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

/// `CreateChannelMembership` on `channel` as `bearer`, for `who`.
async fn add_member(
    emulator: &Emulator,
    bearer: &str,
    channel: &str,
    who: &str,
    membership_type: &str,
) -> Reply {
    emulator
        .call(
            bearer,
            "POST",
            &format!("/channels/{}/memberships", encode(channel)),
            Some(&json!({ "MemberArn": who, "Type": membership_type })),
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
        .map(|member| member["Arn"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The `(MemberArn, ErrorCode, ErrorMessage)` rows of the batch's `Errors`, in the order it
/// reported them.
fn reported_errors(reply: &Reply, case: &str) -> Vec<(String, String, String)> {
    reply.body["Errors"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the answer must carry Errors, got {:?}",
                reply.body
            )
        })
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

/// The member ARNs `ListChannelMemberships` reports for `membership_type`, sorted so a case
/// compares SETS rather than one listing order.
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
    let mut members: Vec<String> = reply.body["ChannelMemberships"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: ListChannelMemberships must carry ChannelMemberships, got {:?}",
                reply.body
            )
        })
        .iter()
        .map(|row| {
            row["Member"]["Arn"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    members.sort();
    members
}

/// RULE: the single-member add refuses a `MemberArn` that names no app instance identity
/// with the modelled 403 and the fixed sentence, and writes nothing — while the same add of
/// a REGISTERED identity is served.
///
/// The rows span both identity kinds, an identity whose registration was deleted, both
/// `ChannelMembershipType` values and both `ChannelMode` values, because the verdict
/// depends on whether the member exists and on nothing else about the request.
#[tokio::test]
async fn the_single_member_add_refuses_a_member_no_identity_was_registered_for() {
    let emulator = Emulator::new();

    // (case, the member, whether it is registered, the type asked for, the channel mode)
    let rows: [(&str, String, bool, &str, &str); 6] = [
        (
            "an AppInstanceUser nothing registered",
            unregistered("user", 1),
            false,
            "DEFAULT",
            "RESTRICTED",
        ),
        (
            "an AppInstanceBot nothing registered",
            unregistered("bot", 2),
            false,
            "DEFAULT",
            "UNRESTRICTED",
        ),
        (
            "an unregistered member asked for as HIDDEN",
            unregistered("user", 3),
            false,
            "HIDDEN",
            "RESTRICTED",
        ),
        (
            "a registered AppInstanceUser",
            registered(&emulator, 1),
            true,
            "DEFAULT",
            "RESTRICTED",
        ),
        (
            "a registered identity asked for as HIDDEN",
            registered(&emulator, 2),
            true,
            "HIDDEN",
            "UNRESTRICTED",
        ),
        (
            "a registered identity whose registration was deleted",
            registered(&emulator, 3),
            false,
            "DEFAULT",
            "RESTRICTED",
        ),
    ];

    for (index, (case, member, admitted, membership_type, mode)) in rows.iter().enumerate() {
        if *case == "a registered identity whose registration was deleted" {
            // The identity existed and was deleted, which leaves nothing to resolve it by —
            // the same answer as one that never existed.
            emulator.forget_identity(member);
        }
        let channel_arn = channel(
            &emulator,
            &format!("single-{index}"),
            &format!("single-token-{index}"),
            mode,
        )
        .await;

        let reply = add_member(&emulator, CREATOR, &channel_arn, member, membership_type).await;
        let actual = (reply.status, reply.error_code(), reply.error_message());
        let expected = if *admitted {
            (201, "", "")
        } else {
            (
                403,
                "ForbiddenException",
                INVALID_APP_INSTANCE_USER_ARN,
            )
        };
        if *admitted {
            assert_eq!(
                reply.status, 201,
                "case {case:?}: CreateChannelMembership must answer 201, got {} {:?}",
                reply.status, reply.body
            );
        } else {
            assert_eq!(
                actual, expected,
                "case {case:?}: expected (status, code, message) = {expected:?}, got {actual:?}"
            );
        }

        // The roster is what every later read of the channel pages: the refused member is
        // absent from it, and the admitted one is in it.
        let listed = listed_members(&emulator, &channel_arn, membership_type, case).await;
        let holds = listed.contains(member);
        assert_eq!(
            holds, *admitted,
            "case {case:?}: expected the roster to hold the member = {admitted}, got \
             {holds} (membership listing {listed:?})"
        );
    }
}

/// RULE: the BATCH add answers HTTP 200 whatever each entry's outcome, reports in `Members`
/// exactly the entries it admitted, and reports every refused entry in `Errors` keyed to
/// that entry's own ARN — `Forbidden` with the invalid-ARN sentence for a member no identity
/// was registered for, and `Forbidden` with the ban's own sentence for a banned one.
///
/// The rows span the batch size, WHERE the refused entry sits in `MemberArns`, both identity
/// kinds, a batch that mixes the two refusal reasons, and the batch in which EVERY entry is
/// refused — which still answers 200, with `Members` empty and one `Errors` entry per
/// request entry.
#[tokio::test]
async fn a_batch_reports_every_member_no_identity_was_registered_for_in_errors() {
    let emulator = Emulator::new();

    // (case, the members in request order, which of them are admitted, which are banned)
    let rows: Vec<BatchRow> = vec![
        (
            "one unregistered member alone",
            vec![unregistered("user", 10)],
            vec![false],
            vec![],
        ),
        (
            "the unregistered member first",
            vec![
                unregistered("user", 11),
                registered(&emulator, 11),
                registered(&emulator, 12),
            ],
            vec![false, true, true],
            vec![],
        ),
        (
            "the unregistered member in the middle",
            vec![
                registered(&emulator, 13),
                unregistered("bot", 12),
                registered(&emulator, 14),
            ],
            vec![true, false, true],
            vec![],
        ),
        (
            "the unregistered member last",
            vec![registered(&emulator, 15), unregistered("user", 13)],
            vec![true, false],
            vec![],
        ),
        (
            "two unregistered members beside a banned one",
            vec![
                unregistered("user", 14),
                unregistered("bot", 15),
                registered(&emulator, 16),
            ],
            vec![false, false, false],
            vec![2],
        ),
        (
            "every entry unregistered",
            vec![
                unregistered("user", 16),
                unregistered("user", 17),
                unregistered("bot", 18),
            ],
            vec![false, false, false],
            vec![],
        ),
        (
            "every entry registered",
            vec![registered(&emulator, 17), registered(&emulator, 18)],
            vec![true, true],
            vec![],
        ),
    ];

    for (index, (case, members, admitted, banned)) in rows.iter().enumerate() {
        let channel_arn = channel(
            &emulator,
            &format!("batch-{index}"),
            &format!("batch-token-{index}"),
            "RESTRICTED",
        )
        .await;
        for slot in banned {
            let reply = ban(&emulator, CREATOR, &channel_arn, &members[*slot]).await;
            assert_eq!(
                reply.status, 201,
                "case {case:?}: CreateChannelBan must answer 201, got {} {:?}",
                reply.status, reply.body
            );
        }

        let reply = batch(&emulator, CREATOR, &channel_arn, members, Some("DEFAULT")).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: BatchCreateChannelMembership must answer 200 whatever each \
             entry's outcome, got {} {:?}",
            reply.status, reply.body
        );

        // `Members` carries exactly the entries that were admitted.
        let expected_members: Vec<String> = members
            .iter()
            .zip(admitted)
            .filter(|(_, admitted)| **admitted)
            .map(|(member, _)| member.clone())
            .collect();
        let reported = reported_members(&reply, case);
        assert_eq!(
            reported, expected_members,
            "case {case:?}: expected Members {expected_members:?}, got {reported:?}"
        );

        // `Errors` carries one entry per refused member, keyed to that member's ARN, with
        // the sentence its own refusal owes.
        let expected_errors: Vec<(String, String, String)> = members
            .iter()
            .enumerate()
            .zip(admitted)
            .filter(|((_, _), admitted)| !**admitted)
            .map(|((slot, member), _)| {
                let message = if banned.contains(&slot) {
                    BANNED
                } else {
                    INVALID_APP_INSTANCE_USER_ARN
                };
                (member.clone(), FORBIDDEN.to_string(), message.to_string())
            })
            .collect();
        let errors = reported_errors(&reply, case);
        assert_eq!(
            errors, expected_errors,
            "case {case:?}: expected Errors {expected_errors:?}, got {errors:?}"
        );

        // And the roster the listing pages holds exactly the admitted members beside the
        // channel's creator: a refused entry reached neither the answer nor the store.
        let mut expected_roster = expected_members.clone();
        expected_roster.push(CREATOR.to_string());
        expected_roster.sort();
        let listed = listed_members(&emulator, &channel_arn, "DEFAULT", case).await;
        assert_eq!(
            listed, expected_roster,
            "case {case:?}: expected the roster {expected_roster:?}, got {listed:?}"
        );
    }
}

/// RULE: the batch's refusal of an unregistered member is a per-MEMBER verdict, so it
/// neither fails the call nor hides what the call did for the other members — the members it
/// admitted are readable through `DescribeChannelMembership`, and the refused one is not
/// there at all.
#[tokio::test]
async fn a_refused_entry_leaves_the_members_the_batch_admitted_readable() {
    let emulator = Emulator::new();
    let channel_arn = channel(&emulator, "mixed", "mixed-token", "RESTRICTED").await;
    let admitted = registered(&emulator, 30);
    let refused = unregistered("user", 30);

    let reply = batch(
        &emulator,
        CREATOR,
        &channel_arn,
        &[refused.clone(), admitted.clone()],
        None,
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "BatchCreateChannelMembership must answer 200, got {} {:?}",
        reply.status, reply.body
    );

    // (case, the member, whether DescribeChannelMembership resolves it)
    for (case, member, resolved) in [
        ("the member the batch admitted", &admitted, true),
        ("the member the batch refused", &refused, false),
    ] {
        let described: Reply = emulator
            .call(
                CREATOR,
                "GET",
                &format!(
                    "/channels/{}/memberships/{}",
                    encode(&channel_arn),
                    encode(member)
                ),
                None,
            )
            .await;
        let actual = described.status;
        // A membership this channel does not hold is refused as forbidden rather than
        // reported as absent, which is the rule that read already follows.
        let expected = if resolved { 200 } else { 403 };
        assert_eq!(
            actual, expected,
            "case {case:?}: expected DescribeChannelMembership to answer {expected}, got \
             {actual} {:?}",
            described.body
        );
        if resolved {
            let reported = described.body["ChannelMembership"]["Member"]["Arn"]
                .as_str()
                .unwrap_or_default();
            assert_eq!(
                reported, member,
                "case {case:?}: expected the membership of {member}, got {reported:?}"
            );
        }
    }

    // The batch's own answer agrees with those reads.
    let reported: Vec<String> = reported_members(&reply, "mixed");
    assert_eq!(
        reported,
        vec![admitted.clone()],
        "expected only the registered member reported as added, got {reported:?}"
    );
    let errors: Vec<(String, String, String)> = reported_errors(&reply, "mixed");
    assert_eq!(
        errors,
        vec![(
            refused.clone(),
            FORBIDDEN.to_string(),
            INVALID_APP_INSTANCE_USER_ARN.to_string()
        )],
        "expected the refused member reported in Errors, got {errors:?}"
    );
    // Nothing invented a second answer for the refused member.
    let body: &Value = &reply.body;
    assert!(
        body["BatchChannelMemberships"]["ChannelArn"]
            .as_str()
            .is_some_and(|arn| arn == channel_arn),
        "expected BatchChannelMemberships to name the channel {channel_arn}, got {body:?}"
    );
}
