// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the refusal `ListSubChannels` owes a channel that is the wrong KIND
//! of channel for it.
//!
//! RULE under test: a sub-channel is a dimension only an ELASTIC channel has, and the model
//! documents this listing over "the SubChannels in an elastic channel" with a `ChannelArn`
//! that is "The ARN of elastic channel" — so a channel resolved from a `ChannelArn` that
//! carries no `ElasticChannelConfiguration` cannot be the subject of this listing and is
//! refused with the modelled `ForbiddenException` (HTTP 403, `Code` `Forbidden`, the
//! `x-amzn-errortype` header the shape binds) carrying the fixed sentence "The Channel ARN
//! supplied is not an Elastic Channel.", never a 200 whose empty `SubChannels` a caller
//! could not tell from an elastic channel that has no sub-channel yet. A channel that IS
//! elastic keeps the listing, and the roles the model reserves it to keep their own
//! refusal.
//!
//! Every case drives real HTTP through the production router — restJson1 on the wire both
//! ways — and the tables span what the rule generalises over: the number of members the
//! channel holds (none, one, several), the page the caller asked for (none, a `MaxResults`
//! of one, the modelled maximum), the role the caller holds (the creator, which moderates,
//! a plain member, an identity in no channel) and both `ChannelMode` and both
//! `ChannelPrivacy` values — none of which the verdict may depend on. The elastic channels
//! of the second test span two `ElasticChannelConfiguration` shapes, so the regression it
//! pins is not one configuration's.

use serde_json::Value;

// ONE bearer-aware harness per test binary, and ONE channel creator / listing caller: the
// suites in this test target share `channel_membership.rs`'s `Emulator`/`Reply` and
// `sub_channels.rs`'s channel helpers rather than copying either.
use crate::channel_membership::{Emulator, Reply, CREATOR, INSUFFICIENT_ACCESS, MEMBER, OUTSIDER};
use crate::sub_channels::{add_member, channel, configuration, list_sub_channels, member};

/// The `Message` a `ListSubChannels` addressed to a channel that carries no
/// `ElasticChannelConfiguration` is refused with, as AWS words it: fixed text that quotes
/// neither the channel nor the caller.
///
/// `pub(crate)` because the sub-channel suite beside this one asserts the same sentence from
/// this one statement of it.
pub(crate) const NOT_AN_ELASTIC_CHANNEL: &str = "The Channel ARN supplied is not an Elastic Channel.";

/// The error SHAPE `x-amzn-errortype` names, stripped of the optional `namespace#` prefix
/// and `:sdk-url` suffix the restJson1 protocol allows around it.
fn error_shape(reply: &Reply) -> &str {
    let shape = reply
        .error_type
        .split('#')
        .next_back()
        .unwrap_or(&reply.error_type);
    shape.split(':').next().unwrap_or(shape)
}

/// The `SubChannelId`s a successful listing reported, in the order it reported them.
fn listed_ids(reply: &Reply, case: &str) -> Vec<String> {
    reply.body["SubChannels"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case}: a listing must carry SubChannels, got {:?}", reply.body)
        })
        .iter()
        .map(|row| {
            row["SubChannelId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: a row must carry a SubChannelId, got {row:?}"))
                .to_string()
        })
        .collect()
}

/// Assert `reply` is the modelled refusal a non-elastic channel owes.
fn assert_not_elastic(reply: &Reply, case: &str) {
    assert_eq!(
        (reply.status, reply.error_code(), reply.error_message()),
        (403, "ForbiddenException", NOT_AN_ELASTIC_CHANNEL),
        "case {case}: expected HTTP 403 ForbiddenException {NOT_AN_ELASTIC_CHANNEL:?}, got {} {:?}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.body.get("Code").and_then(Value::as_str),
        Some("Forbidden"),
        "case {case}: the refusal must carry Code Forbidden, got {:?}",
        reply.body
    );
    assert_eq!(
        error_shape(reply),
        "ForbiddenException",
        "case {case}: expected x-amzn-errortype to name ForbiddenException, got {:?}",
        reply.error_type
    );
    assert_eq!(
        reply.body.get("SubChannels"),
        None,
        "case {case}: a refusal carries no listing, got {:?}",
        reply.body
    );
}

/// RULE: a `ListSubChannels` on a channel created without an `ElasticChannelConfiguration`
/// is the modelled `ForbiddenException` carrying [`NOT_AN_ELASTIC_CHANNEL`], whatever the
/// channel holds, whichever page the caller asked for and whatever the channel's `Mode` and
/// `Privacy` are.
#[tokio::test]
async fn a_standard_channel_is_refused_the_sub_channel_listing_whatever_it_holds() {
    let emulator = Emulator::new();

    // (case, Mode, Privacy, how many members the channel holds, the page query)
    let rows: [(&str, &str, &str, usize, &str); 6] = [
        ("an empty unrestricted public channel", "UNRESTRICTED", "PUBLIC", 0, ""),
        ("one member, no page asked for", "UNRESTRICTED", "PRIVATE", 1, ""),
        ("three members, no page asked for", "RESTRICTED", "PUBLIC", 3, ""),
        ("three members, a page of one", "RESTRICTED", "PRIVATE", 3, "?max-results=1"),
        (
            "three members, the modelled maximum page",
            "UNRESTRICTED",
            "PUBLIC",
            3,
            "?max-results=50",
        ),
        ("one member, a page past the maximum", "RESTRICTED", "PUBLIC", 1, "?max-results=51"),
    ];

    for (index, (case, mode, privacy, members, query)) in rows.into_iter().enumerate() {
        let channel_arn = channel(
            &emulator,
            case,
            &format!("standard-refusal-{index}"),
            mode,
            privacy,
            None,
        )
        .await;
        for joined in 1..=members {
            let added = add_member(&emulator, CREATOR, &channel_arn, &member(joined)).await;
            assert_eq!(
                added.status, 201,
                "case {case}: seeding member {joined} must answer 201, got {} {:?}",
                added.status, added.body
            );
        }

        let reply = list_sub_channels(&emulator, CREATOR, &channel_arn, query).await;
        if query == "?max-results=51" {
            // A page size outside the modelled `range 1..50` is refused on the INPUT, which
            // is a different refusal and stays one: the row is here so the elastic verdict
            // is not read as covering it.
            assert_eq!(
                reply.status, 400,
                "case {case}: a MaxResults past the modelled maximum is refused on the input, \
                 got {} {:?}",
                reply.status, reply.body
            );
            continue;
        }
        assert_not_elastic(&reply, case);

        // The refusal is decided from the stored channel and changes nothing a later caller
        // sees: the same call is refused the same way, and the channel still describes.
        assert_not_elastic(
            &list_sub_channels(&emulator, CREATOR, &channel_arn, query).await,
            case,
        );
        let described = emulator
            .call(
                CREATOR,
                "GET",
                &format!(
                    "/channels/{}",
                    crate::channel_messaging::encode(&channel_arn)
                ),
                None,
            )
            .await;
        assert_eq!(
            (
                described.status,
                described.body["Channel"]["ElasticChannelConfiguration"].clone()
            ),
            (200, Value::Null),
            "case {case}: the refused channel must still describe, and with no elastic \
             configuration, got {} {:?}",
            described.status,
            described.body
        );
    }
}

/// RULE: the kind of the channel decides this refusal, not the caller's role — so every
/// caller the model could reserve the listing to is refused a standard channel with the same
/// sentence, while on an ELASTIC channel the role decision is the one that answers.
#[tokio::test]
async fn the_kind_of_the_channel_decides_the_refusal_rather_than_the_caller() {
    let emulator = Emulator::new();
    let standard = channel(
        &emulator,
        "standard by role",
        "standard-by-role",
        "UNRESTRICTED",
        "PUBLIC",
        None,
    )
    .await;
    let elastic = channel(
        &emulator,
        "elastic by role",
        "elastic-by-role",
        "UNRESTRICTED",
        "PUBLIC",
        Some(configuration(2, 2)),
    )
    .await;
    for channel_arn in [&standard, &elastic] {
        let added = add_member(&emulator, CREATOR, channel_arn, MEMBER).await;
        assert_eq!(
            added.status, 201,
            "seeding the member must answer 201, got {} {:?}",
            added.status, added.body
        );
    }

    // (case, the caller) — the creator moderates its channel; the other two hold no role the
    // model reserves the listing to.
    for (case, caller) in [
        ("the creator, which moderates", CREATOR),
        ("a plain member", MEMBER),
        ("an identity in no channel", OUTSIDER),
    ] {
        assert_not_elastic(
            &list_sub_channels(&emulator, caller, &standard, "").await,
            &format!("{case} on a standard channel"),
        );

        // On an elastic channel the listing is the role's to be refused, with that
        // refusal's own sentence — the kind sentence never reaches it.
        let listed = list_sub_channels(&emulator, caller, &elastic, "").await;
        if caller == CREATOR {
            assert_eq!(
                (listed.status, listed_ids(&listed, case).len()),
                (200, 1),
                "case {case}: the moderator must read the one sub-channel the member was \
                 placed in, got {} {:?}",
                listed.status,
                listed.body
            );
        } else {
            assert_eq!(
                (listed.status, listed.error_message()),
                (403, INSUFFICIENT_ACCESS),
                "case {case}: a caller with no role on an elastic channel keeps the access \
                 refusal, got {} {:?}",
                listed.status,
                listed.body
            );
        }
    }
}

/// RULE (the other side of the same one): a channel created WITH an
/// `ElasticChannelConfiguration` keeps the listing — it pages the sub-channels its members
/// were placed in, under its own `MaxResults` and `NextToken`.
///
/// The rows span two configurations, differing in both `MaximumSubChannels` and
/// `TargetMembershipsPerSubChannel`, and two page sizes, so the regression is not one
/// configuration's or one page's.
#[tokio::test]
async fn an_elastic_channel_still_pages_its_sub_channels() {
    let emulator = Emulator::new();

    // (case, MaximumSubChannels, TargetMembershipsPerSubChannel, members to add,
    //  sub-channels those members fill)
    for (index, (case, maximum, target, members, expected)) in [
        ("two sub-channels of two", 2, 2, 4, 2),
        ("three sub-channels of two", 3, 2, 5, 3),
    ]
    .into_iter()
    .enumerate()
    {
        let channel_arn = channel(
            &emulator,
            case,
            &format!("elastic-paging-{index}"),
            "RESTRICTED",
            "PUBLIC",
            Some(configuration(maximum, target)),
        )
        .await;
        for joined in 1..=members {
            let added = add_member(&emulator, CREATOR, &channel_arn, &member(joined)).await;
            assert_eq!(
                added.status, 201,
                "case {case}: seeding member {joined} must answer 201, got {} {:?}",
                added.status, added.body
            );
        }

        let whole = list_sub_channels(&emulator, CREATOR, &channel_arn, "").await;
        let all = listed_ids(&whole, case);
        assert_eq!(
            (whole.status, all.len()),
            (200, expected),
            "case {case}: an elastic channel must report the sub-channels its members fill, \
             got {} {:?}",
            whole.status,
            whole.body
        );

        // The same view under a page of one, walked by the tokens the listing hands out.
        let mut walked: Vec<String> = Vec::new();
        let mut query = "?max-results=1".to_string();
        loop {
            let page = list_sub_channels(&emulator, CREATOR, &channel_arn, &query).await;
            assert_eq!(
                page.status, 200,
                "case {case}: a page of one must answer 200, got {} {:?}",
                page.status, page.body
            );
            walked.extend(listed_ids(&page, case));
            match page.body["NextToken"].as_str() {
                Some(token) => {
                    query = format!(
                        "?max-results=1&next-token={}",
                        crate::channel_messaging::encode(token)
                    );
                }
                None => break,
            }
        }
        assert_eq!(
            walked, all,
            "case {case}: the paged walk must report the same sub-channels in the same order \
             as the whole listing, got {walked:?}"
        );
    }
}
