// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the `Fields` list `SearchChannels` searches on.
//!
//! RULE under test: a `SearchFieldKey` is one DIMENSION of the channel to search on
//! (`smithy_query(query="shape",shape="SearchField")`), so the list may name each key at
//! most once: a second field on the same key repeats it, or asks for different values or a
//! different operator on it, and no channel can satisfy both readings — the whole list is
//! refused with HTTP 400 `BadRequestException`, `Code` `BadRequest`, "Provided list of
//! search fields contains duplicates or conflicts." (fixed text, naming neither the
//! duplicated key nor how many entries the list carried) rather than one reading silently
//! winning. A list whose keys are distinct is searched, and its result is computed from the
//! memberships this emulator persisted.
//!
//! Every case drives real HTTP through the production router — restJson1 both ways — and
//! the table spans what the rule generalises over: how many times the key repeats, whether
//! the repeated entries agree on their values and their operator, and both
//! `SearchFieldOperator` values.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_chimesdkmessaging_chimemessagingservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The `AppInstanceArn` the channels below are created under.
const APP_INSTANCE: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai1";
/// The identity every call is made as: the channels' creator and first member.
const CREATOR: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai1/user/alice";
/// A second identity, added to one channel so a two-member search has something to match.
const MEMBER: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai1/user/bob";

/// The `Message` a `Fields` list that names one key twice is refused with.
const DUPLICATE_FIELDS: &str = "Provided list of search fields contains duplicates or conflicts.";

/// The emulator under test: this one service mounted in the production router.
struct Emulator {
    router: MultiServiceRouter,
}

/// One response, reduced to the status, the `x-amzn-errortype` and the JSON body.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_type: String,
    body: Value,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router
            .set_request_authentication(false)
            .register_service(EmulatedService::new(Arc::clone(&engine)));
        // The identities these cases name, registered the way Chime SDK Identity registers
        // an identity its caller created
        // ([`crate::channel_membership::publish_identities`]).
        crate::channel_membership::publish_identities(&engine, &[CREATOR, MEMBER]);
        Self { router }
    }

    async fn call(&self, method: &str, uri: &str, body: Option<&Value>) -> Reply {
        let bytes = match body {
            Some(value) => Bytes::from(serde_json::to_vec(value).expect("serialize the request")),
            None => Bytes::new(),
        };
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "messaging-chime.us-east-1.amazonaws.com")
            // The SigV4 credential scope is what routes a request to its service.
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/us-east-1/chime/aws4_request, \
                 SignedHeaders=host, Signature=0000",
            )
            .header("content-type", "application/json")
            .header("x-amz-chime-bearer", CREATOR)
            .body(bytes)
            .expect("build the request");
        let response = self.router.dispatch(request).await;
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

    async fn search(&self, fields: Value) -> Reply {
        self.call(
            "POST",
            "/channels?operation=search",
            Some(&json!({ "Fields": fields })),
        )
        .await
    }
}

/// One `SearchField` as the wire carries it.
fn field(values: &[&str], operator: &str) -> Value {
    json!({ "Key": "MEMBERS", "Values": values, "Operator": operator })
}

#[tokio::test]
async fn a_fields_list_that_names_one_search_key_more_than_once_is_refused() {
    let emulator = Emulator::new();
    let alone = emulator.channel("alone", "alone-token").await;
    let shared = emulator.channel("shared", "shared-token").await;
    let added = emulator
        .call(
            "POST",
            &format!(
                "/channels/{}/memberships",
                crate::channel_messaging::encode(&shared)
            ),
            Some(&json!({ "MemberArn": MEMBER, "Type": "DEFAULT" })),
        )
        .await;
    assert_eq!(
        added.status, 201,
        "seeding the second member: CreateChannelMembership must answer 201, got {} {:?}",
        added.status, added.body
    );

    // (case, the Fields list) — the key repeated twice with the same values and operator,
    // repeated with DIFFERENT values, repeated with a different operator, and repeated
    // three times, so nothing here passes by counting a list of exactly two.
    let refused: Vec<(&str, Value)> = vec![
        (
            "the same key twice, identical entries",
            json!([field(&[CREATOR], "INCLUDES"), field(&[CREATOR], "INCLUDES")]),
        ),
        (
            "the same key twice with different values",
            json!([field(&[CREATOR], "INCLUDES"), field(&[MEMBER], "INCLUDES")]),
        ),
        (
            "the same key twice with different operators",
            json!([field(&[CREATOR], "INCLUDES"), field(&[CREATOR], "EQUALS")]),
        ),
        (
            "the same key three times",
            json!([
                field(&[CREATOR], "INCLUDES"),
                field(&[MEMBER], "EQUALS"),
                field(&[CREATOR, MEMBER], "INCLUDES"),
            ]),
        ),
    ];

    for (case, fields) in refused {
        let reply = emulator.search(fields.clone()).await;
        assert_eq!(
            (
                reply.status,
                reply.body.get("Code").and_then(Value::as_str),
                reply.body.get("Message").and_then(Value::as_str)
            ),
            (400, Some("BadRequest"), Some(DUPLICATE_FIELDS)),
            "case {case:?} ({fields}): expected HTTP 400 BadRequest {DUPLICATE_FIELDS:?}, \
             got {} {:?}",
            reply.status,
            reply.body
        );
        assert!(
            reply.error_type.contains("BadRequestException"),
            "case {case:?}: expected x-amzn-errortype to name BadRequestException, got {:?}",
            reply.error_type
        );
    }

    // A list whose keys are distinct — one entry, which is all a single-key search can
    // carry — is searched, and the answer is computed from the stored memberships: both
    // operators, over a channel the caller shares with another member and one it does not.
    for (case, fields, expected) in [
        (
            "INCLUDES the caller",
            field(&[CREATOR], "INCLUDES"),
            vec![alone.clone(), shared.clone()],
        ),
        (
            "EQUALS the caller alone",
            field(&[CREATOR], "EQUALS"),
            vec![alone.clone()],
        ),
        (
            "EQUALS both members",
            field(&[CREATOR, MEMBER], "EQUALS"),
            vec![shared.clone()],
        ),
        (
            "INCLUDES a member of one channel",
            field(&[MEMBER], "INCLUDES"),
            vec![shared.clone()],
        ),
    ] {
        let reply = emulator.search(json!([fields])).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: SearchChannels must answer 200, got {} {:?}",
            reply.status, reply.body
        );
        let mut found: Vec<String> = reply.body["Channels"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a Channels list, got {:?}", reply.body))
            .iter()
            .filter_map(|entry| entry["ChannelArn"].as_str().map(str::to_string))
            .collect();
        found.sort();
        let mut want = expected.clone();
        want.sort();
        assert_eq!(
            found, want,
            "case {case:?}: expected {want:?}, got {found:?}"
        );
    }
}
