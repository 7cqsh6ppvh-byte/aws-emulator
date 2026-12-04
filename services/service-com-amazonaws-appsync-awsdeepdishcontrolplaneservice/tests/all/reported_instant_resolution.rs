// SPDX-License-Identifier: CC0-1.0

//! The RESOLUTION every instant an `Api` or a `ChannelNamespace` document carries is reported
//! at, end to end over HTTP.
//!
//! RULE: every timestamp member of this API targets a bare timestamp shape with no
//! `@timestampFormat` override — `Api$created`, `ChannelNamespace$created` and
//! `ChannelNamespace$lastModified` target `Timestamp`
//! (`smithy_query(query="shape", shape="Api,ChannelNamespace")`,
//! `smithy_query(query="shape", shape="Timestamp")`) — so this service's `restJson1` protocol
//! carries each of them in the body as a JSON number of seconds since the epoch, and AppSync
//! publishes those instants at WHOLE-SECOND granularity: whatever sub-second offset the host
//! clock happened to be read at when a record was stamped, the number a response carries is a
//! plain count of epoch seconds with no fractional part, it is the second the stamped instant
//! really fell in, and it is the same number on every read of that record.
//!
//! `ChannelNamespace$lastModified` reports WHEN THE RECORD LAST CHANGED, and a change is
//! recorded at an instant that reports later than the record's previous change, so that a
//! caller can tell a changed namespace from an unchanged one. At this granularity a record
//! created and then updated inside one second therefore reports, for that member alone, the
//! second AFTER the call that changed it ([`CHANGE_STAMP_ADVANCE_SECS`]); everything else
//! here holds of it too — a whole count of epoch seconds, the same number on every read.
//!
//! The fractional digits are the subject, so every assertion reads the number out of the
//! response BYTES as the server wrote them rather than out of a parsed float, whose own
//! rendering would hide them.
//!
//! The rows differ along what the rule generalises over: which resource family carries the
//! instant (an `Api`, a channel namespace of one), which operation answers (the create, the
//! update, the read and the listing of each family), which member carries it (`created`,
//! `lastModified`), the API's authorization providers, whether the namespace carries code
//! handlers, tags and authorization overrides, and — round by round — the sub-second offset
//! the host clock is read at when each record is stamped.
//!
//! The harness (`router`) is the error-contract suite's, and `modes` the channel-namespace
//! suite's, so these go through the router the production emulator mounts: routing, restJson1
//! serialization, the handlers and the shared engine together.
//!
//! The reading of a timestamp OUT OF THE RESPONSE BYTES, and the assertion that it is a whole
//! count of epoch seconds, are this suite's but not only about these two resources: the
//! source-API association's own stamp is held to the same rule in
//! `source_api_association_merge_date_resolution`, which drives them over its own resource.

use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::channel_namespaces::modes;
use crate::error_contract::router;

/// The region this suite signs for.
const REGION: &str = "eu-west-1";

/// How many passes the table is driven over, each stamping its records at whatever sub-second
/// offset the clock has reached by then.
const ROUNDS: u32 = 4;

/// The epoch-second window a record stamped by this run falls in: generous on both sides, so
/// this is a check that the number counts epoch SECONDS of this era rather than milliseconds
/// (a thousand times larger), and never a check on how fast the host runs.
const EARLIEST_PLAUSIBLE_SECS: i64 = 1_600_000_000;
const LATEST_PLAUSIBLE_SECS: i64 = 4_102_444_800;

/// The member that reports when a record last CHANGED, rather than the instant of one call.
const CHANGE_STAMP: &str = "lastModified";

/// How far past the call that changed a record its change stamp may fall: one second, the
/// step this granularity takes to report later than the record's previous change when both
/// fall in the same second. No other member may run ahead of the call at all.
const CHANGE_STAMP_ADVANCE_SECS: i64 = 1;

/// One request on the real wire path, answered with the status and the response body exactly
/// as the server wrote it.
pub(crate) async fn call_raw(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, String) {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(&value).expect("the request body serializes"))
    });
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://appsync.{REGION}.amazonaws.com{path}"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIAEMULATOR/20260101/{REGION}/appsync/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        )
        .body(payload)
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(&response.into_body()).to_string();
    (status, text)
}

/// The text of every number the body carries under `member`, exactly as the response
/// serialized it, wherever in the body it appears: a member of a document the response
/// carries, or one entry per element of a listing.
pub(crate) fn wire_numbers(raw: &str, member: &str) -> Vec<String> {
    let needle = format!("\"{member}\":");
    raw.match_indices(needle.as_str())
        .map(|(at, _)| {
            raw[at + needle.len()..]
                .trim_start()
                .chars()
                .take_while(|character| {
                    character.is_ascii_digit() || matches!(character, '.' | '-' | '+' | 'e' | 'E')
                })
                .collect::<String>()
        })
        .collect()
}

/// The whole epoch second the host clock reads now, which brackets the instant any record
/// stamped after this read carries.
pub(crate) fn clock_second() -> i64 {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the host clock is at or after the epoch");
    i64::try_from(since_epoch.as_secs()).expect("an epoch second fits")
}

/// Assert that every instant `raw` reports under `members` is a whole count of epoch seconds
/// no earlier than `opened` and no later than `closed` — the seconds that bracket every
/// record the answer can be reporting — and answer the numbers as written, so a later read can
/// be compared against them.
pub(crate) fn assert_whole_seconds(
    case: &str,
    raw: &str,
    members: &[&str],
    opened: i64,
    closed: i64,
) -> Vec<(String, String)> {
    let mut reported = Vec::new();
    for member in members {
        let written = wire_numbers(raw, member);
        assert!(
            !written.is_empty(),
            "case {case:?}: the answer must report {member}, got {raw}"
        );
        for text in written {
            assert!(
                !text.contains('.'),
                "case {case:?}: {member} is written at whole-second granularity, so with no \
                 fractional part, got {text:?}"
            );
            assert!(
                !text.contains('e') && !text.contains('E'),
                "case {case:?}: {member} must be a plain decimal count of epoch seconds, got \
                 {text:?}"
            );
            let seconds: i64 = text.parse().unwrap_or_else(|_| {
                panic!("case {case:?}: {member} must be a whole number, got {text:?}")
            });
            assert!(
                (EARLIEST_PLAUSIBLE_SECS..=LATEST_PLAUSIBLE_SECS).contains(&seconds),
                "case {case:?}: {member} must be a count of epoch SECONDS, got {seconds}"
            );
            // The change stamp may be the first second that reports later than the record's
            // previous change, which is the second after the call when the two fall in one
            // second; every other member is the second its own call fell in.
            let ceiling = if *member == CHANGE_STAMP {
                closed + CHANGE_STAMP_ADVANCE_SECS
            } else {
                closed
            };
            assert!(
                (opened..=ceiling).contains(&seconds),
                "case {case:?}: {member} must be the second its record was stamped in, so \
                 inside [{opened}, {ceiling}], got {seconds}"
            );
            reported.push(((*member).to_string(), text));
        }
    }
    reported
}

/// Call `method path`, assert it answered 200, and assert every instant it reports under
/// `members` is a whole epoch second at or after `opened`; answer those numbers as written.
async fn answered_instants(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    members: &[&str],
    opened: i64,
) -> Vec<(String, String)> {
    let (status, raw) = call_raw(router, method, path, body).await;
    let closed = clock_second();
    assert_eq!(
        status, 200,
        "case {case:?}: {method} {path} must answer 200, got {status} with body {raw}"
    );
    assert_whole_seconds(case, &raw, members, opened, closed)
}

/// One row: an API's authorization providers and the channel namespace written under it.
struct Case {
    /// What a failing assertion names the row by.
    label: &'static str,
    /// The authorization types the API's `eventConfig` sets up; a namespace of it may
    /// override with any of them. Source: `AuthenticationType`'s value set, as
    /// `crate::channel_namespaces` reads it.
    auth_types: &'static [&'static str],
    /// The `codeHandlers` the namespace is created with, or `None` for a namespace that
    /// carries no handler code.
    code_handlers: Option<&'static str>,
    /// The tags the namespace is created with, or `None` for an untagged namespace.
    tags: Option<&'static [(&'static str, &'static str)]>,
    /// Whether the namespace overrides the API's default authorization configuration.
    overrides_auth: bool,
}

/// The table: APIs configured with one provider, with another, and with two, carrying
/// namespaces with and without code handlers, tags and authorization overrides.
fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "an api-key api with a bare namespace",
            auth_types: &["API_KEY"],
            code_handlers: None,
            tags: None,
            overrides_auth: false,
        },
        Case {
            label: "an iam api with a namespace carrying handlers and tags",
            auth_types: &["AWS_IAM"],
            code_handlers: Some(
                "export function onPublish(ctx) { return ctx.events }\n\
                 export function onSubscribe(ctx) { return null }\n",
            ),
            tags: Some(&[("team", "events"), ("tier", "gold")]),
            overrides_auth: false,
        },
        Case {
            label: "an api with two providers and an overriding namespace",
            auth_types: &["API_KEY", "AWS_IAM"],
            code_handlers: Some("export function onPublish(ctx) { return ctx.events }\n"),
            tags: None,
            overrides_auth: true,
        },
    ]
}

impl Case {
    /// The `eventConfig` an `Api` of this row is created and updated with: one provider per
    /// authorization type, each accepted for connecting, publishing and subscribing.
    ///
    /// `API_KEY` and `AWS_IAM` are configured by nothing, so a provider of either carries
    /// only its type (`smithy_query(query="shape", shape="AuthProvider")`).
    fn event_config(&self) -> Value {
        let providers: Vec<Value> = self
            .auth_types
            .iter()
            .map(|auth_type| json!({"authType": auth_type}))
            .collect();
        json!({
            "authProviders": providers,
            "connectionAuthModes": modes(self.auth_types),
            "defaultPublishAuthModes": modes(self.auth_types),
            "defaultSubscribeAuthModes": modes(self.auth_types),
        })
    }

    /// The body a `CreateChannelNamespace` of this row carries.
    fn namespace_body(&self, name: &str) -> Value {
        let mut body = json!({"name": name});
        if let Some(code) = self.code_handlers {
            body["codeHandlers"] = json!(code);
        }
        if let Some(tags) = self.tags {
            body["tags"] = Value::Object(
                tags.iter()
                    .map(|(key, value)| ((*key).to_string(), json!(value)))
                    .collect(),
            );
        }
        if self.overrides_auth {
            body["publishAuthModes"] = modes(self.auth_types);
            body["subscribeAuthModes"] = modes(self.auth_types);
        }
        body
    }
}

/// RULE, over every operation that answers an `Api` or a `ChannelNamespace`: the instants the
/// document carries are whole epoch seconds, and a read reports exactly the number the write
/// that stamped it answered.
#[tokio::test]
async fn api_and_channel_namespace_instants_are_whole_epoch_seconds() {
    let router = router();
    // Every record this suite writes is stamped after this second, so it bounds the listings,
    // which report the records of earlier rounds too.
    let suite_opened = clock_second();

    // One round per pass over the table, each writing its records back to back so they land
    // at different sub-second offsets of the host clock.
    for round in 0..ROUNDS {
        for (index, case) in cases().into_iter().enumerate() {
            let label = format!("{} in round {round}", case.label);
            let api_name = format!("instants_{round}_{index}");
            let namespace_name = format!("instants-{round}-{index}");

            // The create stamps the API's own instant and answers it.
            let api_opened = clock_second();
            let (status, raw) = call_raw(
                &router,
                "POST",
                "/v2/apis",
                Some(json!({"name": api_name, "eventConfig": case.event_config()})),
            )
            .await;
            let closed = clock_second();
            assert_eq!(
                status, 200,
                "case {label:?}: CreateApi must answer 200, got {status} with body {raw}"
            );
            let created_api =
                assert_whole_seconds(&label, &raw, &["created"], api_opened, closed);
            let api_id = serde_json::from_str::<Value>(&raw)
                .ok()
                .and_then(|body| body["api"]["apiId"].as_str().map(str::to_string))
                .unwrap_or_else(|| panic!("case {label:?}: CreateApi must mint an apiId: {raw}"));

            // Every later answer about that API reports the SAME number: the read, the update
            // (the creation instant is not settable) and the listing, which also carries the
            // APIs of the rounds before this one.
            for (operation, method, path, body, opened) in [
                ("GetApi", "GET", format!("/v2/apis/{api_id}"), None, api_opened),
                (
                    "UpdateApi",
                    "POST",
                    format!("/v2/apis/{api_id}"),
                    Some(json!({"name": api_name, "eventConfig": case.event_config()})),
                    api_opened,
                ),
                ("ListApis", "GET", "/v2/apis".to_string(), None, suite_opened),
            ] {
                let case = format!("{label} through {operation}");
                let reported =
                    answered_instants(&router, &case, method, &path, body, &["created"], opened)
                        .await;
                assert!(
                    reported.contains(&created_api[0]),
                    "case {case:?}: the API's creation instant must be the one the create \
                     answered ({:?}), got {reported:?}",
                    created_api[0]
                );
            }

            // The namespace's own two instants, stamped by its create: a namespace nothing
            // has changed was last changed when it was created.
            let namespace_opened = clock_second();
            let created_namespace = answered_instants(
                &router,
                &label,
                "POST",
                &format!("/v2/apis/{api_id}/channelNamespaces"),
                Some(case.namespace_body(&namespace_name)),
                &["created", "lastModified"],
                namespace_opened,
            )
            .await;
            assert_eq!(
                created_namespace[0].1, created_namespace[1].1,
                "case {label:?}: a namespace nothing changed reports one instant for both \
                 members, got {created_namespace:?}"
            );

            // The reader and the listing report that stored instant unchanged, and the update
            // keeps the creation instant while stamping its own change — all whole seconds.
            for (operation, method, path, body) in [
                (
                    "GetChannelNamespace",
                    "GET",
                    format!("/v2/apis/{api_id}/channelNamespaces/{namespace_name}"),
                    None,
                ),
                (
                    "ListChannelNamespaces",
                    "GET",
                    format!("/v2/apis/{api_id}/channelNamespaces"),
                    None,
                ),
                (
                    "UpdateChannelNamespace",
                    "POST",
                    format!("/v2/apis/{api_id}/channelNamespaces/{namespace_name}"),
                    Some(json!({"codeHandlers": "export function onPublish(ctx) { return [] }\n"})),
                ),
            ] {
                let case = format!("{label} through {operation}");
                let reported = answered_instants(
                    &router,
                    &case,
                    method,
                    &path,
                    body,
                    &["created", "lastModified"],
                    namespace_opened,
                )
                .await;
                assert!(
                    reported.contains(&created_namespace[0]),
                    "case {case:?}: the namespace's creation instant must be the one the create \
                     answered ({:?}), got {reported:?}",
                    created_namespace[0]
                );
            }

            // The change the update stamped is dated at or after the creation, and the reader
            // answers it unchanged — again as whole seconds.
            let reread = answered_instants(
                &router,
                &format!("{label} re-read after the update"),
                "GET",
                &format!("/v2/apis/{api_id}/channelNamespaces/{namespace_name}"),
                None,
                &["created", "lastModified"],
                namespace_opened,
            )
            .await;
            let created_at: i64 = reread[0].1.parse().expect("the creation instant is a number");
            let last_modified: i64 = reread[1].1.parse().expect("the change instant is a number");
            assert!(
                last_modified >= created_at,
                "case {label:?}: the change must be dated at or after the creation, got \
                 {last_modified} after {created_at}"
            );
        }
    }
}
