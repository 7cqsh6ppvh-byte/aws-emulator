// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ADMISSION of the ARN-typed members of a request: whether each
//! value can name the KIND of resource the member it arrived in addresses.
//!
//! RULE under test: every member of this service typed `ChimeArn` satisfies one modelled
//! pattern that says only "this is an ARN"
//! (`smithy_query(query="shape",shape="ChimeArn")`), so before any resource is resolved and
//! before any permission decision, a handler refuses a value that cannot name the kind its
//! member documents:
//!
//! * a member documented as a CHANNEL's ARN — HTTP 400 `BadRequestException`, `Code`
//!   `BadRequest`, "An invalid Channel ARN was supplied for the input parameter.", the
//!   refusal naming the kind the member needs, whatever the value reads as;
//! * every other ARN-typed input member — the same class, worded by what the VALUE names:
//!   inside this service's app-instance scope the refusal names a kind, "An invalid app
//!   instance user ARN was supplied for the input parameter." for a member that needs an
//!   identity (`MemberArn`, `ChannelModeratorArn`, a `SearchChannels` field value), the
//!   Channel sentence for a value that names a channel and for a `ChannelFlowArn`, which
//!   the API words no sentence of its own for; a value OUTSIDE that scope — not an ARN,
//!   another vendor's, or one of this family hanging off no app instance — names none of the
//!   kinds the request could have meant and takes the generic "An invalid ARN was supplied
//!   for the input parameter.";
//! * the `x-amz-chime-bearer` header, which names the `AppInstanceUser` or
//!   `AppInstanceBot` the call is made as — HTTP 401 `UnauthorizedClientException`, `Code`
//!   `Unauthorized`, "An invalid app instance user ARN was supplied for the
//!   x-amz-chime-bearer HTTP header.", because a bearer the service cannot resolve leaves
//!   the request with no usable caller rather than with a denied one. An absent header is
//!   the same refusal wherever the model leaves the member optional.
//!
//! A value that DOES name the right kind is then resolved against state as before: a
//! channel this service holds none of stays the modelled 403, and a `ChannelFlowArn` that
//! names a channel flow this service holds none of is the modelled 404 on the one
//! operation here that declares `NotFoundException`.
//!
//! Every case drives real HTTP through the production router — restJson1 both ways — and
//! each table spans what the rule generalises over: the operation, the HTTP method, where
//! the member is bound (`@httpLabel`, `@httpQuery`, `@httpHeader`, the body, a list element)
//! and the resource kind the wrong ARN names (an app instance, an identity, a channel, a
//! channel flow, another vendor's).

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_chimesdkmessaging_chimemessagingservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

// ONE percent-encoder and ONE query builder per test binary: both live in
// `channel_messaging.rs`, which this suite shares rather than copying.
use crate::channel_messaging::{encode, query};

/// The `AppInstanceArn` every resource below is created under.
const APP_INSTANCE: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai1";
/// The identity every seeding call is made as: the channels' creator and moderator.
const CREATOR: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai1/user/alice";
/// A second identity, so a member-typed argument can name someone other than the caller.
const MEMBER: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai1/user/bob";
/// An `AppInstanceBot` identity: the model documents the bearer as the ARN of an
/// `AppInstanceUser` OR an `AppInstanceBot`, so both kinds are admitted.
const BOT: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai1/bot/scribe";
/// The Lambda a channel flow's processor names.
const PROCESSOR_LAMBDA: &str = "arn:aws:lambda:us-east-1:111122223333:function:redact";

/// The `Message` a member documented as a CHANNEL's ARN is refused with when its value
/// names no channel. Fixed text: no value from the request appears in it.
const INVALID_CHANNEL_ARN: &str = "An invalid Channel ARN was supplied for the input parameter.";
/// The `Message` every other ARN-typed member is refused with when its value cannot name
/// the kind that member addresses and names no kind this API words a refusal for.
const INVALID_ARN: &str = "An invalid ARN was supplied for the input parameter.";
/// The `Message` a value whose resource path names an app instance USER is refused with
/// where the member it arrived in addresses another kind — the input-parameter sentence,
/// which is not the `x-amz-chime-bearer` one.
const INVALID_APP_INSTANCE_USER_ARN: &str =
    "An invalid app instance user ARN was supplied for the input parameter.";
/// The `Message` an `x-amz-chime-bearer` that names no app instance identity is refused
/// with. The header's NAME is part of the fixed text.
const INVALID_BEARER: &str =
    "An invalid app instance user ARN was supplied for the x-amz-chime-bearer HTTP header.";
/// The `Message` a `ChannelFlowArn` that names a channel flow this service holds none of is
/// refused with, where the operation models `NotFoundException`.
const CHANNEL_FLOW_NOT_FOUND: &str = "The specified channel flow was not found.";

/// One response, reduced to what the wire contract pins: the status, the `x-amzn-errortype`
/// a restJson1 client resolves the error shape from, and the JSON body.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_type: String,
    body: Value,
}

impl Reply {
    /// The modelled error `Code` the body carries.
    fn code(&self) -> &str {
        self.body
            .get("Code")
            .and_then(Value::as_str)
            .unwrap_or("<no Code>")
    }

    /// The `Message` the refusal carries.
    fn message(&self) -> &str {
        self.body
            .get("Message")
            .and_then(Value::as_str)
            .unwrap_or("<no Message>")
    }

    /// The error SHAPE `x-amzn-errortype` names, without any trailing shape-id suffix.
    fn error_shape(&self) -> &str {
        self.error_type
            .split(['#', ':'])
            .next_back()
            .unwrap_or_default()
    }
}

/// The emulator under test: this one service mounted in the production router.
///
/// The bearer is an `Option` because two operations here model `ChimeBearer` as optional,
/// so a request that carries NO header has to be driveable; the sibling suites' harnesses
/// always send one.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        // ONE shared engine, exactly as `router/src/lib.rs` builds it, so every request in
        // a case observes the same store.
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router
            .set_request_authentication(false)
            .register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(
        &self,
        bearer: Option<&str>,
        method: &str,
        uri: &str,
        body: Option<&Value>,
    ) -> Reply {
        let bytes = match body {
            Some(value) => Bytes::from(serde_json::to_vec(value).expect("serialize the request")),
            None => Bytes::new(),
        };
        let mut request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "messaging-chime.us-east-1.amazonaws.com")
            // The SigV4 credential scope is what routes a request to its service.
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/us-east-1/chime/aws4_request, \
                 SignedHeaders=host, Signature=0000",
            )
            .header("content-type", "application/json");
        if let Some(bearer) = bearer {
            request = request.header("x-amz-chime-bearer", bearer);
        }
        let response = self
            .router
            .dispatch(request.body(bytes).expect("build the request"))
            .await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let body = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_type,
            body,
        }
    }

    /// Create a channel as [`CREATOR`] and answer its ARN.
    async fn channel(&self, name: &str, token: &str) -> String {
        let reply = self
            .call(
                Some(CREATOR),
                "POST",
                "/channels",
                Some(&json!({
                    "AppInstanceArn": APP_INSTANCE,
                    "Name": name,
                    "ClientRequestToken": token,
                })),
            )
            .await;
        assert_eq!(
            reply.status, 201,
            "seeding {name:?}: CreateChannel must answer 201, got {} {:?}",
            reply.status, reply.body
        );
        reply.body["ChannelArn"]
            .as_str()
            .unwrap_or_else(|| panic!("seeding {name:?}: expected a ChannelArn, got {:?}", reply.body))
            .to_string()
    }

    /// Create a channel flow as [`CREATOR`] and answer its ARN.
    async fn channel_flow(&self, name: &str, token: &str) -> String {
        let reply = self
            .call(
                Some(CREATOR),
                "POST",
                "/channel-flows",
                Some(&json!({
                    "AppInstanceArn": APP_INSTANCE,
                    "Name": name,
                    "ClientRequestToken": token,
                    "Processors": [{
                        "Name": name,
                        "ExecutionOrder": 1,
                        "FallbackAction": "ABORT",
                        "Configuration": {
                            "Lambda": { "ResourceArn": PROCESSOR_LAMBDA, "InvocationType": "ASYNC" }
                        }
                    }],
                })),
            )
            .await;
        assert_eq!(
            reply.status, 201,
            "seeding {name:?}: CreateChannelFlow must answer 201, got {} {:?}",
            reply.status, reply.body
        );
        reply.body["ChannelFlowArn"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("seeding {name:?}: expected a ChannelFlowArn, got {:?}", reply.body)
            })
            .to_string()
    }

    /// Send a message to `channel` as [`CREATOR`] and answer its `MessageId`.
    async fn message(&self, channel: &str, token: &str) -> String {
        let reply = self
            .call(
                Some(CREATOR),
                "POST",
                &format!("/channels/{}/messages", encode(channel)),
                Some(&json!({
                    "Content": "hello",
                    "Type": "STANDARD",
                    "Persistence": "PERSISTENT",
                    "ClientRequestToken": token,
                })),
            )
            .await;
        assert_eq!(
            reply.status, 201,
            "seeding a message: SendChannelMessage must answer 201, got {} {:?}",
            reply.status, reply.body
        );
        reply.body["MessageId"]
            .as_str()
            .unwrap_or_else(|| panic!("seeding a message: expected a MessageId, got {:?}", reply.body))
            .to_string()
    }
}

/// One request, and the refusal the admission rule owes it.
struct Case {
    label: String,
    bearer: Option<String>,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    status: u16,
    code: &'static str,
    error_shape: &'static str,
    message: &'static str,
}

/// The ARNs that satisfy `ChimeArn`'s pattern but name no CHANNEL, each labelled by the
/// kind it does name. Every one of them is refused with the sentence for the kind the member
/// needs — a channel's — because each carries the fields an ARN is written with. Written
/// from the family's ARN layout: an app instance is
/// `arn:<partition>:chime:<region>:<account>:app-instance/<id>`, its identities hang off it
/// as `/user/<id>` and `/bot/<id>`, and this service's own resources as `/channel/<id>` and
/// `/channel-flow/<id>`.
fn not_a_channel() -> Vec<(&'static str, String)> {
    vec![
        ("the app instance's own ARN", APP_INSTANCE.to_string()),
        ("an identity of the app instance", CREATOR.to_string()),
        (
            "a channel flow of the app instance",
            format!("{APP_INSTANCE}/channel-flow/f1"),
        ),
        (
            "another vendor's ARN of the same shape",
            format!("{APP_INSTANCE}/channel/c1").replace(":chime:", ":s3:"),
        ),
        (
            "a channel ARN with an empty id",
            format!("{APP_INSTANCE}/channel/"),
        ),
        (
            "a deeper path under a channel",
            format!("{APP_INSTANCE}/channel/c1/messages/m1"),
        ),
    ]
}

/// The ARNs that satisfy the pattern but name no app instance IDENTITY, each with the
/// sentence its refusal owes: inside this service's app-instance scope the refusal names a
/// kind — the identity the member needs, or the CHANNEL the value names — while a value
/// outside that scope names none of them and takes the generic sentence.
fn not_an_identity() -> Vec<(&'static str, String, &'static str)> {
    vec![
        (
            "the app instance's own ARN",
            APP_INSTANCE.to_string(),
            INVALID_APP_INSTANCE_USER_ARN,
        ),
        (
            "a channel of the app instance",
            format!("{APP_INSTANCE}/channel/c1"),
            INVALID_CHANNEL_ARN,
        ),
        (
            "another vendor's ARN of the same shape",
            CREATOR.replace(":chime:", ":iam:"),
            INVALID_ARN,
        ),
        (
            "another resource of this family, outside the app-instance scope",
            "arn:aws:chime:us-east-1:111122223333:vc/vc1".to_string(),
            INVALID_ARN,
        ),
    ]
}

#[tokio::test]
async fn an_arn_that_cannot_name_its_members_resource_kind_is_refused_as_a_bad_request() {
    let emulator = Emulator::new();
    let channel = emulator.channel("live", "live-token").await;
    let flow = emulator.channel_flow("flow", "flow-token").await;
    let message_id = emulator.message(&channel, "message-token").await;

    let mut cases: Vec<Case> = Vec::new();

    // ---- a `ChannelArn` member, on every binding and method it is bound by ----
    for (kind, arn) in not_a_channel() {
        // (operation, method, uri, body)
        let requests: Vec<(&str, &'static str, String, Option<Value>)> = vec![
            (
                "DescribeChannel",
                "GET",
                format!("/channels/{}", encode(&arn)),
                None,
            ),
            (
                "ListChannelBans",
                "GET",
                format!("/channels/{}/bans", encode(&arn)),
                None,
            ),
            (
                "ListChannelModerators",
                "GET",
                format!("/channels/{}/moderators", encode(&arn)),
                None,
            ),
            (
                "ListChannelMemberships",
                "GET",
                format!("/channels/{}/memberships", encode(&arn)),
                None,
            ),
            (
                "GetChannelMessage",
                "GET",
                format!("/channels/{}/messages/{}", encode(&arn), encode(&message_id)),
                None,
            ),
            (
                "GetChannelMessageStatus",
                "GET",
                format!(
                    "/channels/{}/messages/{}?scope=message-status",
                    encode(&arn),
                    encode(&message_id)
                ),
                None,
            ),
            (
                "SendChannelMessage",
                "POST",
                format!("/channels/{}/messages", encode(&arn)),
                Some(json!({
                    "Content": "hi",
                    "Type": "STANDARD",
                    "Persistence": "PERSISTENT",
                    "ClientRequestToken": format!("send-{}", cases.len()),
                })),
            ),
            (
                "CreateChannelMembership",
                "POST",
                format!("/channels/{}/memberships", encode(&arn)),
                Some(json!({ "MemberArn": MEMBER, "Type": "DEFAULT" })),
            ),
            (
                "CreateChannelBan",
                "POST",
                format!("/channels/{}/bans", encode(&arn)),
                Some(json!({ "MemberArn": MEMBER })),
            ),
            (
                "CreateChannelModerator",
                "POST",
                format!("/channels/{}/moderators", encode(&arn)),
                Some(json!({ "ChannelModeratorArn": MEMBER })),
            ),
            (
                "UpdateChannel",
                "PUT",
                format!("/channels/{}", encode(&arn)),
                Some(json!({ "Name": "renamed", "Mode": "RESTRICTED" })),
            ),
            (
                "PutChannelExpirationSettings",
                "PUT",
                format!("/channels/{}/expiration-settings", encode(&arn)),
                Some(json!({
                    "ExpirationSettings": {
                        "ExpirationDays": 7,
                        "ExpirationCriterion": "CREATED_TIMESTAMP",
                    }
                })),
            ),
            (
                "AssociateChannelFlow",
                "PUT",
                format!("/channels/{}/channel-flow", encode(&arn)),
                Some(json!({ "ChannelFlowArn": flow })),
            ),
            (
                "DeleteChannel",
                "DELETE",
                format!("/channels/{}", encode(&arn)),
                None,
            ),
            (
                "DeleteChannelMembership",
                "DELETE",
                format!(
                    "/channels/{}/memberships/{}",
                    encode(&arn),
                    encode(MEMBER)
                ),
                None,
            ),
            (
                "DeleteChannelMessage",
                "DELETE",
                format!("/channels/{}/messages/{}", encode(&arn), encode(&message_id)),
                None,
            ),
        ];
        for (operation, method, uri, body) in requests {
            cases.push(Case {
                label: format!("{operation}, ChannelArn is {kind}"),
                bearer: Some(CREATOR.to_string()),
                method,
                uri,
                body,
                status: 400,
                code: "BadRequest",
                error_shape: "BadRequestException",
                message: INVALID_CHANNEL_ARN,
            });
        }
    }

    // ---- a `ChannelFlowArn` member, on every operation that takes one: an `@httpLabel`, an
    // ---- `@httpQuery` and a body member. A value inside this service's APP-INSTANCE SCOPE
    // ---- is refused with the kind those requests address — a channel, the kind the API
    // ---- words a sentence for — while one outside that scope names none of the kinds the
    // ---- request could have meant and takes the generic sentence.
    for (kind, arn, message) in [
        (
            "the app instance's own ARN",
            APP_INSTANCE.to_string(),
            INVALID_CHANNEL_ARN,
        ),
        (
            "an identity of the app instance",
            CREATOR.to_string(),
            INVALID_CHANNEL_ARN,
        ),
        (
            "a channel of the app instance",
            channel.clone(),
            INVALID_CHANNEL_ARN,
        ),
        (
            "another vendor's ARN of the same shape",
            flow.replace(":chime:", ":sns:"),
            INVALID_ARN,
        ),
        (
            "another resource of this family, outside the app-instance scope",
            "arn:aws:chime:us-east-1:111122223333:meeting/m1".to_string(),
            INVALID_ARN,
        ),
    ] {
        let requests: Vec<(&str, &'static str, String, Option<Value>)> = vec![
            (
                "DescribeChannelFlow",
                "GET",
                format!("/channel-flows/{}", encode(&arn)),
                None,
            ),
            (
                "UpdateChannelFlow",
                "PUT",
                format!("/channel-flows/{}", encode(&arn)),
                Some(json!({
                    "Name": "renamed",
                    "Processors": [{
                        "Name": "p",
                        "ExecutionOrder": 1,
                        "FallbackAction": "ABORT",
                        "Configuration": {
                            "Lambda": {
                                "ResourceArn": PROCESSOR_LAMBDA,
                                "InvocationType": "ASYNC",
                            }
                        }
                    }],
                })),
            ),
            (
                "DeleteChannelFlow",
                "DELETE",
                format!("/channel-flows/{}", encode(&arn)),
                None,
            ),
            (
                "ListChannelsAssociatedWithChannelFlow",
                "GET",
                format!(
                    "/channels{}",
                    query(&[
                        ("scope", "channel-flow-associations".to_string()),
                        ("channel-flow-arn", arn.clone()),
                    ])
                ),
                None,
            ),
        ];
        for (operation, method, uri, body) in requests {
            cases.push(Case {
                label: format!("{operation}, ChannelFlowArn is {kind}"),
                bearer: Some(CREATOR.to_string()),
                method,
                uri,
                body,
                status: 400,
                code: "BadRequest",
                error_shape: "BadRequestException",
                message,
            });
        }

        // The two operations that address the association as a sub-resource of the channel
        // read their `ChannelFlowArn` the same way as the three above.
        let association: Vec<(&str, &'static str, String, Option<Value>)> = vec![
            (
                "AssociateChannelFlow",
                "PUT",
                format!("/channels/{}/channel-flow", encode(&channel)),
                Some(json!({ "ChannelFlowArn": arn })),
            ),
            (
                "DisassociateChannelFlow",
                "DELETE",
                format!(
                    "/channels/{}/channel-flow/{}",
                    encode(&channel),
                    encode(&arn)
                ),
                None,
            ),
        ];
        for (operation, method, uri, body) in association {
            cases.push(Case {
                label: format!("{operation}, ChannelFlowArn is {kind}"),
                bearer: Some(CREATOR.to_string()),
                method,
                uri,
                body,
                status: 400,
                code: "BadRequest",
                error_shape: "BadRequestException",
                message,
            });
        }
    }

    // ---- a member that names an app instance IDENTITY: a body member, an `@httpLabel`,
    // ---- a list element in a body, and a nested list element inside a structure ----
    for (kind, arn, message) in not_an_identity() {
        let requests: Vec<(&str, &'static str, String, Option<Value>)> = vec![
            (
                "CreateChannelMembership",
                "POST",
                format!("/channels/{}/memberships", encode(&channel)),
                Some(json!({ "MemberArn": arn, "Type": "DEFAULT" })),
            ),
            (
                "CreateChannelBan",
                "POST",
                format!("/channels/{}/bans", encode(&channel)),
                Some(json!({ "MemberArn": arn })),
            ),
            (
                "CreateChannelModerator",
                "POST",
                format!("/channels/{}/moderators", encode(&channel)),
                Some(json!({ "ChannelModeratorArn": arn })),
            ),
            (
                "DescribeChannelMembership",
                "GET",
                format!(
                    "/channels/{}/memberships/{}",
                    encode(&channel),
                    encode(&arn)
                ),
                None,
            ),
            (
                "GetChannelMembershipPreferences",
                "GET",
                format!(
                    "/channels/{}/memberships/{}/preferences",
                    encode(&channel),
                    encode(&arn)
                ),
                None,
            ),
            (
                "CreateChannel",
                "POST",
                "/channels".to_string(),
                Some(json!({
                    "AppInstanceArn": APP_INSTANCE,
                    "Name": "seeded",
                    "ClientRequestToken": format!("create-{}", cases.len()),
                    "MemberArns": [arn],
                })),
            ),
            (
                "SearchChannels",
                "POST",
                "/channels?operation=search".to_string(),
                Some(json!({
                    "Fields": [{ "Key": "MEMBERS", "Values": [arn], "Operator": "INCLUDES" }]
                })),
            ),
        ];
        for (operation, method, uri, body) in requests {
            cases.push(Case {
                label: format!("{operation}, the identity member is {kind}"),
                bearer: Some(CREATOR.to_string()),
                method,
                uri,
                body,
                status: 400,
                code: "BadRequest",
                error_shape: "BadRequestException",
                message,
            });
        }
    }

    // ---- a value that is no ARN AT ALL. Only `SearchChannels` can carry one: its
    // ---- `SearchFieldValue` is modelled with the pattern `[\s\S]*`
    // ---- (`smithy_query(query="shape",shape="SearchFieldValues")`), so the request
    // ---- boundary admits any text, while every other member here is a `ChimeArn` the
    // ---- boundary refuses before the handler. A value that cannot be read as an ARN takes
    // ---- the generic sentence, which states exactly that.
    for (kind, value, message) in [
        ("text that is no ARN", "alice".to_string(), INVALID_ARN),
        (
            "an ARN missing its trailing fields",
            "arn:aws:chime".to_string(),
            INVALID_ARN,
        ),
        (
            // This one carries the six fields an ARN is written with, but its resource
            // field is empty, so it names nothing in the app-instance scope either.
            "an ARN with an empty resource",
            "arn:aws:chime:us-east-1:111122223333:".to_string(),
            INVALID_ARN,
        ),
    ] {
        cases.push(Case {
            label: format!("SearchChannels, the field value is {kind}"),
            bearer: Some(CREATOR.to_string()),
            method: "POST",
            uri: "/channels?operation=search".to_string(),
            body: Some(json!({
                "Fields": [{ "Key": "MEMBERS", "Values": [value], "Operator": "INCLUDES" }]
            })),
            status: 400,
            code: "BadRequest",
            error_shape: "BadRequestException",
            message,
        });
    }

    run(&emulator, &cases).await;

    // Nothing above was written: the live channel still holds only its creator, carries no
    // channel flow, and the channel flow is still there to read.
    let members = emulator
        .call(
            Some(CREATOR),
            "GET",
            &format!("/channels/{}/memberships", encode(&channel)),
            None,
        )
        .await;
    let listed: Vec<&str> = members.body["ChannelMemberships"]
        .as_array()
        .unwrap_or_else(|| panic!("expected a membership list, got {:?}", members.body))
        .iter()
        .filter_map(|entry| entry["Member"]["Arn"].as_str())
        .collect();
    assert_eq!(
        listed,
        vec![CREATOR],
        "case {:?}: expected the creator alone, got {listed:?}",
        "after every refused request"
    );
    let described = emulator
        .call(
            Some(CREATOR),
            "GET",
            &format!("/channels/{}", encode(&channel)),
            None,
        )
        .await;
    assert!(
        described.body["Channel"]["ChannelFlowArn"].is_null(),
        "case {:?}: expected no association, got {:?}",
        "after every refused request",
        described.body["Channel"]["ChannelFlowArn"]
    );
    let flow_read = emulator
        .call(
            Some(CREATOR),
            "GET",
            &format!("/channel-flows/{}", encode(&flow)),
            None,
        )
        .await;
    assert_eq!(
        flow_read.status, 200,
        "case {:?}: the channel flow must still read back, got {} {:?}",
        "after every refused request", flow_read.status, flow_read.body
    );
}

#[tokio::test]
async fn a_bearer_that_names_no_app_instance_identity_is_refused_as_an_unauthorized_client() {
    let emulator = Emulator::new();
    let channel = emulator.channel("live", "live-token").await;
    let flow = emulator.channel_flow("flow", "flow-token").await;
    let message_id = emulator.message(&channel, "message-token").await;

    // The bearers that cannot be resolved to an app instance identity, spanning the kinds
    // an ARN can name, plus — for the operations whose model leaves `ChimeBearer` optional
    // — no header at all.
    let unusable: Vec<(&str, Option<String>)> = vec![
        ("the app instance's own ARN", Some(APP_INSTANCE.to_string())),
        ("a channel of the app instance", Some(channel.clone())),
        ("a channel flow of the app instance", Some(flow.clone())),
        (
            "another vendor's ARN of the same shape",
            Some(CREATOR.replace(":chime:", ":sqs:")),
        ),
        (
            "a deeper path under an identity",
            Some(format!("{CREATOR}/session/s1")),
        ),
    ];

    // (operation, method, uri, body, the member is optional in the model)
    let requests: Vec<(&str, &'static str, String, Option<Value>, bool)> = vec![
        (
            "DescribeChannel",
            "GET",
            format!("/channels/{}", encode(&channel)),
            None,
            false,
        ),
        (
            "GetChannelMessage",
            "GET",
            format!(
                "/channels/{}/messages/{}",
                encode(&channel),
                encode(&message_id)
            ),
            None,
            false,
        ),
        (
            "ListChannelBans",
            "GET",
            format!("/channels/{}/bans", encode(&channel)),
            None,
            false,
        ),
        (
            "ListChannelModerators",
            "GET",
            format!("/channels/{}/moderators", encode(&channel)),
            None,
            false,
        ),
        (
            "ListChannels",
            "GET",
            format!(
                "/channels{}",
                query(&[("app-instance-arn", APP_INSTANCE.to_string())])
            ),
            None,
            false,
        ),
        (
            "SendChannelMessage",
            "POST",
            format!("/channels/{}/messages", encode(&channel)),
            Some(json!({
                "Content": "hi",
                "Type": "STANDARD",
                "Persistence": "PERSISTENT",
                "ClientRequestToken": "bearer-case",
            })),
            false,
        ),
        (
            "CreateChannel",
            "POST",
            "/channels".to_string(),
            Some(json!({
                "AppInstanceArn": APP_INSTANCE,
                "Name": "unauthorized",
                "ClientRequestToken": "bearer-create",
            })),
            false,
        ),
        (
            "AssociateChannelFlow",
            "PUT",
            format!("/channels/{}/channel-flow", encode(&channel)),
            Some(json!({ "ChannelFlowArn": flow })),
            false,
        ),
        (
            "DeleteChannel",
            "DELETE",
            format!("/channels/{}", encode(&channel)),
            None,
            false,
        ),
        (
            "SearchChannels",
            "POST",
            "/channels?operation=search".to_string(),
            Some(json!({
                "Fields": [{ "Key": "MEMBERS", "Values": [CREATOR], "Operator": "INCLUDES" }]
            })),
            true,
        ),
        (
            "PutChannelExpirationSettings",
            "PUT",
            format!("/channels/{}/expiration-settings", encode(&channel)),
            Some(json!({
                "ExpirationSettings": {
                    "ExpirationDays": 7,
                    "ExpirationCriterion": "CREATED_TIMESTAMP",
                }
            })),
            true,
        ),
    ];

    let mut cases: Vec<Case> = Vec::new();
    for (operation, method, uri, body, optional_member) in &requests {
        let mut bearers: Vec<(&str, Option<String>)> = unusable.clone();
        if *optional_member {
            // The model does not mark the member required on these two, so a request
            // carrying no header reaches the handler and is the same identity refusal.
            bearers.push(("no x-amz-chime-bearer header at all", None));
        }
        for (kind, bearer) in bearers {
            cases.push(Case {
                label: format!("{operation}, the bearer is {kind}"),
                bearer,
                method,
                uri: uri.clone(),
                body: body.clone(),
                status: 401,
                code: "Unauthorized",
                error_shape: "UnauthorizedClientException",
                message: INVALID_BEARER,
            });
        }
    }

    run(&emulator, &cases).await;

    // The same reads ARE served for a bearer that names an app instance identity — both
    // kinds the model admits, an `AppInstanceUser` and an `AppInstanceBot` — so the
    // refusals above are about the bearer and not about the operation. A bot is not a
    // member of this PUBLIC channel, which a read of a public channel does not require.
    for (kind, bearer) in [("an AppInstanceUser", CREATOR), ("an AppInstanceBot", BOT)] {
        let reply = emulator
            .call(
                Some(bearer),
                "GET",
                &format!("/channels/{}", encode(&channel)),
                None,
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {:?}: DescribeChannel must answer 200 for {kind}, got {} {:?}",
            format!("a resolvable bearer: {kind}"),
            reply.status,
            reply.body
        );
    }
    // And the optional-member operation is served without the header being the problem.
    let searched = emulator
        .call(
            Some(CREATOR),
            "POST",
            "/channels?operation=search",
            Some(&json!({
                "Fields": [{ "Key": "MEMBERS", "Values": [CREATOR], "Operator": "INCLUDES" }]
            })),
        )
        .await;
    assert_eq!(
        searched.status, 200,
        "case {:?}: SearchChannels must answer 200 for a resolvable bearer, got {} {:?}",
        "a resolvable bearer: SearchChannels", searched.status, searched.body
    );
    let found: Vec<&str> = searched.body["Channels"]
        .as_array()
        .unwrap_or_else(|| panic!("expected a Channels list, got {:?}", searched.body))
        .iter()
        .filter_map(|entry| entry["ChannelArn"].as_str())
        .collect();
    assert_eq!(
        found,
        vec![channel.as_str()],
        "case {:?}: expected the creator's channel, got {found:?}",
        "a resolvable bearer: SearchChannels"
    );
}

#[tokio::test]
async fn a_channel_flow_arn_naming_no_stored_flow_is_not_found_where_the_model_declares_it() {
    let emulator = Emulator::new();
    let channel = emulator.channel("live", "live-token").await;
    let flow = emulator.channel_flow("flow", "flow-token").await;

    // A well-formed channel-flow ARN — the right KIND — that this service holds no flow
    // for: an absent dependency, which `AssociateChannelFlow` models `NotFoundException`
    // for. The rows span the reasons it is absent.
    let deleted = emulator.channel_flow("doomed", "doomed-token").await;
    let removed = emulator
        .call(
            Some(CREATOR),
            "DELETE",
            &format!("/channel-flows/{}", encode(&deleted)),
            None,
        )
        .await;
    assert_eq!(
        removed.status, 204,
        "seeding the deleted flow: DeleteChannelFlow must answer 204, got {} {:?}",
        removed.status, removed.body
    );

    let absent: Vec<(&str, String)> = vec![
        (
            "a flow id nothing created",
            format!("{APP_INSTANCE}/channel-flow/never-created"),
        ),
        ("a flow that was deleted", deleted.clone()),
        (
            "a flow under another app instance",
            flow.replace("app-instance/ai1", "app-instance/ai2"),
        ),
        (
            "the flow's id under another account",
            flow.replace("111122223333", "444455556666"),
        ),
    ];

    for (case, channel_flow_arn) in absent {
        let reply = emulator
            .call(
                Some(CREATOR),
                "PUT",
                &format!("/channels/{}/channel-flow", encode(&channel)),
                Some(&json!({ "ChannelFlowArn": channel_flow_arn })),
            )
            .await;
        assert_eq!(
            (reply.status, reply.code(), reply.message()),
            (404, "NotFound", CHANNEL_FLOW_NOT_FOUND),
            "case {case:?} ({channel_flow_arn}): expected HTTP 404 NotFound \
             {CHANNEL_FLOW_NOT_FOUND:?}, got {} {:?}",
            reply.status,
            reply.body
        );
        assert_eq!(
            reply.error_shape(),
            "NotFoundException",
            "case {case:?}: expected x-amzn-errortype to name NotFoundException, got {:?}",
            reply.error_type
        );
    }

    // The flow this service DOES hold is associated, and the association reads back
    // through `DescribeChannel` — so the refusals above are about the ARN, not the path.
    let associated = emulator
        .call(
            Some(CREATOR),
            "PUT",
            &format!("/channels/{}/channel-flow", encode(&channel)),
            Some(&json!({ "ChannelFlowArn": flow })),
        )
        .await;
    assert_eq!(
        associated.status, 200,
        "case {:?}: AssociateChannelFlow must answer 200, got {} {:?}",
        "the stored flow", associated.status, associated.body
    );
    let described = emulator
        .call(
            Some(CREATOR),
            "GET",
            &format!("/channels/{}", encode(&channel)),
            None,
        )
        .await;
    assert_eq!(
        described.body["Channel"]["ChannelFlowArn"].as_str(),
        Some(flow.as_str()),
        "case {:?}: expected the association to read back, got {:?}",
        "the stored flow",
        described.body["Channel"]["ChannelFlowArn"]
    );
}

/// Drive every case and assert the status, `Code`, `x-amzn-errortype` shape and `Message`
/// the admission rule owes it.
async fn run(emulator: &Emulator, cases: &[Case]) {
    for case in cases {
        let reply = emulator
            .call(
                case.bearer.as_deref(),
                case.method,
                &case.uri,
                case.body.as_ref(),
            )
            .await;
        assert_eq!(
            (
                reply.status,
                reply.code(),
                reply.error_shape(),
                reply.message()
            ),
            (case.status, case.code, case.error_shape, case.message),
            "case {:?}: expected HTTP {} {} {} {:?}, got {} {:?} ({:?})",
            case.label,
            case.status,
            case.code,
            case.error_shape,
            case.message,
            reply.status,
            reply.body,
            reply.error_type
        );
    }
}
