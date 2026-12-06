// SPDX-License-Identifier: CC0-1.0

//! `DisassociateChannelFlow` across TWO services: the role the action needs is granted by
//! Chime SDK Identity and READ by Chime SDK Messaging.
//!
//! The rule under test: `DisassociateChannelFlow` removes the channel flow association the
//! request addresses only for a caller that moderates the channel or administers the
//! channel's app instance — and the only identities holding that administrator role are the
//! ones Chime SDK Identity promoted with `CreateAppInstanceAdmin`; every other caller is
//! refused with the modelled `ForbiddenException`, a channel flow that is not the one the
//! channel carries is refused with the modelled `BadRequestException`, and a refused request
//! writes nothing, so every later reader still reports the association exactly as it was.
//!
//! This suite needs BOTH services on one engine: the promotion is written by the identity
//! crate and the disassociation is judged by the messaging crate, and the point under test is
//! that the two agree about who administers the app instance. The messaging crate's own
//! `channel_flows` suite can only reach the moderator and the no-role halves of that gate,
//! because nothing there can promote an administrator.
//!
//! The rows span what the rule generalises over: the caller's role (the channel's creator —
//! its first moderator —, an identity promoted to administer the app instance, an identity
//! under the app instance with no role on the channel, and an identity under a DIFFERENT app
//! instance), and the channel the association is written on (both `ChannelPrivacy` values
//! and both `ChannelMode` values).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// Chime SDK Identity + Chime SDK Messaging on one engine, the request dispatcher and the
// reduced answer, from the sibling suite about the same cross-service role: one copy of that
// harness for this test binary.
use crate::chime_app_instance_admin_authorization::{
    build_identity_and_messaging_router, call, Reply, IDENTITY_HOST, MESSAGING_HOST,
};
// Percent-encoding for one URI path segment, as an AWS SDK encodes an `@httpLabel`.
use crate::cloudfront_key_value_store_handshake::segment as encode;

/// The `Message` Amazon Chime SDK Messaging answers an authorization refusal with: the same
/// sentence whatever the caller's role and whichever resource was asked for.
const INSUFFICIENT_ACCESS: &str = "You do not have sufficient access to perform this action.";
/// The `Message` a `DisassociateChannelFlow` whose `ChannelFlowArn` is not the one the channel
/// carries is refused with.
const FLOW_NOT_ASSOCIATED: &str =
    "Channel flow provided in the request is not associated with the channel.";
/// A processor Lambda ARN inside the modelled `LambdaFunctionArn` pattern
/// (`smithy_query(query="shape", shape="LambdaFunctionArn")`).
const PROCESSOR_LAMBDA: &str = "arn:aws:lambda:us-east-1:111122223333:function:redact-profanity";

/// The error `Code` the restJson1 error shape carries, or a stand-in naming its absence.
fn code(reply: &Reply) -> &str {
    reply
        .body
        .get("Code")
        .and_then(Value::as_str)
        .unwrap_or("<no Code>")
}

/// The `Message` the restJson1 error shape carries, or a stand-in naming its absence.
fn message(reply: &Reply) -> &str {
    reply
        .body
        .get("Message")
        .and_then(Value::as_str)
        .unwrap_or("<no Message>")
}

/// Create one app instance and return its ARN.
async fn app_instance(router: &MultiServiceRouter, name: &str) -> String {
    let created = call(
        router,
        IDENTITY_HOST,
        None,
        "POST",
        "/app-instances",
        Some(json!({ "Name": name, "ClientRequestToken": format!("instance-{name}") })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {name:?}: CreateAppInstance must answer 201, got {} {:?}",
        created.status, created.body
    );
    created.body["AppInstanceArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: CreateAppInstance returns an AppInstanceArn"))
        .to_string()
}

/// Create one app instance user under `app_instance_arn` and return its ARN.
async fn app_instance_user(
    router: &MultiServiceRouter,
    app_instance_arn: &str,
    user_id: &str,
) -> String {
    let created = call(
        router,
        IDENTITY_HOST,
        None,
        "POST",
        "/app-instance-users",
        Some(json!({
            "AppInstanceArn": app_instance_arn,
            "AppInstanceUserId": user_id,
            "Name": user_id,
            // A `ClientRequestToken` is modelled `[-_a-zA-Z0-9]*` up to 64 characters, so it
            // is built from the user id rather than from an ARN.
            "ClientRequestToken": format!("user-{user_id}"),
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {user_id:?}: CreateAppInstanceUser must answer 201, got {} {:?}",
        created.status, created.body
    );
    created.body["AppInstanceUserArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {user_id:?}: CreateAppInstanceUser returns an AppInstanceUserArn")
        })
        .to_string()
}

/// Promote `identity` to administer `app_instance_arn` through Chime SDK Identity.
async fn promote_administrator(
    router: &MultiServiceRouter,
    app_instance_arn: &str,
    identity: &str,
) {
    let promoted = call(
        router,
        IDENTITY_HOST,
        None,
        "POST",
        &format!("/app-instances/{}/admins", encode(app_instance_arn)),
        Some(json!({ "AppInstanceAdminArn": identity })),
    )
    .await;
    assert_eq!(
        promoted.status, 201,
        "CreateAppInstanceAdmin({identity}) must answer 201, got {} {:?}",
        promoted.status, promoted.body
    );
}

/// Create one channel as `bearer` and return its ARN.
async fn channel(
    router: &MultiServiceRouter,
    bearer: &str,
    app_instance_arn: &str,
    name: &str,
    privacy: &str,
    mode: &str,
) -> String {
    let created = call(
        router,
        MESSAGING_HOST,
        Some(bearer),
        "POST",
        "/channels",
        Some(json!({
            "AppInstanceArn": app_instance_arn,
            "Name": name,
            "Privacy": privacy,
            "Mode": mode,
            "ClientRequestToken": format!("channel-{name}"),
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {name:?}: CreateChannel must answer 201, got {} {:?}",
        created.status, created.body
    );
    created.body["ChannelArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: CreateChannel returns a ChannelArn"))
        .to_string()
}

/// Create one channel flow with a single processor as `bearer` and return its ARN.
async fn channel_flow(
    router: &MultiServiceRouter,
    bearer: &str,
    app_instance_arn: &str,
    name: &str,
) -> String {
    let created = call(
        router,
        MESSAGING_HOST,
        Some(bearer),
        "POST",
        "/channel-flows",
        Some(json!({
            "AppInstanceArn": app_instance_arn,
            "Name": name,
            "ClientRequestToken": format!("flow-{name}"),
            "Processors": [{
                "Name": name,
                "ExecutionOrder": 1,
                "FallbackAction": "CONTINUE",
                "Configuration": { "Lambda": {
                    "ResourceArn": PROCESSOR_LAMBDA,
                    "InvocationType": "ASYNC",
                } },
            }],
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {name:?}: CreateChannelFlow must answer 201, got {} {:?}",
        created.status, created.body
    );
    created.body["ChannelFlowArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: CreateChannelFlow returns a ChannelFlowArn"))
        .to_string()
}

/// `AssociateChannelFlow`, asserted to have been accepted.
async fn associate(router: &MultiServiceRouter, bearer: &str, channel_arn: &str, flow_arn: &str) {
    let associated = call(
        router,
        MESSAGING_HOST,
        Some(bearer),
        "PUT",
        &format!("/channels/{}/channel-flow", encode(channel_arn)),
        Some(json!({ "ChannelFlowArn": flow_arn })),
    )
    .await;
    assert_eq!(
        associated.status, 200,
        "AssociateChannelFlow must answer 200, got {} {:?}",
        associated.status, associated.body
    );
}

/// `DisassociateChannelFlow` as `bearer`.
async fn disassociate(
    router: &MultiServiceRouter,
    bearer: &str,
    channel_arn: &str,
    flow_arn: &str,
) -> Reply {
    call(
        router,
        MESSAGING_HOST,
        Some(bearer),
        "DELETE",
        &format!(
            "/channels/{}/channel-flow/{}",
            encode(channel_arn),
            encode(flow_arn)
        ),
        None,
    )
    .await
}

/// The `ChannelFlowArn` `DescribeChannel` reports for `channel_arn`, read as `bearer`.
async fn described_flow(
    router: &MultiServiceRouter,
    bearer: &str,
    channel_arn: &str,
) -> Option<String> {
    let described = call(
        router,
        MESSAGING_HOST,
        Some(bearer),
        "GET",
        &format!("/channels/{}", encode(channel_arn)),
        None,
    )
    .await;
    assert_eq!(
        described.status, 200,
        "DescribeChannel must answer 200, got {} {:?}",
        described.status, described.body
    );
    described.body["Channel"]["ChannelFlowArn"]
        .as_str()
        .map(str::to_string)
}

/// The `ChannelArn`s `ListChannelsAssociatedWithChannelFlow` reports for `flow_arn`, sorted.
///
/// Read as the identity that administers the app instance, which is the role Amazon Chime
/// SDK Messaging reserves that listing for: the rows below are about the DISASSOCIATION, so
/// nothing here should turn on how a laxer reader is admitted.
async fn channels_carrying(
    router: &MultiServiceRouter,
    bearer: &str,
    flow_arn: &str,
) -> Vec<String> {
    let listed = call(
        router,
        MESSAGING_HOST,
        Some(bearer),
        "GET",
        &format!(
            "/channels?scope=channel-flow-associations&channel-flow-arn={}",
            encode(flow_arn)
        ),
        None,
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "ListChannelsAssociatedWithChannelFlow must answer 200, got {} {:?}",
        listed.status, listed.body
    );
    let mut arns: Vec<String> = listed.body["Channels"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|summary| summary["ChannelArn"].as_str().map(str::to_string))
        .collect();
    arns.sort();
    arns
}

/// RULE: `DisassociateChannelFlow` removes the association only for a caller that moderates
/// the channel or administers the channel's app instance — the role Chime SDK Identity
/// grants — and refuses every other caller with the modelled 403, writing nothing: the
/// channel still carries the flow for `DescribeChannel` and the flow still reports the
/// channel for `ListChannelsAssociatedWithChannelFlow`.
#[tokio::test]
async fn disassociating_a_channel_flow_takes_a_moderator_or_a_promoted_administrator() {
    let router = build_identity_and_messaging_router();
    let instance = app_instance(&router, "flow-roles").await;
    let other_instance = app_instance(&router, "flow-roles-elsewhere").await;

    let creator = app_instance_user(&router, &instance, "creator").await;
    let admin = app_instance_user(&router, &instance, "admin").await;
    let outsider = app_instance_user(&router, &instance, "outsider").await;
    let stranger = app_instance_user(&router, &other_instance, "stranger").await;
    promote_administrator(&router, &instance, &admin).await;

    // (case, the caller, whether the action is theirs)
    let callers: Vec<(&str, &str, bool)> = vec![
        ("the channel's creator, its first moderator", &creator, true),
        (
            "an identity Chime SDK Identity promoted to administer the app instance",
            &admin,
            true,
        ),
        (
            "an identity under the app instance with no role on the channel",
            &outsider,
            false,
        ),
        (
            "an identity under a different app instance",
            &stranger,
            false,
        ),
    ];
    // (case, Privacy, Mode) — the channel the association is written on, spanning both
    // modelled `ChannelPrivacy` values and both `ChannelMode` values.
    let shapes: [(&str, &str, &str); 2] = [
        ("a public unrestricted channel", "PUBLIC", "UNRESTRICTED"),
        ("a private restricted channel", "PRIVATE", "RESTRICTED"),
    ];

    for (caller_index, (caller_case, bearer, allowed)) in callers.into_iter().enumerate() {
        for (shape_index, (shape_case, privacy, mode)) in shapes.into_iter().enumerate() {
            let case = format!("{caller_case}, on {shape_case}");
            let name = format!("c{caller_index}-{shape_index}");
            // Each row gets its own channel and its own flow, so no row depends on what
            // another row left behind.
            let channel_arn =
                channel(&router, &creator, &instance, &name, privacy, mode).await;
            let flow_arn = channel_flow(&router, &creator, &instance, &name).await;
            associate(&router, &creator, &channel_arn, &flow_arn).await;

            let reply = disassociate(&router, bearer, &channel_arn, &flow_arn).await;
            if allowed {
                assert_eq!(
                    reply.status, 204,
                    "case {case:?}: expected HTTP 204 from DisassociateChannelFlow, got {} {:?}",
                    reply.status, reply.body
                );
                let remaining = described_flow(&router, &creator, &channel_arn).await;
                assert_eq!(
                    remaining, None,
                    "case {case:?}: expected the channel to carry no flow after the \
                     disassociation, got {remaining:?}"
                );
                let carrying = channels_carrying(&router, &admin, &flow_arn).await;
                assert_eq!(
                    carrying,
                    Vec::<String>::new(),
                    "case {case:?}: expected the flow to report no channels after the \
                     disassociation, got {carrying:?}"
                );
            } else {
                assert_eq!(
                    (reply.status, code(&reply), message(&reply)),
                    (403, "Forbidden", INSUFFICIENT_ACCESS),
                    "case {case:?}: expected HTTP 403 Forbidden {INSUFFICIENT_ACCESS:?} from \
                     DisassociateChannelFlow, got {} {:?}",
                    reply.status,
                    reply.body
                );
                // The refusal wrote nothing: both readers still report the association.
                let still = described_flow(&router, &creator, &channel_arn).await;
                assert_eq!(
                    still.as_deref(),
                    Some(flow_arn.as_str()),
                    "case {case:?}: expected the refused request to leave the association \
                     untouched, got {still:?}"
                );
                let carrying = channels_carrying(&router, &admin, &flow_arn).await;
                assert_eq!(
                    carrying,
                    vec![channel_arn.clone()],
                    "case {case:?}: expected the flow to still report the channel, got \
                     {carrying:?}"
                );
            }
        }
    }
}

/// RULE: the administrator role is held only once Chime SDK Identity has granted it, and the
/// association it removes is removed ONCE — a second `DisassociateChannelFlow` naming the
/// same channel flow addresses an association the channel no longer carries, which is the
/// modelled `BadRequestException`.
#[tokio::test]
async fn the_administrator_gains_the_disassociation_and_the_second_call_is_refused() {
    let router = build_identity_and_messaging_router();
    let instance = app_instance(&router, "flow-promotion").await;
    let creator = app_instance_user(&router, &instance, "creator").await;
    let admin = app_instance_user(&router, &instance, "admin").await;

    let channel_arn = channel(
        &router,
        &creator,
        &instance,
        "promotion",
        "PUBLIC",
        "UNRESTRICTED",
    )
    .await;
    let flow_arn = channel_flow(&router, &creator, &instance, "promotion").await;
    let other_flow = channel_flow(&router, &creator, &instance, "promotion-other").await;
    associate(&router, &creator, &channel_arn, &flow_arn).await;

    // Before the promotion the identity holds no role on this channel at all, so the action
    // is refused and the association stays.
    let early = disassociate(&router, &admin, &channel_arn, &flow_arn).await;
    assert_eq!(
        (early.status, code(&early), message(&early)),
        (403, "Forbidden", INSUFFICIENT_ACCESS),
        "case {:?}: expected HTTP 403 Forbidden {INSUFFICIENT_ACCESS:?} before the promotion, \
         got {} {:?}",
        "before the promotion",
        early.status,
        early.body
    );
    assert_eq!(
        described_flow(&router, &creator, &channel_arn).await.as_deref(),
        Some(flow_arn.as_str()),
        "case {:?}: the refused request must write nothing",
        "before the promotion"
    );

    promote_administrator(&router, &instance, &admin).await;

    // (case, the channel flow the request names, expected status, Code, Message)
    //
    // The rows span the association the request addresses: another flow this app instance
    // holds is not this channel's, the one the channel carries is removed exactly once, and
    // the request that names it again addresses an association that is no longer there.
    let rows: Vec<(&str, &str, u16, &str, &str)> = vec![
        (
            "a flow the channel never carried",
            other_flow.as_str(),
            400,
            "BadRequest",
            FLOW_NOT_ASSOCIATED,
        ),
        (
            "the flow the channel carries",
            flow_arn.as_str(),
            204,
            "<no Code>",
            "<no Message>",
        ),
        (
            "the same flow a second time",
            flow_arn.as_str(),
            400,
            "BadRequest",
            FLOW_NOT_ASSOCIATED,
        ),
    ];

    for (case, named_flow, status, expected_code, expected_message) in rows {
        let reply = disassociate(&router, &admin, &channel_arn, named_flow).await;
        assert_eq!(
            (reply.status, code(&reply), message(&reply)),
            (status, expected_code, expected_message),
            "case {case:?}: expected HTTP {status} {expected_code} {expected_message:?} from \
             DisassociateChannelFlow as the promoted administrator, got {} {:?}",
            reply.status,
            reply.body
        );
    }

    // One removal happened, and the flow the first row named was never this channel's: both
    // readers agree the channel now carries nothing.
    assert_eq!(
        described_flow(&router, &creator, &channel_arn).await,
        None,
        "case {:?}: expected the channel to carry no flow at the end",
        "after the removal"
    );
    for (label, flow) in [("the removed flow", &flow_arn), ("the other flow", &other_flow)] {
        let carrying = channels_carrying(&router, &admin, flow).await;
        assert_eq!(
            carrying,
            Vec::<String>::new(),
            "case {label:?}: expected no channel to carry it, got {carrying:?}"
        );
    }
}
