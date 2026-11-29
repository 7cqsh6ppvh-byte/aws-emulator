// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the refusal an operation owes when it cannot resolve the CHANNEL
//! RESOURCE its request names for the calling `x-amz-chime-bearer`.
//!
//! RULE under test: resolving a channel resource for the bearer is an ACCESS decision, so
//! an ARN this service holds no channel for, a channel the bearer may not read, and a
//! membership the bearer cannot resolve are all the modelled `ForbiddenException` — HTTP
//! 403, `Code` `Forbidden`, `x-amzn-errortype` `ForbiddenException` — carrying the fixed
//! sentence the service words it with, which names no value from the request. No operation
//! answers an error its own model does not declare: all but one of the operations below
//! declare no `NotFoundException` at all, and the two that report a channel ATTRIBUTE a
//! resolved channel does not hold to a permitted reader (a ban, a moderator) answer the
//! modelled 404 with their own fixed sentence.
//!
//! Every case drives real HTTP through the production router — restJson1 on the wire both
//! ways — and the table spans what the rule generalises over: the operation (every one
//! this slice implements that resolves a channel resource: reads, lists, creates, updates
//! and deletes), the reason the resource cannot be resolved (never created, deleted, the
//! sub-resource absent, the channel unreadable, the caller banned), and the HTTP method.
//!
//! The suite also covers the refusal a RESOLVED channel owes a request that addresses a
//! resource dimension it does not have: a `SubChannelId` names a sub-channel, which only an
//! ELASTIC channel has, so every operation that accepts the member refuses it on a channel
//! created without an `ElasticChannelConfiguration` with HTTP 400 `BadRequestException`,
//! `Code` `BadRequest` and one fixed sentence that carries no value from the request.

use serde_json::{json, Value};

// ONE bearer-aware harness and ONE percent-encoder per test binary: the suites in
// `tests/all.rs` share `channel_membership.rs`'s `Emulator`/`Reply` and
// `channel_messaging.rs`'s `@httpLabel` encoder rather than copying either.
use crate::channel_membership::{
    Emulator, APP_INSTANCE, BANNED, CREATOR, INSUFFICIENT_ACCESS, MEMBER, OUTSIDER,
};
use crate::channel_messaging::encode;

/// The `Message` a read of a ban the channel does not hold carries.
const NOT_BANNED: &str = "App instance user is not banned from the specified Channel.";
/// The `Message` a read of a moderator the channel does not hold carries.
const NOT_A_MODERATOR: &str = "App instance user is not a moderator of the specified Channel.";
/// The `Message` an ARN that resolves to no App Instance is refused with, as AWS words that
/// refusal: the whole sentence is fixed text, with no value from the request in it.
const UNRESOLVABLE_APP_INSTANCE: &str =
    "An invalid App Instance ARN was supplied for the input parameter.";

/// A message id nothing ever sent, used where the case is about another resource.
const ABSENT_MESSAGE_ID: &str = "no-such-message";

/// One row of the table: the request, and the refusal the rule owes it.
struct Case {
    label: &'static str,
    bearer: &'static str,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    status: u16,
    code: &'static str,
    error_type: &'static str,
    message: &'static str,
}

#[tokio::test]
async fn a_channel_resource_the_bearer_cannot_resolve_is_refused_as_forbidden() {
    let emulator = Emulator::new();

    // A live PUBLIC channel with one member, so a case can ask for a sub-resource the
    // channel does not hold while the channel itself resolves.
    let live = emulator
        .channel("live", "live-token", "RESTRICTED", "PUBLIC")
        .await;
    let added = emulator
        .call(
            CREATOR,
            "POST",
            &format!("/channels/{}/memberships", encode(&live)),
            Some(&json!({ "MemberArn": MEMBER, "Type": "DEFAULT" })),
        )
        .await;
    assert_eq!(
        added.status, 201,
        "seeding the member must answer 201, got {} {:?}",
        added.status, added.body
    );

    // A PRIVATE channel the outsider is not in, so the gate's "unreadable" leg is covered.
    let private = emulator
        .channel("private", "private-token", "RESTRICTED", "PRIVATE")
        .await;

    // A channel created and then deleted, so the gate's "no longer held" leg is covered
    // with an ARN this service itself minted.
    let deleted = emulator
        .channel("deleted", "deleted-token", "RESTRICTED", "PUBLIC")
        .await;
    let removed = emulator
        .call(
            CREATOR,
            "DELETE",
            &format!("/channels/{}", encode(&deleted)),
            None,
        )
        .await;
    assert_eq!(
        removed.status, 204,
        "seeding the deleted channel: DeleteChannel must answer 204, got {} {:?}",
        removed.status, removed.body
    );

    // A channel this service never minted at all.
    let never = format!("{APP_INSTANCE}/channel/never-created");

    // A channel whose other member is BANNED, so the ban's own sentence is covered.
    let banning = emulator
        .channel("banning", "ban-token", "RESTRICTED", "PUBLIC")
        .await;
    for (what, reply) in [
        (
            "membership",
            emulator
                .call(
                    CREATOR,
                    "POST",
                    &format!("/channels/{}/memberships", encode(&banning)),
                    Some(&json!({ "MemberArn": MEMBER, "Type": "DEFAULT" })),
                )
                .await,
        ),
        (
            "ban",
            emulator
                .call(
                    CREATOR,
                    "POST",
                    &format!("/channels/{}/bans", encode(&banning)),
                    Some(&json!({ "MemberArn": MEMBER })),
                )
                .await,
        ),
    ] {
        assert_eq!(
            reply.status, 201,
            "seeding the {what} must answer 201, got {} {:?}",
            reply.status, reply.body
        );
    }

    let send_body = json!({
        "Content": "into the void",
        "Type": "STANDARD",
        "Persistence": "PERSISTENT",
        "ClientRequestToken": "void-token",
    });
    let cases = vec![
        // ---- the channel ARN resolves to no channel this service holds ----
        Case {
            label: "DescribeChannel, never created",
            bearer: CREATOR,
            method: "GET",
            uri: format!("/channels/{}", encode(&never)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DescribeChannel, deleted",
            bearer: CREATOR,
            method: "GET",
            uri: format!("/channels/{}", encode(&deleted)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DescribeChannelMembership, deleted channel",
            bearer: CREATOR,
            method: "GET",
            uri: format!(
                "/channels/{}/memberships/{}",
                encode(&deleted),
                encode(MEMBER)
            ),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DescribeChannelModerator, never-created channel",
            bearer: CREATOR,
            method: "GET",
            uri: format!(
                "/channels/{}/moderators/{}",
                encode(&never),
                encode(CREATOR)
            ),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DescribeChannelBan, deleted channel",
            bearer: CREATOR,
            method: "GET",
            uri: format!("/channels/{}/bans/{}", encode(&deleted), encode(MEMBER)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "GetChannelMessage, deleted channel",
            bearer: CREATOR,
            method: "GET",
            uri: format!(
                "/channels/{}/messages/{}",
                encode(&deleted),
                encode(ABSENT_MESSAGE_ID)
            ),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "ListChannelMessages, deleted channel",
            bearer: CREATOR,
            method: "GET",
            uri: format!("/channels/{}/messages", encode(&deleted)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "ListChannelMemberships, never-created channel",
            bearer: CREATOR,
            method: "GET",
            uri: format!("/channels/{}/memberships", encode(&never)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "ListChannelModerators, never-created channel",
            bearer: CREATOR,
            method: "GET",
            uri: format!("/channels/{}/moderators", encode(&never)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "ListChannelBans, never-created channel",
            bearer: CREATOR,
            method: "GET",
            uri: format!("/channels/{}/bans", encode(&never)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DeleteChannel, already deleted",
            bearer: CREATOR,
            method: "DELETE",
            uri: format!("/channels/{}", encode(&deleted)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "SendChannelMessage, deleted channel",
            bearer: CREATOR,
            method: "POST",
            uri: format!("/channels/{}/messages", encode(&deleted)),
            body: Some(send_body),
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "CreateChannelBan, never-created channel",
            bearer: CREATOR,
            method: "POST",
            uri: format!("/channels/{}/bans", encode(&never)),
            body: Some(json!({ "MemberArn": MEMBER })),
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "CreateChannelModerator, never-created channel",
            bearer: CREATOR,
            method: "POST",
            uri: format!("/channels/{}/moderators", encode(&never)),
            body: Some(json!({ "ChannelModeratorArn": MEMBER })),
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DeleteChannelMembership, deleted channel",
            bearer: CREATOR,
            method: "DELETE",
            uri: format!(
                "/channels/{}/memberships/{}",
                encode(&deleted),
                encode(MEMBER)
            ),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DeleteChannelModerator, deleted channel",
            bearer: CREATOR,
            method: "DELETE",
            uri: format!(
                "/channels/{}/moderators/{}",
                encode(&deleted),
                encode(CREATOR)
            ),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DeleteChannelBan, deleted channel",
            bearer: CREATOR,
            method: "DELETE",
            uri: format!("/channels/{}/bans/{}", encode(&deleted), encode(MEMBER)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "RedactChannelMessage, deleted channel",
            bearer: CREATOR,
            method: "POST",
            uri: format!(
                "/channels/{}/messages/{}?operation=redact",
                encode(&deleted),
                encode(ABSENT_MESSAGE_ID)
            ),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "UpdateChannelMessage, deleted channel",
            bearer: CREATOR,
            method: "PUT",
            uri: format!(
                "/channels/{}/messages/{}",
                encode(&deleted),
                encode(ABSENT_MESSAGE_ID)
            ),
            body: Some(json!({ "Content": "rewritten" })),
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DeleteChannelMessage, deleted channel",
            bearer: CREATOR,
            method: "DELETE",
            uri: format!(
                "/channels/{}/messages/{}",
                encode(&deleted),
                encode(ABSENT_MESSAGE_ID)
            ),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        // ---- the channel resolves, but the bearer may not read it ----
        Case {
            label: "DescribeChannel, PRIVATE channel the caller is not in",
            bearer: OUTSIDER,
            method: "GET",
            uri: format!("/channels/{}", encode(&private)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "ListChannelMessages, PRIVATE channel the caller is not in",
            bearer: OUTSIDER,
            method: "GET",
            uri: format!("/channels/{}/messages", encode(&private)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DescribeChannel, a BANNED caller",
            bearer: MEMBER,
            method: "GET",
            uri: format!("/channels/{}", encode(&banning)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: BANNED,
        },
        // ---- the channel resolves, but the SUB-RESOURCE the bearer asked for does not,
        // ---- on an operation that declares no `NotFoundException` for it ----
        Case {
            label: "DescribeChannelMembership, an identity that is no member",
            bearer: CREATOR,
            method: "GET",
            uri: format!(
                "/channels/{}/memberships/{}",
                encode(&live),
                encode(OUTSIDER)
            ),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DeleteChannelMembership, an identity that is no member",
            bearer: CREATOR,
            method: "DELETE",
            uri: format!(
                "/channels/{}/memberships/{}",
                encode(&live),
                encode(OUTSIDER)
            ),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DeleteChannelModerator, an identity that does not moderate",
            bearer: CREATOR,
            method: "DELETE",
            uri: format!("/channels/{}/moderators/{}", encode(&live), encode(MEMBER)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "DeleteChannelBan, an identity that is not banned",
            bearer: CREATOR,
            method: "DELETE",
            uri: format!("/channels/{}/bans/{}", encode(&live), encode(MEMBER)),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        Case {
            label: "GetChannelMessage, a message the channel does not hold",
            bearer: CREATOR,
            method: "GET",
            uri: format!(
                "/channels/{}/messages/{}",
                encode(&live),
                encode(ABSENT_MESSAGE_ID)
            ),
            body: None,
            status: 403,
            code: "Forbidden",
            error_type: "ForbiddenException",
            message: INSUFFICIENT_ACCESS,
        },
        // ---- the two attributes a RESOLVED channel reports absent, each with the
        // ---- modelled 404 its own error list declares and its own fixed sentence ----
        Case {
            label: "DescribeChannelModerator, an identity that does not moderate",
            bearer: CREATOR,
            method: "GET",
            uri: format!("/channels/{}/moderators/{}", encode(&live), encode(MEMBER)),
            body: None,
            status: 404,
            code: "NotFound",
            error_type: "NotFoundException",
            message: NOT_A_MODERATOR,
        },
        Case {
            label: "DescribeChannelBan, an identity that is not banned",
            bearer: CREATOR,
            method: "GET",
            uri: format!("/channels/{}/bans/{}", encode(&live), encode(MEMBER)),
            body: None,
            status: 404,
            code: "NotFound",
            error_type: "NotFoundException",
            message: NOT_BANNED,
        },
    ];

    for case in &cases {
        let reply = emulator
            .call(case.bearer, case.method, &case.uri, case.body.as_ref())
            .await;
        let label = case.label;
        assert_eq!(
            reply.status, case.status,
            "case {label:?}: expected status {}, got {} {:?}",
            case.status, reply.status, reply.body
        );
        assert_eq!(
            reply.error_type, case.error_type,
            "case {label:?}: expected x-amzn-errortype {:?}, got {:?}",
            case.error_type, reply.error_type
        );
        assert_eq!(
            reply.body["Code"].as_str(),
            Some(case.code),
            "case {label:?}: expected Code {:?}, got {:?}",
            case.code,
            reply.body["Code"]
        );
        assert_eq!(
            reply.body["Message"].as_str(),
            Some(case.message),
            "case {label:?}: expected Message {:?}, got {:?}",
            case.message,
            reply.body["Message"]
        );
    }
}

/// RULE's other side: the gate refuses only what it cannot resolve — every channel
/// resource the bearer CAN reach is still served from the store, so the refusal above is a
/// decision and not a blanket answer.
///
/// The rows are every reporting operation of the table above, each asked for a resource
/// the store holds.
#[tokio::test]
async fn a_channel_resource_the_bearer_can_resolve_is_still_served() {
    let emulator = Emulator::new();
    let channel = emulator
        .channel("served", "served-token", "RESTRICTED", "PUBLIC")
        .await;
    for (what, reply) in [
        (
            "membership",
            emulator
                .call(
                    CREATOR,
                    "POST",
                    &format!("/channels/{}/memberships", encode(&channel)),
                    Some(&json!({ "MemberArn": MEMBER, "Type": "DEFAULT" })),
                )
                .await,
        ),
        (
            "moderator",
            emulator
                .call(
                    CREATOR,
                    "POST",
                    &format!("/channels/{}/moderators", encode(&channel)),
                    Some(&json!({ "ChannelModeratorArn": MEMBER })),
                )
                .await,
        ),
        (
            "ban",
            emulator
                .call(
                    CREATOR,
                    "POST",
                    &format!("/channels/{}/bans", encode(&channel)),
                    Some(&json!({ "MemberArn": OUTSIDER })),
                )
                .await,
        ),
    ] {
        assert_eq!(
            reply.status, 201,
            "seeding the {what} must answer 201, got {} {:?}",
            reply.status, reply.body
        );
    }
    let sent = emulator
        .call(
            CREATOR,
            "POST",
            &format!("/channels/{}/messages", encode(&channel)),
            Some(&json!({
                "Content": "hello",
                "Type": "STANDARD",
                "Persistence": "PERSISTENT",
                "ClientRequestToken": "served-msg",
            })),
        )
        .await;
    assert_eq!(
        sent.status, 201,
        "seeding the message must answer 201, got {} {:?}",
        sent.status, sent.body
    );
    let message_id = sent.body["MessageId"]
        .as_str()
        .unwrap_or_else(|| panic!("the seeded message must have an id, got {:?}", sent.body))
        .to_string();

    let served: Vec<(&str, String, &str)> = vec![
        (
            "DescribeChannel",
            format!("/channels/{}", encode(&channel)),
            "Channel",
        ),
        (
            "DescribeChannelMembership",
            format!(
                "/channels/{}/memberships/{}",
                encode(&channel),
                encode(MEMBER)
            ),
            "ChannelMembership",
        ),
        (
            "DescribeChannelModerator",
            format!(
                "/channels/{}/moderators/{}",
                encode(&channel),
                encode(MEMBER)
            ),
            "ChannelModerator",
        ),
        (
            "DescribeChannelBan",
            format!("/channels/{}/bans/{}", encode(&channel), encode(OUTSIDER)),
            "ChannelBan",
        ),
        (
            "GetChannelMessage",
            format!(
                "/channels/{}/messages/{}",
                encode(&channel),
                encode(&message_id)
            ),
            "ChannelMessage",
        ),
        (
            "ListChannelMemberships",
            format!("/channels/{}/memberships", encode(&channel)),
            "ChannelMemberships",
        ),
        (
            "ListChannelModerators",
            format!("/channels/{}/moderators", encode(&channel)),
            "ChannelModerators",
        ),
        (
            "ListChannelBans",
            format!("/channels/{}/bans", encode(&channel)),
            "ChannelBans",
        ),
        (
            "ListChannelMessages",
            format!("/channels/{}/messages", encode(&channel)),
            "ChannelMessages",
        ),
    ];

    for (label, uri, member) in &served {
        let reply = emulator.call(CREATOR, "GET", uri, None).await;
        assert_eq!(
            reply.status, 200,
            "case {label:?}: a resolvable resource must answer 200, got {} {:?}",
            reply.status, reply.body
        );
        assert!(
            !reply.body[member].is_null(),
            "case {label:?}: the answer must carry {member}, body {:?}",
            reply.body
        );
    }
}

// ---------------------------------------------------------------------------
// The pagination-token refusal every paginated listing shares
// ---------------------------------------------------------------------------

/// The sentence a `NextToken` refusal carries, as AWS words it: the fixed prefix, the
/// operation AS INVOKED, then the reason the token failed.
fn token_exception(operation: &str, reason: &str) -> String {
    format!("Pagination token exception in operation '{operation}': {reason}")
}

/// The reason clause a token whose wrapper does not decode at all is refused with.
const DECODING_REASON: &str = "decoding error; possible tampering detected";
/// The reason clause a token whose sealed payload does not open is refused with.
const DECRYPTION_REASON: &str = "decryption error";

/// A token wrapped under an envelope schema this service does not issue: base64 of the
/// three bytes `zzz` (0x7a 0x7a 0x7a), whose leading two read as the big-endian envelope
/// id 0x7a7a = 31354.
const FOREIGN_ENVELOPE_TOKEN: &str = "enp6";
/// The reason clause that token is refused with, naming the schema IT carries.
const FOREIGN_ENVELOPE_REASON: &str = "invalid payload wrapping schema 31354";

/// The error SHAPE `x-amzn-errortype` names, stripped of the optional `namespace#` prefix
/// and `:sdk-url` suffix the restJson1 protocol allows around it.
fn error_shape(reply: &crate::channel_membership::Reply) -> &str {
    let shape = reply
        .error_type
        .split('#')
        .next_back()
        .unwrap_or(&reply.error_type);
    shape.split(':').next().unwrap_or(shape)
}

/// The `message` the refusal carries: a modelled error shape of this service names the
/// member `Message`, the framework-level pagination refusal names it `message`, so both
/// spellings are read here.
fn refusal_message(reply: &crate::channel_membership::Reply) -> &str {
    reply
        .body
        .get("Message")
        .or_else(|| reply.body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
}

/// RULE: every paginated listing reads its `NextToken` through ONE path, so a token that
/// yields no cursor is refused with HTTP 400 `ValidationException` whose message names the
/// operation AS INVOKED and the reason the token failed — a wrapper that does not decode,
/// an envelope schema this service never issues, or a sealed payload this store did not
/// mint — and never with a per-operation sentence of its own.
///
/// The rows span every paginated listing this slice serves and all three reasons, so a
/// refusal written for one operation or one failure mode cannot pass: the operation name
/// in the sentence has to be the one invoked, and the reason the one the token earned.
#[tokio::test]
async fn an_unusable_next_token_is_refused_with_the_pagination_token_exception() {
    let emulator = Emulator::new();
    let channel = emulator
        .channel("paged", "paged-token", "RESTRICTED", "PUBLIC")
        .await;
    // A second channel, so `ListChannels` has a page to hand a token out for: the token
    // below is a REAL one of this store, which is the only way to exercise the failure
    // that is neither a decode nor an unknown envelope.
    let _second = emulator
        .channel("paged-2", "paged-2-token", "RESTRICTED", "PUBLIC")
        .await;
    let paged = emulator
        .call(
            CREATOR,
            "GET",
            &format!(
                "/channels?app-instance-arn={}&max-results=1",
                encode(APP_INSTANCE)
            ),
            None,
        )
        .await;
    let issued = paged
        .body
        .get("NextToken")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("seeding an issued token: expected a NextToken, got {paged:?}")
        })
        .to_string();
    // The issued token with its last eight characters replaced: still base64 of the same
    // length, so it decodes and carries this service's own envelope, and only the sealed
    // payload behind it fails to open.
    let altered = format!("{}AAAAAAAA", &issued[..issued.len() - 8]);

    // Every listing addressed by the operation name its refusal has to carry.
    let listings: Vec<(&str, &str, String, Option<Value>)> = vec![
        (
            "ListChannels",
            "GET",
            format!("/channels?app-instance-arn={}", encode(APP_INSTANCE)),
            None,
        ),
        (
            "ListChannelFlows",
            "GET",
            format!("/channel-flows?app-instance-arn={}", encode(APP_INSTANCE)),
            None,
        ),
        (
            "ListChannelBans",
            "GET",
            format!("/channels/{}/bans", encode(&channel)),
            None,
        ),
        (
            "ListChannelMemberships",
            "GET",
            format!("/channels/{}/memberships", encode(&channel)),
            None,
        ),
        (
            "ListChannelMessages",
            "GET",
            format!("/channels/{}/messages", encode(&channel)),
            None,
        ),
        (
            "ListChannelModerators",
            "GET",
            format!("/channels/{}/moderators", encode(&channel)),
            None,
        ),
        (
            "SearchChannels",
            "POST",
            "/channels?operation=search".to_string(),
            Some(json!({
                "Fields": [{ "Key": "MEMBERS", "Values": [CREATOR], "Operator": "INCLUDES" }],
            })),
        ),
    ];

    // (case, the token the request carries, the reason the refusal owes it)
    let tokens: [(&str, &str, &str); 4] = [
        (
            "text that is not a token encoding at all",
            "unissued-00000000000000000000000000000000",
            DECODING_REASON,
        ),
        (
            "a token too short to carry an envelope id",
            // base64 of the single byte 0x00.
            "AA==",
            DECODING_REASON,
        ),
        (
            "a token wrapped under an envelope schema this service never issues",
            FOREIGN_ENVELOPE_TOKEN,
            FOREIGN_ENVELOPE_REASON,
        ),
        (
            "a token this service issued, with its tail altered",
            altered.as_str(),
            DECRYPTION_REASON,
        ),
    ];

    for (operation, method, uri, body) in &listings {
        for (case, token, reason) in &tokens {
            let separator = if uri.contains('?') { '&' } else { '?' };
            let uri = format!("{uri}{separator}next-token={}", encode(token));
            let reply = emulator
                .call(CREATOR, method, &uri, body.as_ref())
                .await;
            let expected = token_exception(operation, reason);
            assert_eq!(
                (reply.status, error_shape(&reply), refusal_message(&reply)),
                (400, "ValidationException", expected.as_str()),
                "case {operation} / {case:?} ({token}): expected HTTP 400 ValidationException \
                 {expected:?}, got {} {:?} ({:?})",
                reply.status,
                reply.error_type,
                reply.body
            );
        }
    }
}

/// RULE: a token this service ISSUED still resumes its listing, and the next page is the
/// one after the page the token ended — the refusal above is about tokens the service did
/// not mint, not about pagination.
///
/// The rows span the listings whose collections this case can fill: a channel's messages,
/// its memberships and its app instance's channels.
#[tokio::test]
async fn a_next_token_this_service_issued_resumes_its_listing() {
    let emulator = Emulator::new();
    let first_channel = emulator
        .channel("resume-a", "resume-a-token", "RESTRICTED", "PUBLIC")
        .await;
    let second_channel = emulator
        .channel("resume-b", "resume-b-token", "RESTRICTED", "PUBLIC")
        .await;
    for member in [MEMBER, OUTSIDER] {
        let added = emulator
            .call(
                CREATOR,
                "POST",
                &format!("/channels/{}/memberships", encode(&first_channel)),
                Some(&json!({ "MemberArn": member, "Type": "DEFAULT" })),
            )
            .await;
        assert_eq!(
            added.status, 201,
            "seeding the member {member} must answer 201, got {} {:?}",
            added.status, added.body
        );
    }
    for index in 0..2 {
        let sent = emulator
            .call(
                CREATOR,
                "POST",
                &format!("/channels/{}/messages", encode(&first_channel)),
                Some(&json!({
                    "Content": format!("message {index}"),
                    "Type": "STANDARD",
                    "Persistence": "PERSISTENT",
                    "ClientRequestToken": format!("resume-msg-{index}"),
                })),
            )
            .await;
        assert_eq!(
            sent.status, 201,
            "seeding message {index} must answer 201, got {} {:?}",
            sent.status, sent.body
        );
    }

    // (case, the listing's URI, the output member the page arrives in)
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "ListChannels",
            format!("/channels?app-instance-arn={}", encode(APP_INSTANCE)),
            "Channels",
        ),
        (
            "ListChannelMemberships",
            format!("/channels/{}/memberships", encode(&first_channel)),
            "ChannelMemberships",
        ),
        (
            "ListChannelMessages",
            format!("/channels/{}/messages", encode(&first_channel)),
            "ChannelMessages",
        ),
    ];

    for (case, uri, member) in &rows {
        let separator = if uri.contains('?') { '&' } else { '?' };
        let first = emulator
            .call(CREATOR, "GET", &format!("{uri}{separator}max-results=1"), None)
            .await;
        assert_eq!(
            first.status, 200,
            "case {case:?}: the first page must answer 200, got {} {:?}",
            first.status, first.body
        );
        let page = first.body[member]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a {member} list, got {:?}", first.body));
        assert_eq!(
            page.len(),
            1,
            "case {case:?}: expected one entry per page, got {page:?}"
        );
        let token = first
            .body
            .get("NextToken")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a NextToken with more to come, got {:?}", first.body)
            })
            .to_string();
        let second = emulator
            .call(
                CREATOR,
                "GET",
                &format!(
                    "{uri}{separator}max-results=1&next-token={}",
                    encode(&token)
                ),
                None,
            )
            .await;
        assert_eq!(
            second.status, 200,
            "case {case:?}: the page a token this service issued names must answer 200, got {} {:?}",
            second.status, second.body
        );
        let next_page = second.body[member]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a {member} list, got {:?}", second.body));
        assert_eq!(
            next_page.len(),
            1,
            "case {case:?}: expected one entry on the resumed page, got {next_page:?}"
        );
        assert_ne!(
            next_page, page,
            "case {case:?}: the resumed page must be the one AFTER the first, got {next_page:?}"
        );
    }
    // The second channel is what gave `ListChannels` a second page to resume onto.
    assert!(
        !second_channel.is_empty(),
        "the second channel must have been created"
    );
}

// ---------------------------------------------------------------------------
// The AppInstanceArn an operation is read against
// ---------------------------------------------------------------------------

/// RULE: a member documented as the ARN of an App Instance has to NAME one — an
/// `arn:<partition>:chime:<region>:<account>:app-instance/<id>` — and an ARN that
/// satisfies `ChimeArn`'s modelled pattern while naming anything else is refused with the
/// modelled `BadRequestException` (HTTP 400) and the fixed sentence the service words that
/// refusal with, instead of being answered about a scope that does not exist.
///
/// The rows span the ways such an ARN misses: another vendor's namespace, no resource type
/// at all, the app-instance type with no id, and a resource UNDER an app instance (a
/// channel of this service, an identity of the family's). The last row is the ARN of a
/// real app instance, which every operation serves — so the refusal is a decision and not
/// a blanket answer.
#[tokio::test]
async fn an_app_instance_arn_that_names_no_app_instance_is_refused() {
    let emulator = Emulator::new();
    let channel = emulator
        .channel("owned", "owned-token", "RESTRICTED", "PUBLIC")
        .await;

    // (case, the AppInstanceArn the request carries)
    let refused: Vec<(&str, String)> = vec![
        (
            "an ARN with no resource type at all",
            "arn:aws:chime:x:y:z".to_string(),
        ),
        (
            "another vendor's namespace",
            "arn:aws:sqs:us-east-1:111122223333:app-instance/ai1".to_string(),
        ),
        (
            "the app-instance type with no id",
            "arn:aws:chime:us-east-1:111122223333:app-instance".to_string(),
        ),
        (
            "the app-instance type with an empty id",
            "arn:aws:chime:us-east-1:111122223333:app-instance/".to_string(),
        ),
        (
            "a channel of this service, not its app instance",
            channel.clone(),
        ),
        (
            "an identity of the family, not its app instance",
            format!("{APP_INSTANCE}/user/alice"),
        ),
    ];

    for (index, (case, app_instance_arn)) in refused.iter().enumerate() {
        // (operation, method, uri, body)
        let requests: Vec<(&str, &str, String, Option<Value>)> = vec![
            (
                "ListChannels",
                "GET",
                format!("/channels?app-instance-arn={}", encode(app_instance_arn)),
                None,
            ),
            (
                "ListChannelFlows",
                "GET",
                format!("/channel-flows?app-instance-arn={}", encode(app_instance_arn)),
                None,
            ),
            (
                "CreateChannel",
                "POST",
                "/channels".to_string(),
                Some(json!({
                    "AppInstanceArn": app_instance_arn,
                    "Name": "no-owner",
                    "ClientRequestToken": format!("no-owner-{index}"),
                })),
            ),
            (
                "CreateChannelFlow",
                "POST",
                "/channel-flows".to_string(),
                Some(json!({
                    "AppInstanceArn": app_instance_arn,
                    "Name": "no-owner-flow",
                    "ClientRequestToken": format!("no-owner-flow-{index}"),
                    "Processors": [{
                        "Name": "processor-1",
                        "ExecutionOrder": 1,
                        "FallbackAction": "ABORT",
                        "Configuration": {
                            "Lambda": {
                                "ResourceArn": "arn:aws:lambda:us-east-1:111122223333:function:redact",
                                "InvocationType": "ASYNC",
                            },
                        },
                    }],
                })),
            ),
        ];
        for (operation, method, uri, body) in &requests {
            let reply = emulator.call(CREATOR, method, uri, body.as_ref()).await;
            assert_eq!(
                (
                    reply.status,
                    reply.error_code(),
                    refusal_message(&reply)
                ),
                (400, "BadRequestException", UNRESOLVABLE_APP_INSTANCE),
                "case {operation} / {case:?} ({app_instance_arn}): expected HTTP 400 \
                 BadRequestException {UNRESOLVABLE_APP_INSTANCE:?}, got {} {:?}",
                reply.status,
                reply.body
            );
        }
    }

    // A refused create left nothing behind, and the app instance that DOES exist is still
    // served: its one channel is listed.
    let listed = emulator
        .call(
            CREATOR,
            "GET",
            &format!("/channels?app-instance-arn={}", encode(APP_INSTANCE)),
            None,
        )
        .await;
    let names: Vec<&str> = listed.body["Channels"]
        .as_array()
        .unwrap_or_else(|| panic!("expected a Channels list, got {:?}", listed.body))
        .iter()
        .filter_map(|summary| summary["Name"].as_str())
        .collect();
    assert_eq!(
        (listed.status, names),
        (200, vec!["owned"]),
        "case \"the app instance that exists\": expected its one channel, got {} {:?}",
        listed.status,
        listed.body
    );
}

// ---------------------------------------------------------------------------
// SubChannelId: the dimension only an ELASTIC channel has
// ---------------------------------------------------------------------------

/// The `Message` a `SubChannelId` on a channel that is NOT elastic is refused with, as AWS
/// words that refusal. The WHOLE sentence is fixed text: it carries neither the sub-channel
/// the caller named nor the channel it named, so every such refusal reads identically.
const NON_ELASTIC_SUB_CHANNEL: &str = "Non elastic channel must not specify SubChannelId.";

/// The `SubChannelId` values the tables below span, taken from the modelled shape's own
/// constraints (`smithy_query(query="shape", shape="SubChannelId")`: `len 1..128`, pattern
/// `^[-_a-zA-Z0-9]*$`): the shortest id the length allows, a digits-only id, one carrying
/// both punctuation characters the pattern admits, and one at the modelled maximum length.
/// The refusal must be the same sentence for all of them.
fn sub_channel_ids() -> Vec<String> {
    vec![
        "a".to_string(),
        "1".to_string(),
        "sub-channel_7B".to_string(),
        "s".repeat(128),
    ]
}

/// Every request this slice serves that accepts the optional `SubChannelId`, carrying
/// `sub`: the operation's name, HTTP method, URI and body, with the member in the query or
/// in the body exactly as the model binds it.
///
/// `token` keeps the idempotency tokens distinct between rows of one table.
fn sub_channel_requests(
    channel: &str,
    message_id: &str,
    member: &str,
    sub: &str,
    token: &str,
) -> Vec<(&'static str, &'static str, String, Option<Value>)> {
    vec![
        (
            "ListChannelMemberships",
            "GET",
            format!(
                "/channels/{}/memberships?sub-channel-id={}",
                encode(channel),
                encode(sub)
            ),
            None,
        ),
        (
            "ListChannelMessages",
            "GET",
            format!(
                "/channels/{}/messages?sub-channel-id={}",
                encode(channel),
                encode(sub)
            ),
            None,
        ),
        (
            "GetChannelMessage",
            "GET",
            format!(
                "/channels/{}/messages/{}?sub-channel-id={}",
                encode(channel),
                encode(message_id),
                encode(sub)
            ),
            None,
        ),
        (
            "GetChannelMessageStatus",
            "GET",
            format!(
                "/channels/{}/messages/{}?scope=message-status&sub-channel-id={}",
                encode(channel),
                encode(message_id),
                encode(sub)
            ),
            None,
        ),
        (
            "DeleteChannelMessage",
            "DELETE",
            format!(
                "/channels/{}/messages/{}?sub-channel-id={}",
                encode(channel),
                encode(message_id),
                encode(sub)
            ),
            None,
        ),
        (
            "RedactChannelMessage",
            "POST",
            format!(
                "/channels/{}/messages/{}?operation=redact",
                encode(channel),
                encode(message_id)
            ),
            Some(json!({ "SubChannelId": sub })),
        ),
        (
            "UpdateChannelMessage",
            "PUT",
            format!(
                "/channels/{}/messages/{}",
                encode(channel),
                encode(message_id)
            ),
            Some(json!({ "Content": "edited", "SubChannelId": sub })),
        ),
        (
            "SendChannelMessage",
            "POST",
            format!("/channels/{}/messages", encode(channel)),
            Some(json!({
                "Content": "routed nowhere",
                "Type": "STANDARD",
                "Persistence": "PERSISTENT",
                "ClientRequestToken": format!("sub-send-{token}"),
                "SubChannelId": sub,
            })),
        ),
        (
            "CreateChannelMembership",
            "POST",
            format!("/channels/{}/memberships", encode(channel)),
            Some(json!({ "MemberArn": OUTSIDER, "Type": "DEFAULT", "SubChannelId": sub })),
        ),
        (
            "DescribeChannelMembership",
            "GET",
            format!(
                "/channels/{}/memberships/{}?sub-channel-id={}",
                encode(channel),
                encode(member),
                encode(sub)
            ),
            None,
        ),
        (
            "DeleteChannelMembership",
            "DELETE",
            format!(
                "/channels/{}/memberships/{}?sub-channel-id={}",
                encode(channel),
                encode(member),
                encode(sub)
            ),
            None,
        ),
    ]
}

/// Seed one PERSISTENT message sent by `bearer` and answer its `MessageId`.
async fn seed_message(emulator: &Emulator, bearer: &str, channel: &str, token: &str) -> String {
    let reply = emulator
        .call(
            bearer,
            "POST",
            &format!("/channels/{}/messages", encode(channel)),
            Some(&json!({
                "Content": "seeded",
                "Type": "STANDARD",
                "Persistence": "PERSISTENT",
                "ClientRequestToken": token,
            })),
        )
        .await;
    assert_eq!(
        reply.status, 201,
        "seeding a message must answer 201, got {} {:?}",
        reply.status, reply.body
    );
    reply.body["MessageId"]
        .as_str()
        .unwrap_or_else(|| panic!("SendChannelMessage must return a MessageId, got {:?}", reply.body))
        .to_string()
}

/// RULE: a `SubChannelId` addresses a SUB-CHANNEL of the channel the request names, and only
/// an elastic channel — one created with an `ElasticChannelConfiguration` — has any, so every
/// operation that accepts the member refuses it on a channel that carries no such
/// configuration with HTTP 400 `BadRequestException`, `Code` `BadRequest` and the one fixed
/// sentence [`NON_ELASTIC_SUB_CHANNEL`], into which nothing from the request is interpolated.
///
/// The rows span the operation (every one this slice serves that accepts `SubChannelId`,
/// with the member bound in the query and in the body), the id supplied
/// ([`sub_channel_ids`], across the modelled length and pattern), and the channel's `Mode`
/// and `Privacy` — because the verdict depends on the channel's elasticity and on nothing
/// else. `DeleteChannelMessage` and `DeleteChannelMembership` also pin the ORDER: the
/// request is malformed for this channel whoever sent it, so the 400 is reached by a caller
/// whose role on the channel would not carry the action at all.
#[tokio::test]
async fn a_sub_channel_id_on_a_non_elastic_channel_is_refused_with_the_fixed_sentence() {
    let emulator = Emulator::new();

    // Both `ChannelMode` values beside both `ChannelPrivacy` values: the creator is a
    // member and a moderator of each, so every row's channel resolves for it.
    for (index, (mode, privacy)) in [
        ("UNRESTRICTED", "PUBLIC"),
        ("RESTRICTED", "PRIVATE"),
        ("UNRESTRICTED", "PRIVATE"),
        ("RESTRICTED", "PUBLIC"),
    ]
    .iter()
    .enumerate()
    {
        let label = format!("{mode}/{privacy}");
        let channel = emulator
            .channel(
                &format!("standard-{index}"),
                &format!("standard-token-{index}"),
                mode,
                privacy,
            )
            .await;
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
            "case {label}: seeding the member must answer 201, got {} {:?}",
            added.status, added.body
        );
        let message_id = seed_message(
            &emulator,
            CREATOR,
            &channel,
            &format!("seed-token-{index}"),
        )
        .await;

        for (position, sub) in sub_channel_ids().iter().enumerate() {
            for (operation, method, uri, body) in sub_channel_requests(
                &channel,
                &message_id,
                MEMBER,
                sub,
                &format!("{index}-{position}"),
            ) {
                let reply = emulator.call(CREATOR, method, &uri, body.as_ref()).await;
                assert_eq!(
                    (
                        reply.status,
                        reply.error_code(),
                        error_shape(&reply),
                        reply.body["Code"].as_str().unwrap_or("<no Code>"),
                        refusal_message(&reply),
                    ),
                    (
                        400,
                        "BadRequestException",
                        "BadRequestException",
                        "BadRequest",
                        NON_ELASTIC_SUB_CHANNEL,
                    ),
                    "case {operation} on a {label} channel with SubChannelId of {} \
                     character(s): expected HTTP 400 BadRequestException / BadRequest \
                     {NON_ELASTIC_SUB_CHANNEL:?}, got {} {:?}",
                    sub.len(),
                    reply.status,
                    reply.body
                );
                // A one- or two-character id can occur inside the sentence's own words, so
                // the "nothing is interpolated" check is made with the ids that cannot.
                if sub.len() > 2 {
                    assert!(
                        !refusal_message(&reply).contains(sub.as_str()),
                        "case {operation} on a {label} channel: the sentence is fixed text, \
                         so the supplied SubChannelId must not appear in it, got {:?}",
                        refusal_message(&reply)
                    );
                }
            }
        }

        // Nothing the refused calls addressed changed: the message is still readable and
        // unredacted, with the content it was sent with, and both memberships survive.
        let read = emulator
            .call(
                CREATOR,
                "GET",
                &format!(
                    "/channels/{}/messages/{}",
                    encode(&channel),
                    encode(&message_id)
                ),
                None,
            )
            .await;
        assert_eq!(
            (
                read.status,
                read.body["ChannelMessage"]["Content"].as_str(),
                read.body["ChannelMessage"]["Redacted"].as_bool(),
            ),
            (200, Some("seeded"), Some(false)),
            "case {label}: a refused SubChannelId request must leave the message as it was, \
             got {} {:?}",
            read.status,
            read.body
        );
        let listed = emulator
            .call(
                CREATOR,
                "GET",
                &format!("/channels/{}/memberships", encode(&channel)),
                None,
            )
            .await;
        let mut members: Vec<&str> = listed.body["ChannelMemberships"]
            .as_array()
            .unwrap_or_else(|| panic!("expected a ChannelMemberships list, got {:?}", listed.body))
            .iter()
            .filter_map(|row| row["Member"]["Arn"].as_str())
            .collect();
        members.sort_unstable();
        assert_eq!(
            (listed.status, members),
            (200, vec![CREATOR, MEMBER]),
            "case {label}: a refused SubChannelId request must neither add nor remove a \
             membership, got {} {:?}",
            listed.status,
            listed.body
        );
    }
}

/// RULE's other side: the refusal is a property of the CHANNEL, so a channel that IS
/// elastic — created with an `ElasticChannelConfiguration`, which `DescribeChannel` reports
/// back — is never answered the non-elastic sentence. This emulator holds no state for a
/// sub-channel's memberships or messages, so addressing one is answered HTTP 501
/// `NotImplemented` ("not written yet"), which a caller can tell apart from the modelled
/// 400 a standard channel owes.
#[tokio::test]
async fn a_sub_channel_id_on_an_elastic_channel_is_not_the_non_elastic_refusal() {
    let emulator = Emulator::new();
    // The configuration's members at the bounds the model states
    // (`smithy_query(query="shape", shape="ElasticChannelConfiguration")`:
    // `MaximumSubChannels` min 2, `TargetMembershipsPerSubChannel` min 2,
    // `MinimumMembershipPercentage` range 1..40).
    let configuration = json!({
        "MaximumSubChannels": 2,
        "TargetMembershipsPerSubChannel": 2,
        "MinimumMembershipPercentage": 40,
    });
    let created = emulator
        .call(
            CREATOR,
            "POST",
            "/channels",
            Some(&json!({
                "AppInstanceArn": APP_INSTANCE,
                "Name": "elastic",
                "ClientRequestToken": "elastic-token",
                "ElasticChannelConfiguration": configuration,
            })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "CreateChannel with an ElasticChannelConfiguration must answer 201, got {} {:?}",
        created.status, created.body
    );
    let channel = created.body["ChannelArn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateChannel must return a ChannelArn, got {:?}", created.body))
        .to_string();

    // The channel really is elastic: the store reports the configuration it was created
    // with, which is what the admission rule reads.
    let described = emulator
        .call(
            CREATOR,
            "GET",
            &format!("/channels/{}", encode(&channel)),
            None,
        )
        .await;
    assert_eq!(
        (
            described.status,
            &described.body["Channel"]["ElasticChannelConfiguration"],
        ),
        (200, &configuration),
        "DescribeChannel must report the ElasticChannelConfiguration it stored, got {} {:?}",
        described.status,
        described.body
    );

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
        "seeding the member must answer 201, got {} {:?}",
        added.status, added.body
    );
    let message_id = seed_message(&emulator, CREATOR, &channel, "elastic-seed").await;

    for (operation, method, uri, body) in
        sub_channel_requests(&channel, &message_id, MEMBER, "subone", "elastic")
    {
        let reply = emulator.call(CREATOR, method, &uri, body.as_ref()).await;
        assert_ne!(
            refusal_message(&reply),
            NON_ELASTIC_SUB_CHANNEL,
            "case {operation}: an ELASTIC channel must never be answered the non-elastic \
             refusal, got {} {:?}",
            reply.status,
            reply.body
        );
        assert_eq!(
            (reply.status, error_shape(&reply)),
            (501, "NotImplemented"),
            "case {operation}: addressing a sub-channel of an elastic channel is not served \
             here, so it must answer 501 NotImplemented, got {} {:?}",
            reply.status,
            reply.body
        );
    }
}

/// RULE: `GetChannelMessageStatus` reports the status the addressed message carries in the
/// store — the status the send recorded — and only to the message's SENDER, as the model
/// states ("Only the message sender can invoke this API"); every other caller, and a
/// message the channel does not hold, is the modelled `ForbiddenException`. Reading the
/// status changes nothing a later caller sees.
///
/// The rows span the caller's role on the message (its sender, a plain member who sent
/// another message, the channel's moderator who did not send it, an outsider) and the
/// message addressed (one each sender sent, one the channel never held, one redacted after
/// it was sent).
#[tokio::test]
async fn get_channel_message_status_reports_the_stored_status_to_the_sender() {
    let emulator = Emulator::new();
    let channel = emulator
        .channel("status", "status-token", "UNRESTRICTED", "PUBLIC")
        .await;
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
        "seeding the member must answer 201, got {} {:?}",
        added.status, added.body
    );
    let by_creator = seed_message(&emulator, CREATOR, &channel, "status-creator").await;
    let by_member = seed_message(&emulator, MEMBER, &channel, "status-member").await;

    let status_uri = |message_id: &str| {
        format!(
            "/channels/{}/messages/{}?scope=message-status",
            encode(&channel),
            encode(message_id)
        )
    };

    // Each sender reads its OWN message's status, and the status is the one the send
    // recorded rather than a value this read invented.
    for (label, bearer, message_id) in [
        ("the creator reads the message it sent", CREATOR, &by_creator),
        ("the member reads the message it sent", MEMBER, &by_member),
    ] {
        let reply = emulator
            .call(bearer, "GET", &status_uri(message_id), None)
            .await;
        assert_eq!(
            (
                reply.status,
                reply.body["Status"]["Value"].as_str(),
                reply.body["Status"].get("Detail"),
            ),
            (200, Some("SENT"), None),
            "case {label:?}: expected HTTP 200 with the stored status, got {} {:?}",
            reply.status,
            reply.body
        );
        // The send itself reported the same status for the same message, so the read is
        // computed from what was stored.
        let sent = emulator
            .call(
                bearer,
                "GET",
                &format!(
                    "/channels/{}/messages/{}",
                    encode(&channel),
                    encode(message_id)
                ),
                None,
            )
            .await;
        assert_eq!(
            sent.body["ChannelMessage"]["Status"]["Value"].as_str(),
            reply.body["Status"]["Value"].as_str(),
            "case {label:?}: the status read must agree with the message's own, got {:?} and \
             {:?}",
            sent.body,
            reply.body
        );
    }

    // Everyone who did not send the message, and a message the channel never held, are the
    // modelled 403 with this service's one authorization sentence.
    for (label, bearer, message_id) in [
        (
            "the channel's moderator did not send it",
            CREATOR,
            by_member.clone(),
        ),
        ("a member did not send it", MEMBER, by_creator.clone()),
        (
            "an outsider of the channel",
            OUTSIDER,
            by_creator.clone(),
        ),
        (
            "a message the channel never held",
            CREATOR,
            ABSENT_MESSAGE_ID.to_string(),
        ),
    ] {
        let reply = emulator
            .call(bearer, "GET", &status_uri(&message_id), None)
            .await;
        assert_eq!(
            (
                reply.status,
                error_shape(&reply),
                refusal_message(&reply)
            ),
            (403, "ForbiddenException", INSUFFICIENT_ACCESS),
            "case {label:?}: expected HTTP 403 ForbiddenException {INSUFFICIENT_ACCESS:?}, \
             got {} {:?}",
            reply.status,
            reply.body
        );
    }

    // A redaction removes what the message carried and leaves the message in the channel,
    // so its sender still reads a status for it — and reading it twice never changes it.
    let redacted = emulator
        .call(
            CREATOR,
            "POST",
            &format!(
                "/channels/{}/messages/{}?operation=redact",
                encode(&channel),
                encode(&by_creator)
            ),
            None,
        )
        .await;
    assert_eq!(
        redacted.status, 200,
        "RedactChannelMessage must answer 200, got {} {:?}",
        redacted.status, redacted.body
    );
    for round in ["first read after the redaction", "second read"] {
        let reply = emulator
            .call(CREATOR, "GET", &status_uri(&by_creator), None)
            .await;
        assert_eq!(
            (reply.status, reply.body["Status"]["Value"].as_str()),
            (200, Some("SENT")),
            "case {round:?}: the status read must report the stored status unchanged, got {} \
             {:?}",
            reply.status,
            reply.body
        );
    }
}

/// The `Message` a request that would expire an ELASTIC channel on its LAST MESSAGE is
/// refused with, as AWS words that refusal. The WHOLE sentence is fixed text — it spells the
/// criterion the way the service's prose does and carries neither the channel nor the day
/// count the caller supplied — so every such refusal reads identically.
const ELASTIC_LAST_MESSAGE_EXPIRATION: &str =
    "Elastic channels do not support expiration settings based on LastMessageTimestamp.";

/// Every value `ExpirationCriterion` accepts on the wire, from
/// `smithy_query(query="shape", shape="ExpirationCriterion")`.
const EXPIRATION_CRITERIA: [&str; 2] = ["CREATED_TIMESTAMP", "LAST_MESSAGE_TIMESTAMP"];

/// The day counts the tables below span: `ExpirationDays`' modelled bounds and one value
/// between them (`smithy_query(query="shape", shape="ExpirationSettings")`: `range 1..5475`),
/// because the verdict depends on the CRITERION and the channel, never on the day count.
const EXPIRATION_DAY_COUNTS: [i64; 3] = [1, 90, 5475];

/// The `ElasticChannelConfiguration` values the tables span, each inside the modelled
/// constraints (`smithy_query(query="shape", shape="ElasticChannelConfiguration")`:
/// `MaximumSubChannels` min 2, `TargetMembershipsPerSubChannel` min 2,
/// `MinimumMembershipPercentage` range 1..40).
fn elastic_configurations() -> Vec<(&'static str, Value)> {
    vec![
        (
            "every member at its modelled minimum",
            json!({
                "MaximumSubChannels": 2,
                "TargetMembershipsPerSubChannel": 2,
                "MinimumMembershipPercentage": 1,
            }),
        ),
        (
            "a larger channel, the percentage at its modelled maximum",
            json!({
                "MaximumSubChannels": 64,
                "TargetMembershipsPerSubChannel": 1024,
                "MinimumMembershipPercentage": 40,
            }),
        ),
    ]
}

/// The `ExpirationSettings` body a `PutChannelExpirationSettings` carries.
fn expiration_settings(days: i64, criterion: &str) -> Value {
    json!({ "ExpirationSettings": { "ExpirationDays": days, "ExpirationCriterion": criterion } })
}

/// `PUT /channels/{ChannelArn}/expiration-settings` as [`CREATOR`], the channel's moderator.
async fn put_expiration(
    emulator: &Emulator,
    channel: &str,
    body: &Value,
) -> crate::channel_membership::Reply {
    emulator
        .call(
            CREATOR,
            "PUT",
            &format!("/channels/{}/expiration-settings", encode(channel)),
            Some(body),
        )
        .await
}

/// The `Channel.ExpirationSettings` `DescribeChannel` reports for `channel`, read as
/// [`CREATOR`]: absent and present are different answers.
async fn reported_expiration(emulator: &Emulator, channel: &str) -> Option<Value> {
    let reply = emulator
        .call(
            CREATOR,
            "GET",
            &format!("/channels/{}", encode(channel)),
            None,
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "DescribeChannel must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    reply.body["Channel"].get("ExpirationSettings").cloned()
}

/// Create a channel under [`APP_INSTANCE`] as [`CREATOR`], with the `ElasticChannelConfiguration`
/// and `ExpirationSettings` the row asks for, and answer the reply.
async fn create_channel(
    emulator: &Emulator,
    token: &str,
    channel_id: &str,
    elastic: Option<&Value>,
    expiration: Option<&Value>,
) -> crate::channel_membership::Reply {
    let mut request = json!({
        "AppInstanceArn": APP_INSTANCE,
        "Name": "expiry",
        "ClientRequestToken": token,
        "ChannelId": channel_id,
    });
    if let Some(elastic) = elastic {
        request["ElasticChannelConfiguration"] = elastic.clone();
    }
    if let Some(expiration) = expiration {
        request["ExpirationSettings"] = expiration.clone();
    }
    emulator.call(CREATOR, "POST", "/channels", Some(&request)).await
}

/// RULE: a channel created with an `ElasticChannelConfiguration` keeps its messages in its
/// sub-channels, so it has no last-message instant to expire on: expiration settings whose
/// `ExpirationCriterion` is `LAST_MESSAGE_TIMESTAMP` are refused for such a channel with HTTP
/// 400 `BadRequestException`, `Code` `BadRequest` and the one fixed sentence
/// [`ELASTIC_LAST_MESSAGE_EXPIRATION`], BEFORE anything is written — so no later read of the
/// channel reports them — while `CREATED_TIMESTAMP` is accepted for either kind of channel and
/// `LAST_MESSAGE_TIMESTAMP` is accepted for a channel created without that configuration.
///
/// The rows span the elastic configuration ([`elastic_configurations`]), the day count
/// ([`EXPIRATION_DAY_COUNTS`], both modelled bounds and one between them) and the criterion
/// ([`EXPIRATION_CRITERIA`], the whole modelled catalog), because the verdict depends on the
/// channel's elasticity and the criterion alone. Each refused call is also made on a channel
/// that already carries accepted settings, which pins that the refusal leaves them alone.
#[tokio::test]
async fn last_message_expiration_is_refused_for_an_elastic_channel() {
    let emulator = Emulator::new();

    for (index, (configuration_label, configuration)) in
        elastic_configurations().into_iter().enumerate()
    {
        let elastic = create_channel(
            &emulator,
            &format!("elastic-expiry-{index}"),
            &format!("elastic-expiry-{index}"),
            Some(&configuration),
            None,
        )
        .await;
        assert_eq!(
            elastic.status, 201,
            "case {configuration_label:?}: CreateChannel with an ElasticChannelConfiguration \
             must answer 201, got {} {:?}",
            elastic.status, elastic.body
        );
        let channel = elastic.body["ChannelArn"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {configuration_label:?}: CreateChannel must return a ChannelArn, got {:?}", elastic.body)
            })
            .to_string();

        for days in EXPIRATION_DAY_COUNTS {
            // The settings the channel is left carrying before each refusal: the criterion an
            // elastic channel DOES support, so the refusal below has something to leave alone.
            let accepted = expiration_settings(days, EXPIRATION_CRITERIA[0]);
            let reply = put_expiration(&emulator, &channel, &accepted).await;
            assert_eq!(
                (reply.status, reply.body.get("ExpirationSettings")),
                (200, accepted.get("ExpirationSettings")),
                "case {configuration_label:?} / {days} days / CREATED_TIMESTAMP: an elastic \
                 channel may expire on its creation instant, got {} {:?}",
                reply.status,
                reply.body
            );
            let in_force = reported_expiration(&emulator, &channel).await;
            assert_eq!(
                in_force.as_ref(),
                accepted.get("ExpirationSettings"),
                "case {configuration_label:?} / {days} days / CREATED_TIMESTAMP: \
                 DescribeChannel must report the settings in force, got {in_force:?}"
            );

            let refused =
                put_expiration(&emulator, &channel, &expiration_settings(days, EXPIRATION_CRITERIA[1]))
                    .await;
            assert_eq!(
                (
                    refused.status,
                    refused.error_code(),
                    error_shape(&refused),
                    refused.body["Code"].as_str().unwrap_or("<no Code>"),
                    refusal_message(&refused),
                ),
                (
                    400,
                    "BadRequestException",
                    "BadRequestException",
                    "BadRequest",
                    ELASTIC_LAST_MESSAGE_EXPIRATION,
                ),
                "case {configuration_label:?} / {days} days / LAST_MESSAGE_TIMESTAMP: expected \
                 HTTP 400 BadRequestException / BadRequest \
                 {ELASTIC_LAST_MESSAGE_EXPIRATION:?}, got {} {:?}",
                refused.status,
                refused.body
            );
            assert!(
                !refusal_message(&refused).contains(&days.to_string())
                    && !refusal_message(&refused).contains(channel.as_str()),
                "case {configuration_label:?} / {days} days / LAST_MESSAGE_TIMESTAMP: the \
                 sentence is fixed text, so neither the day count nor the channel may appear \
                 in it, got {:?}",
                refusal_message(&refused)
            );

            let after = reported_expiration(&emulator, &channel).await;
            assert_eq!(
                after, in_force,
                "case {configuration_label:?} / {days} days / LAST_MESSAGE_TIMESTAMP: a \
                 refused put must leave the settings in force alone, got {after:?}"
            );
        }
    }

    // RULE's other side: the refusal is a property of the CHANNEL, so a channel created
    // without an `ElasticChannelConfiguration` may be expired on its last message.
    let standard = emulator
        .channel("standard-expiry", "standard-expiry", "RESTRICTED", "PUBLIC")
        .await;
    for days in EXPIRATION_DAY_COUNTS {
        for criterion in EXPIRATION_CRITERIA {
            let settings = expiration_settings(days, criterion);
            let reply = put_expiration(&emulator, &standard, &settings).await;
            assert_eq!(
                (reply.status, reply.body.get("ExpirationSettings")),
                (200, settings.get("ExpirationSettings")),
                "case a non-elastic channel / {days} days / {criterion}: the settings must be \
                 accepted and echoed, got {} {:?}",
                reply.status,
                reply.body
            );
            let reported = reported_expiration(&emulator, &standard).await;
            assert_eq!(
                reported.as_ref(),
                settings.get("ExpirationSettings"),
                "case a non-elastic channel / {days} days / {criterion}: DescribeChannel must \
                 report the settings in force, got {reported:?}"
            );
        }
    }
}

/// RULE, applied where the elastic configuration and the expiration settings FIRST meet:
/// `CreateChannel` takes both, so a create that pairs an `ElasticChannelConfiguration` with
/// `ExpirationCriterion` `LAST_MESSAGE_TIMESTAMP` is refused with the same sentence and mints
/// no channel at all, while each other pairing is created and reported back.
///
/// The rows span the configuration supplied and omitted, the whole modelled criterion catalog
/// and the day count at both modelled bounds.
#[tokio::test]
async fn create_channel_refuses_last_message_expiration_with_an_elastic_configuration() {
    let emulator = Emulator::new();
    let configuration = elastic_configurations()
        .into_iter()
        .next()
        .expect("at least one elastic configuration")
        .1;

    for (index, days) in [1_i64, 5475].into_iter().enumerate() {
        for (criterion_index, criterion) in EXPIRATION_CRITERIA.into_iter().enumerate() {
            for (elastic_label, elastic) in [
                ("with an ElasticChannelConfiguration", Some(&configuration)),
                ("without one", None),
            ] {
                let label = format!("{elastic_label} / {days} days / {criterion}");
                let channel_id = format!("create-{index}-{criterion_index}-{}", elastic.is_some());
                let settings =
                    json!({ "ExpirationDays": days, "ExpirationCriterion": criterion });
                let reply = create_channel(
                    &emulator,
                    &channel_id,
                    &channel_id,
                    elastic,
                    Some(&settings),
                )
                .await;
                let arn = format!("{APP_INSTANCE}/channel/{channel_id}");

                let refused = elastic.is_some() && criterion == EXPIRATION_CRITERIA[1];
                if refused {
                    assert_eq!(
                        (
                            reply.status,
                            reply.error_code(),
                            error_shape(&reply),
                            reply.body["Code"].as_str().unwrap_or("<no Code>"),
                            refusal_message(&reply),
                        ),
                        (
                            400,
                            "BadRequestException",
                            "BadRequestException",
                            "BadRequest",
                            ELASTIC_LAST_MESSAGE_EXPIRATION,
                        ),
                        "case {label:?}: expected HTTP 400 BadRequestException / BadRequest \
                         {ELASTIC_LAST_MESSAGE_EXPIRATION:?}, got {} {:?}",
                        reply.status,
                        reply.body
                    );
                    // The refusal is before the write, so the channel the create would have
                    // minted does not exist: its ARN resolves for nobody.
                    let described = emulator
                        .call(CREATOR, "GET", &format!("/channels/{}", encode(&arn)), None)
                        .await;
                    assert_eq!(
                        (described.status, refusal_message(&described)),
                        (403, INSUFFICIENT_ACCESS),
                        "case {label:?}: a refused create must mint no channel, got {} {:?}",
                        described.status,
                        described.body
                    );
                } else {
                    assert_eq!(
                        (reply.status, reply.body["ChannelArn"].as_str()),
                        (201, Some(arn.as_str())),
                        "case {label:?}: the create must be accepted, got {} {:?}",
                        reply.status,
                        reply.body
                    );
                    let reported = reported_expiration(&emulator, &arn).await;
                    assert_eq!(
                        reported.as_ref(),
                        Some(&settings),
                        "case {label:?}: DescribeChannel must report the settings the create \
                         stored, got {reported:?}"
                    );
                }
            }
        }
    }
}
