// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `ListChannelMembershipsForAppInstanceUser`: the channels ONE app
//! instance identity is a part of.
//!
//! RULE under test: the listing reports exactly the channels this service holds a
//! membership of the named identity on — the identity `AppInstanceUserArn` names, and the
//! caller itself when the request names none — ordered by channel ARN, each row carrying
//! the channel's own summary beside the TYPE of the membership held on it, paged by
//! `MaxResults` with a `NextToken` this service issued; each row also carrying the
//! sub-channel the membership was placed in, where the channel has one; reading ANOTHER
//! identity's memberships is reserved for an administrator of that identity's app instance.
//!
//! Every case drives real HTTP through the production router — restJson1 request on the
//! wire in, restJson1 response out — and every answer is computed from the one persisted
//! channel store: what `CreateChannel` and `CreateChannelMembership` wrote is what this
//! listing reports.
//!
//! Each table spans what the rule generalises over: both `ChannelMode` values, both
//! `ChannelPrivacy` values, both `ChannelMembershipType` values, both identity kinds an
//! app instance owns (`AppInstanceUser` and `AppInstanceBot`), an elastic channel beside a
//! channel with no `ElasticChannelConfiguration`, page sizes from one row to the modelled
//! maximum, the roles a caller can hold when it asks about someone else, and each way an
//! ARN-typed member or a continuation token can fail to be read.

use serde_json::json;

use crate::channel_membership::{APP_INSTANCE, CREATOR, Emulator, MEMBER, OUTSIDER, Reply};
use crate::channel_messaging::encode;

/// An `AppInstanceBot` of the same app instance: the model documents both an
/// `AppInstanceUser` and an `AppInstanceBot` as what this operation reports memberships
/// for, so both kinds are exercised.
const BOT: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai1/bot/scribe";

/// The `Message` an administrator-only read by a caller that holds no such role is refused
/// with.
const INSUFFICIENT_ACCESS: &str = "You do not have sufficient access to perform this action.";
/// The `Message` an `x-amz-chime-bearer` that names no app instance identity is refused
/// with.
const INVALID_BEARER: &str =
    "An invalid app instance user ARN was supplied for the x-amz-chime-bearer HTTP header.";
/// The `Message` a value whose resource path names a CHANNEL is refused with where the
/// member it arrived in needs an identity.
const INVALID_CHANNEL_ARN: &str = "An invalid Channel ARN was supplied for the input parameter.";
/// The `Message` a value that names no resource in this service's app-instance scope at all
/// is refused with.
const INVALID_ARN: &str = "An invalid ARN was supplied for the input parameter.";
/// The `Message` a value inside that scope that names the wrong kind is refused with.
const INVALID_APP_INSTANCE_USER_ARN: &str =
    "An invalid app instance user ARN was supplied for the input parameter.";

/// Call `ListChannelMembershipsForAppInstanceUser`, which is bound to `GET
/// /channels?scope=app-instance-user-memberships` with every other member in the query
/// string (`smithy_query(query="operation",
/// operation="ListChannelMembershipsForAppInstanceUser")`).
async fn list(
    emulator: &Emulator,
    bearer: &str,
    user: Option<&str>,
    max_results: Option<i32>,
    next_token: Option<&str>,
) -> Reply {
    let mut uri = String::from("/channels?scope=app-instance-user-memberships");
    if let Some(user) = user {
        uri.push_str("&app-instance-user-arn=");
        uri.push_str(&encode(user));
    }
    if let Some(max_results) = max_results {
        uri.push_str("&max-results=");
        uri.push_str(&max_results.to_string());
    }
    if let Some(next_token) = next_token {
        uri.push_str("&next-token=");
        uri.push_str(&encode(next_token));
    }
    emulator.call(bearer, "GET", &uri, None).await
}

/// Add `member` to `channel` as the channel's creator, which is its first moderator — the
/// one role that may add a member of either type.
async fn join(emulator: &Emulator, case: &str, channel: &str, member: &str, kind: &str) {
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
}

/// The `(ChannelArn, Type)` pairs one answer reports, in the order it reported them.
fn listed(reply: &Reply) -> Vec<(String, String)> {
    reply.body["ChannelMemberships"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    (
                        row["ChannelSummary"]["ChannelArn"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        row["AppInstanceUserMembershipSummary"]["Type"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `NextToken` one answer carries, if it carries one.
fn next_token(reply: &Reply) -> Option<String> {
    reply.body["NextToken"].as_str().map(str::to_string)
}

/// The sentence a PAGINATION-TOKEN refusal carries.
///
/// That refusal is framework-level — in no operation's modelled error set — so its envelope
/// is the boundary `ValidationException`, which names the member `message` rather than the
/// `Message` this service's own modelled errors carry.
fn validation_message(reply: &Reply) -> &str {
    reply.body["message"].as_str().unwrap_or("<no message>")
}

/// RULE: the listing reports exactly the channels the identity holds a membership on, each
/// with that channel's own summary and the TYPE of the membership — and nothing about a
/// channel the identity never joined.
///
/// The rows span both `ChannelMode` values, both `ChannelPrivacy` values and both
/// `ChannelMembershipType` values; a fifth channel nobody but its creator belongs to is the
/// control. The same answer is asserted for a request that NAMES the identity and for one
/// that names none, since the caller is the identity a request without the member is
/// answered for.
#[tokio::test]
async fn the_listing_reports_every_channel_the_identity_joined_and_no_other() {
    let cases = [
        (
            "unrestricted public, DEFAULT membership",
            "UNRESTRICTED",
            "PUBLIC",
            "DEFAULT",
        ),
        (
            "unrestricted private, HIDDEN membership",
            "UNRESTRICTED",
            "PRIVATE",
            "HIDDEN",
        ),
        (
            "restricted public, HIDDEN membership",
            "RESTRICTED",
            "PUBLIC",
            "HIDDEN",
        ),
        (
            "restricted private, DEFAULT membership",
            "RESTRICTED",
            "PRIVATE",
            "DEFAULT",
        ),
    ];

    let emulator = Emulator::new();
    let mut expected: Vec<(String, String)> = Vec::new();
    let mut names: Vec<(String, &str, &str, &str)> = Vec::new();
    for (index, (case, mode, privacy, kind)) in cases.into_iter().enumerate() {
        let channel = emulator
            .channel(case, &format!("joined-{index}"), mode, privacy)
            .await;
        join(&emulator, case, &channel, MEMBER, kind).await;
        expected.push((channel.clone(), kind.to_string()));
        names.push((channel, mode, privacy, case));
    }
    // The control: a channel its creator alone belongs to.
    let unjoined = emulator
        .channel("a channel the identity never joined", "unjoined", "UNRESTRICTED", "PUBLIC")
        .await;
    // The ordering the rule states is by channel ARN, which is what makes successive pages
    // agree; the ids are minted, so this is not the creation order.
    expected.sort();

    for (case, named) in [
        ("the request names the identity", Some(MEMBER)),
        ("the request names no identity, so it is the caller's own", None),
    ] {
        let reply = list(&emulator, MEMBER, named, None, None).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: the listing must answer 200, got {} {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            listed(&reply),
            expected,
            "case {case:?}: wrong channels or membership types, body {:?}",
            reply.body
        );
        assert_eq!(
            next_token(&reply),
            None,
            "case {case:?}: a page holding every row must carry no NextToken, body {:?}",
            reply.body
        );
        assert!(
            !listed(&reply)
                .iter()
                .any(|(arn, _)| *arn == unjoined),
            "case {case:?}: a channel the identity never joined must not be listed, body {:?}",
            reply.body
        );
    }

    // Each row carries the CHANNEL's own summary, as the channel was created.
    let reply = list(&emulator, MEMBER, Some(MEMBER), None, None).await;
    let rows = reply.body["ChannelMemberships"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for (channel, mode, privacy, case) in &names {
        let row = rows
            .iter()
            .find(|row| row["ChannelSummary"]["ChannelArn"].as_str() == Some(channel.as_str()))
            .unwrap_or_else(|| panic!("case {case:?}: {channel} must be listed, body {rows:?}"));
        assert_eq!(
            row["ChannelSummary"]["Mode"].as_str(),
            Some(*mode),
            "case {case:?}: wrong Mode on the channel summary, row {row:?}"
        );
        assert_eq!(
            row["ChannelSummary"]["Privacy"].as_str(),
            Some(*privacy),
            "case {case:?}: wrong Privacy on the channel summary, row {row:?}"
        );
        assert_eq!(
            row["ChannelSummary"]["Name"].as_str(),
            Some(*case),
            "case {case:?}: wrong Name on the channel summary, row {row:?}"
        );
    }

    // The read changes nothing a later reader sees: the same request answers the same way.
    let again = list(&emulator, MEMBER, Some(MEMBER), None, None).await;
    assert_eq!(
        listed(&again),
        expected,
        "case {:?}: a repeated read must report the same rows, body {:?}",
        "the listing is a report, not a mutation",
        again.body
    );
}

/// RULE: an identity of EITHER kind an app instance owns is reported for, and one that
/// belongs to no channel is answered with an empty page rather than a refusal.
#[tokio::test]
async fn both_identity_kinds_are_reported_for_and_an_identity_with_no_membership_is_empty() {
    let emulator = Emulator::new();
    let channel = emulator
        .channel("a channel with a bot in it", "bot-chan", "UNRESTRICTED", "PUBLIC")
        .await;
    join(&emulator, "an AppInstanceBot member", &channel, BOT, "DEFAULT").await;

    for (case, bearer, expected) in [
        (
            "an AppInstanceBot listing its own memberships",
            BOT,
            vec![(channel.clone(), "DEFAULT".to_string())],
        ),
        (
            "an AppInstanceUser that created the channel",
            CREATOR,
            vec![(channel.clone(), "DEFAULT".to_string())],
        ),
        (
            "an AppInstanceUser that belongs to no channel",
            OUTSIDER,
            Vec::new(),
        ),
    ] {
        let reply = list(&emulator, bearer, None, None, None).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: the listing must answer 200, got {} {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            listed(&reply),
            expected,
            "case {case:?}: wrong rows, body {:?}",
            reply.body
        );
    }
}

/// RULE: the row reports the sub-channel the membership was placed in — the one the
/// membership record holds, which is what `CreateChannelMembership` answered with — and a
/// membership of a channel with no `ElasticChannelConfiguration` is placed in none, so its
/// row carries no `SubChannelId`.
///
/// The rows span the two kinds of channel that differ along the rule: an ELASTIC one, whose
/// members are placed in sub-channels, and a channel with no elastic configuration.
#[tokio::test]
async fn the_row_reports_the_sub_channel_the_membership_was_placed_in() {
    let emulator = Emulator::new();
    let mut expected: Vec<(String, Option<String>)> = Vec::new();
    for (case, token, elastic) in [
        (
            "an elastic channel, whose members are placed in sub-channels",
            "elastic-row",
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
            "plain-row",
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

        let added = emulator
            .call(
                CREATOR,
                "POST",
                &format!("/channels/{}/memberships", encode(&channel)),
                Some(&json!({ "MemberArn": MEMBER, "Type": "DEFAULT" })),
            )
            .await;
        assert_eq!(
            added.status, 201,
            "case {case:?}: CreateChannelMembership must answer 201, got {} {:?}",
            added.status, added.body
        );
        // The placement is the create's own answer, so the listing is read against what the
        // write reported rather than against a value this test chose.
        let placed = added.body["SubChannelId"].as_str().map(str::to_string);
        expected.push((channel, placed));
    }
    // The elastic channel placed the member somewhere, and the plain one placed it nowhere:
    // without that the rows below would agree trivially.
    assert!(
        expected[0].1.is_some() && expected[1].1.is_none(),
        "the elastic channel must place the member in a sub-channel and the plain one must \
         not, got {expected:?}"
    );
    expected.sort();

    let reply = list(&emulator, MEMBER, Some(MEMBER), None, None).await;
    assert_eq!(
        reply.status, 200,
        "the listing must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    let reported: Vec<(String, Option<String>)> = reply.body["ChannelMemberships"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    (
                        row["ChannelSummary"]["ChannelArn"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        row["AppInstanceUserMembershipSummary"]["SubChannelId"]
                            .as_str()
                            .map(str::to_string),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        reported, expected,
        "every row must report the sub-channel its membership was placed in, body {:?}",
        reply.body
    );
}

/// RULE: `MaxResults` bounds one page and the `NextToken` resumes at the row after the last
/// one reported, so paging the whole listing reports every channel the identity joined
/// EXACTLY once, in channel-ARN order.
///
/// The rows span the page sizes the member admits: one row at a time, a size that does not
/// divide the number of rows, the exact number of rows, a size past it and the modelled
/// maximum, plus a request that names no size at all.
#[tokio::test]
async fn paging_the_listing_reports_every_joined_channel_exactly_once() {
    const JOINED: usize = 5;

    let emulator = Emulator::new();
    let mut expected: Vec<(String, String)> = Vec::new();
    for index in 0..JOINED {
        let case = format!("channel {index}");
        // Both membership types appear in the paged view, so a page boundary cannot be
        // hiding one of them.
        let kind = if index % 2 == 0 { "DEFAULT" } else { "HIDDEN" };
        let channel = emulator
            .channel(&case, &format!("paged-{index}"), "UNRESTRICTED", "PUBLIC")
            .await;
        join(&emulator, &case, &channel, MEMBER, kind).await;
        expected.push((channel, kind.to_string()));
    }
    expected.sort();

    for (case, page_size) in [
        ("one row per page", Some(1)),
        ("a page size that does not divide the rows", Some(2)),
        ("a page size that divides the rows", Some(5)),
        ("a page size past the number of rows", Some(6)),
        ("the modelled maximum page size", Some(50)),
        ("no page size at all", None),
    ] {
        let mut seen: Vec<(String, String)> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0usize;
        loop {
            let reply = list(&emulator, MEMBER, Some(MEMBER), page_size, token.as_deref()).await;
            assert_eq!(
                reply.status, 200,
                "case {case:?}: page {pages} must answer 200, got {} {:?}",
                reply.status, reply.body
            );
            let rows = listed(&reply);
            if let Some(size) = page_size {
                assert!(
                    rows.len() <= usize::try_from(size).unwrap_or(0),
                    "case {case:?}: page {pages} must hold at most {size} rows, got {}",
                    rows.len()
                );
            }
            seen.extend(rows);
            pages += 1;
            token = next_token(&reply);
            if token.is_none() {
                break;
            }
            assert!(
                pages <= JOINED + 1,
                "case {case:?}: paging must terminate, it reported {pages} pages"
            );
        }
        assert_eq!(
            seen, expected,
            "case {case:?}: paging must report every joined channel exactly once, in \
             channel-ARN order, got {seen:?}"
        );
        let expected_pages = page_size.map_or(1, |size| {
            JOINED.div_ceil(usize::try_from(size).unwrap_or(1)).max(1)
        });
        assert_eq!(
            pages, expected_pages,
            "case {case:?}: expected {expected_pages} pages for that size, got {pages}"
        );
    }
}

/// RULE: only an administrator of the identity's app instance may ask about an identity
/// that is not the caller — every other role is the modelled 403, whatever it holds on the
/// channels involved.
///
/// The rows span the roles a caller can hold: a channel's creator and first moderator, a
/// plain member of the same channel, an identity with no role at all, and an identity of the
/// other kind. (The ADMINISTRATOR's own half of the rule needs the promotion Chime SDK
/// Identity records, so it is pinned in the cross-service suite
/// `core/router/tests/all/chime_app_instance_admin_reads_another_identitys_memberships.rs`.)
#[tokio::test]
async fn asking_about_another_identity_is_reserved_for_an_app_instance_administrator() {
    let emulator = Emulator::new();
    let channel = emulator
        .channel("a channel with two members", "other-ident", "UNRESTRICTED", "PUBLIC")
        .await;
    join(&emulator, "the plain member", &channel, MEMBER, "DEFAULT").await;
    join(&emulator, "the bot member", &channel, BOT, "DEFAULT").await;

    for (case, bearer, about) in [
        ("the channel's creator and first moderator", CREATOR, MEMBER),
        ("a plain member of the same channel", MEMBER, CREATOR),
        ("an identity with no role at all", OUTSIDER, MEMBER),
        ("an AppInstanceBot member", BOT, MEMBER),
    ] {
        let reply = list(&emulator, bearer, Some(about), None, None).await;
        assert_eq!(
            reply.status, 403,
            "case {case:?}: asking about another identity must answer 403, got {} {:?}",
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
            INSUFFICIENT_ACCESS,
            "case {case:?}: wrong refusal sentence, body {:?}",
            reply.body
        );
        // The caller's OWN memberships are served, so the refusal is about whose
        // memberships were asked for and nothing else.
        let own = list(&emulator, bearer, Some(bearer), None, None).await;
        assert_eq!(
            own.status, 200,
            "case {case:?}: the caller's own memberships must be served, got {} {:?}",
            own.status, own.body
        );
    }
}

/// RULE: an ARN-typed member whose value cannot name the KIND it addresses is refused on the
/// input — the identity member with the modelled 400, the `x-amz-chime-bearer` header with
/// the modelled 401 — before anything about a channel is decided.
///
/// The rows span what such a value can name: a channel of this service, the app instance
/// itself, another resource of this family, and an ARN outside this service's app-instance
/// scope altogether.
#[tokio::test]
async fn an_arn_that_names_the_wrong_kind_is_refused_on_the_input() {
    let emulator = Emulator::new();
    let channel = emulator
        .channel("a channel to name in the wrong member", "arn-kinds", "UNRESTRICTED", "PUBLIC")
        .await;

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
        let reply = list(&emulator, CREATOR, Some(&value), None, None).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: an AppInstanceUserArn naming that must answer 400, got {} {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "BadRequestException",
            "case {case:?}: wrong error code, body {:?}",
            reply.body
        );
        assert_eq!(
            reply.error_message(),
            message,
            "case {case:?}: wrong refusal sentence, body {:?}",
            reply.body
        );

        // The same value in the BEARER leaves the request with no caller at all, which is
        // the 401 rather than a decision about the member.
        let as_bearer = list(&emulator, &value, None, None, None).await;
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
}

/// RULE: a `NextToken` this store did not issue resumes nothing — it is refused with the
/// pagination-token refusal naming this operation and HOW the token failed to yield a
/// cursor.
///
/// The rows span the three ways a presented token fails: characters that are not the token
/// encoding at all, an envelope this service never issues tokens under, and a payload sealed
/// by another store — the last one being a token a SECOND emulator really issued, so the
/// case cannot pass by rejecting everything that merely looks assembled.
#[tokio::test]
async fn a_next_token_this_store_did_not_issue_is_refused() {
    let emulator = Emulator::new();
    for index in 0..2 {
        let case = format!("own channel {index}");
        let channel = emulator
            .channel(&case, &format!("own-{index}"), "UNRESTRICTED", "PUBLIC")
            .await;
        join(&emulator, &case, &channel, MEMBER, "DEFAULT").await;
    }

    // A token ANOTHER store sealed: the second emulator is a separate engine, so the
    // position inside it was authenticated under a different secret.
    let other = Emulator::new();
    for index in 0..2 {
        let case = format!("other channel {index}");
        let channel = other
            .channel(&case, &format!("other-{index}"), "UNRESTRICTED", "PUBLIC")
            .await;
        join(&other, &case, &channel, MEMBER, "DEFAULT").await;
    }
    let first_page = list(&other, MEMBER, Some(MEMBER), Some(1), None).await;
    let foreign = next_token(&first_page).unwrap_or_else(|| {
        panic!(
            "the other store's first page must carry a NextToken, body {:?}",
            first_page.body
        )
    });

    // The token the OWN store issued does resume, so the refusals below are about the
    // token presented and not about paging itself.
    let own_first = list(&emulator, MEMBER, Some(MEMBER), Some(1), None).await;
    let own_token = next_token(&own_first).unwrap_or_else(|| {
        panic!(
            "the own store's first page must carry a NextToken, body {:?}",
            own_first.body
        )
    });
    let resumed = list(&emulator, MEMBER, Some(MEMBER), Some(1), Some(&own_token)).await;
    assert_eq!(
        resumed.status, 200,
        "case {:?}: a token this store issued must resume the listing, got {} {:?}",
        "the store's own token", resumed.status, resumed.body
    );

    for (case, token, reason) in [
        (
            "characters that are not the token encoding at all",
            "not a token!".to_string(),
            "decoding error; possible tampering detected",
        ),
        (
            "a payload another store sealed",
            foreign,
            "decryption error",
        ),
    ] {
        let reply = list(&emulator, MEMBER, Some(MEMBER), Some(1), Some(&token)).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: an unissued NextToken must answer 400, got {} {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            validation_message(&reply),
            format!(
                "Pagination token exception in operation \
                 'ListChannelMembershipsForAppInstanceUser': {reason}"
            ),
            "case {case:?}: wrong refusal sentence, body {:?}",
            reply.body
        );
    }

    // A token wrapped under an envelope this service does not issue is reported as the
    // schema it names, whatever that number is: the sentence names the operation and the
    // wrapping schema.
    let wrong_envelope = list(
        &emulator,
        MEMBER,
        Some(MEMBER),
        Some(1),
        Some("bm90LWEtdG9rZW4="),
    )
    .await;
    assert_eq!(
        wrong_envelope.status, 400,
        "case {:?}: a token under another envelope must answer 400, got {} {:?}",
        "an envelope this service never issues", wrong_envelope.status, wrong_envelope.body
    );
    assert!(
        validation_message(&wrong_envelope).starts_with(
            "Pagination token exception in operation \
             'ListChannelMembershipsForAppInstanceUser': invalid payload wrapping schema "
        ),
        "case {:?}: wrong refusal sentence, body {:?}",
        "an envelope this service never issues",
        wrong_envelope.body
    );

    // Nothing above left a row behind: the listing still reports both channels.
    let after = list(&emulator, MEMBER, Some(MEMBER), None, None).await;
    assert_eq!(
        listed(&after).len(),
        2,
        "case {:?}: the refusals must leave the listing untouched, body {:?}",
        "after every refused token",
        after.body
    );
}
