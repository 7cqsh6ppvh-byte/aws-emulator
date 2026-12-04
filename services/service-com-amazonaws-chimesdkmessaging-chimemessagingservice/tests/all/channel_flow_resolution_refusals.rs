// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the refusal an operation addressed by a `ChannelFlowArn` owes when
//! this service holds NO channel flow for it.
//!
//! RULE under test: resolving a channel-flow ARN is an ACCESS decision about a resource, so
//! a well-formed channel-flow ARN this service holds no flow for — never created, held
//! under another app instance, account or region, or removed by `DeleteChannelFlow` — is
//! answered with the modelled `ForbiddenException` (HTTP 403, `Code` `Forbidden`,
//! `x-amzn-errortype` `ForbiddenException`) carrying that error class's OWN fixed sentence,
//! "You do not have sufficient access to perform this action." — the sentence every other
//! unresolvable-resource refusal of this service already carries. The
//! "invalid App Instance ARN" sentence is an INPUT-validation sentence about an
//! `AppInstanceArn` MEMBER, so it is carried only by an operation that HAS one (and with
//! that operation's `BadRequestException`, HTTP 400); an operation addressed by
//! `ChannelFlowArn` has no such member, so it can never answer that sentence.
//!
//! Every case drives real HTTP through the production router — restJson1 on the wire both
//! ways — and the table spans what the rule generalises over: the OPERATION (every one of
//! this slice that resolves a channel flow by ARN and models no `NotFoundException` for it:
//! `DescribeChannelFlow`, `UpdateChannelFlow`, `DeleteChannelFlow` and
//! `ListChannelsAssociatedWithChannelFlow`, i.e. a read, a write, a delete and a listing,
//! over three HTTP methods and both ARN bindings — `@httpLabel` and `@httpQuery`), and the
//! REASON the flow cannot be resolved (never created, deleted, another app instance,
//! another account, another region). The second test pins the contrast: the app-instance
//! input sentence stays on the operations whose member is an `AppInstanceArn`. The third
//! shows the refusals are decided from persisted state and write nothing: the flow this
//! store DOES hold still reads back unchanged after all of them.

use serde_json::{json, Value};

// ONE bearer-aware harness and ONE percent-encoder per test binary: the suites in this test
// target share `channel_membership.rs`'s `Emulator`/`Reply` and `channel_messaging.rs`'s
// restJson1 label/query encoders rather than copying either.
use crate::channel_membership::{Emulator, Reply, APP_INSTANCE, CREATOR, INSUFFICIENT_ACCESS};
use crate::channel_messaging::{encode, query};

/// A second app instance, so "a flow of another app instance" is a case of its own.
const OTHER_APP_INSTANCE: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai2";
/// A processor Lambda ARN inside the modelled `LambdaFunctionArn` pattern
/// `^arn:aws:lambda:[a-z]{2}-[a-z]+-\d{1}:\d{12}:function:[a-zA-Z0-9\-_\.]+(:(\$LATEST|[a-zA-Z0-9\-_]+))?$`.
const PROCESSOR_LAMBDA: &str = "arn:aws:lambda:us-east-1:111122223333:function:redact-profanity";
/// The `Message` an `AppInstanceArn` MEMBER that names no app instance is refused with: the
/// INPUT-validation sentence, which only an operation carrying such a member can answer.
const UNRESOLVABLE_APP_INSTANCE: &str =
    "An invalid App Instance ARN was supplied for the input parameter.";

/// One modelled `Processor` as the wire carries it, inside every modelled catalog
/// (`FallbackAction` `ABORT`, `InvocationType` `ASYNC`, `ChannelFlowExecutionOrder`
/// `range 1..3`), so an `UpdateChannelFlow` refusal is never about the processors.
fn processor(name: &str) -> Value {
    json!({
        "Name": name,
        "ExecutionOrder": 1,
        "FallbackAction": "ABORT",
        "Configuration": {
            "Lambda": {
                "ResourceArn": PROCESSOR_LAMBDA,
                "InvocationType": "ASYNC",
            }
        }
    })
}

/// The `Code` the restJson1 error shape carries.
fn code(reply: &Reply) -> &str {
    reply
        .body
        .get("Code")
        .and_then(Value::as_str)
        .unwrap_or("<no Code>")
}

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

/// Create a channel flow with one processor under `app_instance_arn` and return its ARN.
async fn channel_flow(emulator: &Emulator, app_instance_arn: &str, name: &str) -> String {
    let reply = emulator
        .call(
            CREATOR,
            "POST",
            "/channel-flows",
            Some(&json!({
                "AppInstanceArn": app_instance_arn,
                "Name": name,
                "ClientRequestToken": format!("token-{name}"),
                "Processors": [processor(name)],
            })),
        )
        .await;
    assert_eq!(
        reply.status, 201,
        "case {name:?}: CreateChannelFlow must answer 201, got {} {:?}",
        reply.status, reply.body
    );
    reply.body["ChannelFlowArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: CreateChannelFlow must return a ChannelFlowArn"))
        .to_string()
}

async fn describe_channel_flow(emulator: &Emulator, channel_flow_arn: &str) -> Reply {
    emulator
        .call(
            CREATOR,
            "GET",
            &format!("/channel-flows/{}", encode(channel_flow_arn)),
            None,
        )
        .await
}

/// Every operation of this slice whose resource member is a `ChannelFlowArn`, each driven
/// against `channel_flow_arn` and paired with the operation's name.
///
/// `DeleteChannelFlow` runs LAST: on an ARN this store does hold it would take the record
/// away, so the readers of the same ARN are answered before it.
async fn channel_flow_operations(
    emulator: &Emulator,
    channel_flow_arn: &str,
) -> Vec<(&'static str, Reply)> {
    let label = format!("/channel-flows/{}", encode(channel_flow_arn));
    let associations = format!(
        "/channels{}",
        query(&[
            ("scope", "channel-flow-associations".to_string()),
            ("channel-flow-arn", channel_flow_arn.to_string()),
        ])
    );
    vec![
        (
            "DescribeChannelFlow",
            describe_channel_flow(emulator, channel_flow_arn).await,
        ),
        (
            "UpdateChannelFlow",
            emulator
                .call(
                    CREATOR,
                    "PUT",
                    &label,
                    Some(&json!({
                        "Name": "renamed",
                        "Processors": [processor("scrubber")],
                    })),
                )
                .await,
        ),
        (
            "ListChannelsAssociatedWithChannelFlow",
            emulator.call(CREATOR, "GET", &associations, None).await,
        ),
        (
            "DeleteChannelFlow",
            emulator.call(CREATOR, "DELETE", &label, None).await,
        ),
    ]
}

#[tokio::test]
async fn a_channel_flow_arn_this_store_cannot_resolve_is_refused_with_the_access_sentence() {
    let emulator = Emulator::new();
    let live = channel_flow(&emulator, APP_INSTANCE, "live-flow").await;
    let deleted = channel_flow(&emulator, APP_INSTANCE, "doomed-flow").await;
    let gone = emulator
        .call(
            CREATOR,
            "DELETE",
            &format!("/channel-flows/{}", encode(&deleted)),
            None,
        )
        .await;
    assert_eq!(
        gone.status, 204,
        "case \"DeleteChannelFlow on a stored flow\": expected HTTP 204, got {} {:?}",
        gone.status, gone.body
    );

    // (case, the ChannelFlowArn the request names) — five well-formed channel-flow ARNs
    // this store holds no flow for. Each one DOES name a channel flow, so the refusal is
    // about the resource rather than about the input; the recorded instance this rule was
    // filed from is the "deleted" row.
    let rows: Vec<(&str, String)> = vec![
        (
            "a channel flow id nothing created",
            format!("{APP_INSTANCE}/channel-flow/never-created"),
        ),
        (
            "a channel flow under another app instance",
            format!("{OTHER_APP_INSTANCE}/channel-flow/never-created"),
        ),
        ("a channel flow that was deleted", deleted.clone()),
        (
            "the live flow's id under another account",
            live.replace("111122223333", "444455556666"),
        ),
        (
            "the live flow's id in another region",
            live.replace("us-east-1", "eu-west-1"),
        ),
    ];

    for (case, arn) in rows {
        for (operation, reply) in channel_flow_operations(&emulator, &arn).await {
            assert_eq!(
                (reply.status, code(&reply), reply.error_message()),
                (403, "Forbidden", INSUFFICIENT_ACCESS),
                "case {case:?} / {operation} ({arn}): expected HTTP 403 Forbidden \
                 {INSUFFICIENT_ACCESS:?}, got {} {:?} {:?}",
                reply.status,
                code(&reply),
                reply.body
            );
            assert_eq!(
                error_shape(&reply),
                "ForbiddenException",
                "case {case:?} / {operation}: expected x-amzn-errortype to name \
                 ForbiddenException, got {:?}",
                reply.error_type
            );
            assert!(
                !reply.error_message().contains("App Instance ARN"),
                "case {case:?} / {operation}: the refusal must not carry the App Instance ARN \
                 input sentence, got {:?}",
                reply.error_message()
            );
        }
    }
}

#[tokio::test]
async fn the_app_instance_input_sentence_stays_on_an_app_instance_member() {
    let emulator = Emulator::new();

    // (case, the AppInstanceArn the request names) — values that satisfy `ChimeArn`'s
    // modelled pattern but name no app instance: another resource KIND of the same family,
    // an identity of an app instance, and another vendor's ARN.
    let rows: Vec<(&str, String)> = vec![
        (
            "a channel flow's ARN in place of an app instance's",
            format!("{APP_INSTANCE}/channel-flow/abc123"),
        ),
        (
            "a channel's ARN in place of an app instance's",
            format!("{APP_INSTANCE}/channel/abc123"),
        ),
        (
            "an identity of the app instance",
            format!("{APP_INSTANCE}/user/alice"),
        ),
        (
            "another vendor's ARN of the same shape",
            APP_INSTANCE.replace(":chime:", ":sqs:"),
        ),
    ];

    for (index, (case, app_instance_arn)) in rows.into_iter().enumerate() {
        // `ListChannelFlows` binds the member as `@httpQuery("app-instance-arn")` and
        // `CreateChannelFlow` carries it in the body: one member, one sentence, whatever
        // the binding.
        let listed = emulator
            .call(
                CREATOR,
                "GET",
                &format!(
                    "/channel-flows{}",
                    query(&[("app-instance-arn", app_instance_arn.clone())])
                ),
                None,
            )
            .await;
        assert_eq!(
            (listed.status, code(&listed), listed.error_message()),
            (400, "BadRequest", UNRESOLVABLE_APP_INSTANCE),
            "case {case:?} / ListChannelFlows ({app_instance_arn}): expected HTTP 400 \
             BadRequest {UNRESOLVABLE_APP_INSTANCE:?}, got {} {:?}",
            listed.status,
            listed.body
        );

        let created = emulator
            .call(
                CREATOR,
                "POST",
                "/channel-flows",
                Some(&json!({
                    "AppInstanceArn": app_instance_arn,
                    "Name": "flow",
                    // The modelled `ClientRequestToken` pattern is `[-_a-zA-Z0-9]*`, so
                    // the row's index names the token rather than its prose label.
                    "ClientRequestToken": format!("token-{index}"),
                    "Processors": [processor("only")],
                })),
            )
            .await;
        assert_eq!(
            (created.status, code(&created), created.error_message()),
            (400, "BadRequest", UNRESOLVABLE_APP_INSTANCE),
            "case {case:?} / CreateChannelFlow ({app_instance_arn}): expected HTTP 400 \
             BadRequest {UNRESOLVABLE_APP_INSTANCE:?}, got {} {:?}",
            created.status,
            created.body
        );
    }
}

#[tokio::test]
async fn the_refusals_are_read_from_state_and_write_nothing() {
    let emulator = Emulator::new();
    let live = channel_flow(&emulator, APP_INSTANCE, "live-flow").await;
    let before = describe_channel_flow(&emulator, &live).await;
    assert_eq!(
        before.status, 200,
        "case \"the stored flow before the refusals\": expected HTTP 200, got {} {:?}",
        before.status, before.body
    );

    // Every refusal above is decided from this store, so the flow it DOES hold is untouched
    // by them: one unresolvable sibling ARN under the same app instance, driven through the
    // same four operations.
    let sibling = format!("{APP_INSTANCE}/channel-flow/never-created");
    for (operation, reply) in channel_flow_operations(&emulator, &sibling).await {
        assert_eq!(
            reply.status,
            403,
            "case \"a sibling ARN nothing created\" / {operation}: expected HTTP 403, got {} {:?}",
            reply.status,
            reply.body
        );
    }

    let after = describe_channel_flow(&emulator, &live).await;
    assert_eq!(
        (after.status, after.body["ChannelFlow"].clone()),
        (200, before.body["ChannelFlow"].clone()),
        "case \"the stored flow after the refusals\": expected it unchanged, got {} {:?}",
        after.status,
        after.body
    );
}
