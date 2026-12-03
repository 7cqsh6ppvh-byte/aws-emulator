// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage for the ivschat room lifecycle: `CreateRoom`, `GetRoom`,
//! `ListRooms`, `UpdateRoom`, `CreateChatToken` and `DeleteRoom`, driven over the wire
//! through the router the production entrypoint serves.
//!
//! Every table row is a different input along what the rule under test generalises over
//! (members present, value, size, count, ordering, page size, region), not a rename of
//! one case.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ivschat_amazoninteractivevideoservicechat::state::{
    chat_token_claims, Room, CHAT_TOKEN_MIN_LENGTH, ROOMS_PER_REGION,
};
use service_com_amazonaws_ivschat_amazoninteractivevideoservicechat::ComAmazonawsIvschatAmazoninteractivevideoservicechatState as ChatState;

/// The account every emulator ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
pub(crate) const ACCOUNT: &str = "000000000000";
/// The region the test signs for unless a case names another.
pub(crate) const REGION: &str = "us-east-1";

/// The capability values the model's `ChatTokenCapability` enum carries, as the service
/// crate's generated catalog reports them.
const CAPABILITIES: &[&str] =
    service_com_amazonaws_ivschat_amazoninteractivevideoservicechat::ops::types::CHAT_TOKEN_CAPABILITY_VALUES;

/// One emulator, one shared engine: exactly what the router hands every handler.
pub(crate) struct Emulator {
    pub(crate) router: MultiServiceRouter,
    pub(crate) engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    pub(crate) fn new() -> Self {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Pin authentication off so the suite does not depend on the process setting.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_ivschat_amazoninteractivevideoservicechat::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        Self { router, engine }
    }

    pub(crate) async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        self.call_in(REGION, operation, body).await
    }

    pub(crate) async fn call_in(&self, region: &str, operation: &str, body: &Value) -> (u16, Value) {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDTESTIVSCHAT/20260101/{region}/ivschat/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=deadbeef"
        );
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("http://localhost/{operation}"))
            .header("content-type", "application/json")
            .header("authorization", authorization)
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a valid request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let body = response.into_body();
        let parsed = if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Create a room and return its response body, failing the test on any other status.
    async fn create_room(&self, body: &Value) -> Value {
        let (status, created) = self.call("CreateRoom", body).await;
        assert_eq!(
            status, 200,
            "case {body}: CreateRoom must answer 200, got {status} {created}"
        );
        created
    }
}

pub(crate) fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .to_string()
}

pub(crate) fn str_field(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("member {member} missing from {body}"))
        .to_string()
}

pub(crate) fn seconds(body: &Value, member: &str) -> i64 {
    let raw = body
        .get(member)
        .unwrap_or_else(|| panic!("member {member} missing from {body}"));
    // The model gives `Time` the `date-time` timestamp format, so the member is on the wire
    // as an ISO 8601 string, never as restJson1's default epoch-seconds number. What this
    // suite asserts is the VALUE; `tests/all/date_time_members_wire_form.rs` owns the form.
    let text = raw
        .as_str()
        .unwrap_or_else(|| panic!("member {member} must be an ISO 8601 timestamp, got {raw}"));
    DateTime::from_str(text, Format::DateTime)
        .unwrap_or_else(|e| panic!("member {member} = {text:?} must parse as ISO 8601: {e}"))
        .secs()
}

pub(crate) fn now_secs() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs(),
    )
    .expect("the clock fits in an i64")
}

/// A room ARN for a room that was never created, in `region`.
fn absent_room_arn(region: &str, id: &str) -> String {
    format!("arn:aws:ivschat:{region}:{ACCOUNT}:room/{id}")
}

#[tokio::test]
async fn create_room_persists_every_member_and_get_room_reads_it_back() {
    let emulator = Emulator::new();

    // Rows differ in which members are present, and in the value, size and count of the
    // ones that are: the rule is that a create persists exactly what a later read answers.
    let cases = vec![
        ("no members at all", json!({})),
        ("name only", json!({ "name": "demo-room" })),
        ("empty name", json!({ "name": "" })),
        (
            "name using every character the pattern admits",
            json!({ "name": "Ab-9_z" }),
        ),
        (
            "both knobs at their lower bound",
            json!({ "maximumMessageRatePerSecond": 1, "maximumMessageLength": 1 }),
        ),
        (
            "both knobs at their upper bound",
            json!({ "maximumMessageRatePerSecond": 100, "maximumMessageLength": 500 }),
        ),
        (
            "one knob set, the other defaulted",
            json!({ "maximumMessageLength": 200 }),
        ),
        (
            "a message review handler",
            json!({
                "messageReviewHandler": {
                    "uri": format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:review"),
                    "fallbackResult": "DENY"
                }
            }),
        ),
        (
            "tags",
            json!({ "name": "tagged", "tags": { "team": "chat", "env": "test" } }),
        ),
        (
            "the maximum three logging configurations",
            json!({
                "loggingConfigurationIdentifiers": [
                    format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:logging-configuration/abc123ABC456"),
                    format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:logging-configuration/def456DEF789"),
                    format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:logging-configuration/ghi789GHI012")
                ]
            }),
        ),
        (
            "every member at once",
            json!({
                "name": "everything",
                "maximumMessageRatePerSecond": 7,
                "maximumMessageLength": 321,
                "messageReviewHandler": {
                    "uri": format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:all"),
                    "fallbackResult": "ALLOW"
                },
                "tags": { "only": "one" },
                "loggingConfigurationIdentifiers": [
                    format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:logging-configuration/abc123ABC456")
                ]
            }),
        ),
    ];

    for (case, request) in cases {
        let created = emulator.create_room(&request).await;

        let id = str_field(&created, "id");
        assert_eq!(
            id.chars().count(),
            12,
            "case {case:?}: a RoomID is 12 characters, got {id:?}"
        );
        assert!(
            id.chars().all(|c| c.is_ascii_alphanumeric()),
            "case {case:?}: a RoomID matches ^[a-zA-Z0-9]+$, got {id:?}"
        );
        assert_eq!(
            str_field(&created, "arn"),
            format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:room/{id}"),
            "case {case:?}: the ARN must name the region, account and generated id"
        );

        // Defaults for the knobs the request omitted, from the model's own documentation.
        let expected_rate = request
            .get("maximumMessageRatePerSecond")
            .and_then(Value::as_i64)
            .unwrap_or(10);
        let expected_length = request
            .get("maximumMessageLength")
            .and_then(Value::as_i64)
            .unwrap_or(500);
        assert_eq!(
            created.get("maximumMessageRatePerSecond").and_then(Value::as_i64),
            Some(expected_rate),
            "case {case:?}: expected maximumMessageRatePerSecond {expected_rate}, got {created}"
        );
        assert_eq!(
            created.get("maximumMessageLength").and_then(Value::as_i64),
            Some(expected_length),
            "case {case:?}: expected maximumMessageLength {expected_length}, got {created}"
        );

        // The members the request carried are persisted as given.
        for member in ["name", "messageReviewHandler"] {
            if let Some(sent) = request.get(member) {
                assert_eq!(
                    created.get(member),
                    Some(sent),
                    "case {case:?}: expected {member} {sent}, got {created}"
                );
            }
        }
        let expected_tags = request.get("tags").cloned().unwrap_or_else(|| json!({}));
        assert_eq!(
            created.get("tags"),
            Some(&expected_tags),
            "case {case:?}: expected tags {expected_tags}, got {created}"
        );
        let expected_logging = request
            .get("loggingConfigurationIdentifiers")
            .cloned()
            .unwrap_or_else(|| json!([]));
        assert_eq!(
            created.get("loggingConfigurationIdentifiers"),
            Some(&expected_logging),
            "case {case:?}: expected loggingConfigurationIdentifiers {expected_logging}, got {created}"
        );

        let create_time = seconds(&created, "createTime");
        assert_eq!(
            create_time,
            seconds(&created, "updateTime"),
            "case {case:?}: a fresh room was never updated after it was created"
        );
        assert!(
            (create_time - now_secs()).abs() < 300,
            "case {case:?}: createTime {create_time} must be the time of the call"
        );

        // The round trip: a get answers exactly what the create answered.
        let (status, fetched) = emulator
            .call("GetRoom", &json!({ "identifier": str_field(&created, "arn") }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetRoom on a created room must answer 200, got {status} {fetched}"
        );
        assert_eq!(
            fetched, created,
            "case {case:?}: expected GetRoom to answer {created}, got {fetched}"
        );
    }
}

#[tokio::test]
async fn create_room_refuses_values_outside_the_modelled_bounds() {
    let emulator = Emulator::new();

    // One row per published bound, each just past it. Bounds from the model:
    // RoomMaxMessageRatePerSecond range 1..100, RoomMaxMessageLength range 1..500,
    // RoomName len ..128 pattern ^[a-zA-Z0-9-_]*$, LoggingConfigurationIdentifierList len 0..3.
    let cases = vec![
        (
            "rate below the lower bound",
            json!({ "maximumMessageRatePerSecond": 0 }),
        ),
        (
            "rate above the upper bound",
            json!({ "maximumMessageRatePerSecond": 101 }),
        ),
        (
            "length below the lower bound",
            json!({ "maximumMessageLength": 0 }),
        ),
        (
            "length above the upper bound",
            json!({ "maximumMessageLength": 501 }),
        ),
        (
            "name one character past its length bound",
            json!({ "name": "a".repeat(129) }),
        ),
        (
            "name outside its pattern",
            json!({ "name": "not a room name!" }),
        ),
        (
            "a fourth logging configuration",
            json!({
                "loggingConfigurationIdentifiers": [
                    format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:logging-configuration/abc123ABC456"),
                    format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:logging-configuration/def456DEF789"),
                    format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:logging-configuration/ghi789GHI012"),
                    format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:logging-configuration/jkl012JKL345")
                ]
            }),
        ),
    ];

    for (case, request) in cases {
        let (status, body) = emulator.call("CreateRoom", &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
    }

    // And the bounds themselves are accepted, so the refusal is the bound and not the member.
    for (case, request) in [
        ("rate at 1", json!({ "maximumMessageRatePerSecond": 1 })),
        ("rate at 100", json!({ "maximumMessageRatePerSecond": 100 })),
        ("length at 1", json!({ "maximumMessageLength": 1 })),
        ("length at 500", json!({ "maximumMessageLength": 500 })),
        ("name at 128 characters", json!({ "name": "a".repeat(128) })),
    ] {
        let (status, body) = emulator.call("CreateRoom", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a value ON the bound is accepted, got {status} {body}"
        );
    }
}

#[tokio::test]
async fn every_created_room_gets_its_own_stable_id_and_arn() {
    let emulator = Emulator::new();

    let mut ids = BTreeSet::new();
    let mut arns = Vec::new();
    // The same request 25 times: the rule is that identity is minted per room, not derived
    // from the request.
    for index in 0..25 {
        let created = emulator.create_room(&json!({ "name": "same-name" })).await;
        let id = str_field(&created, "id");
        assert!(
            ids.insert(id.clone()),
            "room {index}: id {id} was handed out twice"
        );
        arns.push(str_field(&created, "arn"));
    }

    // And each one keeps the identity it was created with across later reads.
    for arn in &arns {
        let (status, first) = emulator.call("GetRoom", &json!({ "identifier": arn })).await;
        assert_eq!(status, 200, "GetRoom {arn} must answer 200, got {first}");
        let (_, second) = emulator.call("GetRoom", &json!({ "identifier": arn })).await;
        assert_eq!(
            first, second,
            "two reads of {arn} must answer the same record"
        );
        assert_eq!(
            str_field(&first, "arn"),
            *arn,
            "a room must report the ARN it was created with"
        );
    }
}

#[tokio::test]
async fn a_room_arn_names_the_region_the_caller_signed_for() {
    let emulator = Emulator::new();

    // Rows differ in the signed region; the ARN's region segment follows it.
    for region in ["us-east-1", "eu-west-2", "ap-southeast-1"] {
        let (status, created) = emulator
            .call_in(region, "CreateRoom", &json!({ "name": "regional" }))
            .await;
        assert_eq!(
            status, 200,
            "case {region:?}: CreateRoom must answer 200, got {created}"
        );
        let id = str_field(&created, "id");
        assert_eq!(
            str_field(&created, "arn"),
            format!("arn:aws:ivschat:{region}:{ACCOUNT}:room/{id}"),
            "case {region:?}: the ARN must carry the signed region"
        );
    }
}

#[tokio::test]
async fn reading_or_deleting_an_unknown_room_answers_resource_not_found() {
    let emulator = Emulator::new();
    // A real room exists, so the 404 is about the identifier and not about an empty store.
    emulator.create_room(&json!({ "name": "present" })).await;

    // Rows differ in region and in the id the ARN names.
    let unknown = [
        absent_room_arn(REGION, "abc123ABC456"),
        absent_room_arn("eu-west-2", "000000000000"),
        absent_room_arn(REGION, "zzzzzzzzzzzz"),
    ];

    for identifier in unknown {
        for operation in ["GetRoom", "DeleteRoom", "UpdateRoom"] {
            let (status, body) = emulator
                .call(operation, &json!({ "identifier": identifier }))
                .await;
            assert_eq!(
                status, 404,
                "case {operation} {identifier:?}: expected HTTP 404, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                "ResourceNotFoundException",
                "case {operation} {identifier:?}: expected ResourceNotFoundException, got {body}"
            );
        }

        let (status, body) = emulator
            .call(
                "CreateChatToken",
                &json!({ "roomIdentifier": identifier, "userId": "alice" }),
            )
            .await;
        assert_eq!(
            status, 404,
            "case CreateChatToken {identifier:?}: expected HTTP 404, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case CreateChatToken {identifier:?}: expected ResourceNotFoundException, got {body}"
        );
    }
}

#[tokio::test]
async fn update_room_applies_only_the_members_the_request_carries() {
    let emulator = Emulator::new();

    // Rows differ in which member is updated, and in the value it is updated to.
    let cases = vec![
        ("name", json!({ "name": "renamed" })),
        ("name to the empty string", json!({ "name": "" })),
        (
            "rate at its lower bound",
            json!({ "maximumMessageRatePerSecond": 1 }),
        ),
        (
            "rate at its upper bound",
            json!({ "maximumMessageRatePerSecond": 100 }),
        ),
        ("length", json!({ "maximumMessageLength": 250 })),
        (
            "message review handler",
            json!({
                "messageReviewHandler": {
                    "uri": format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:updated"),
                    "fallbackResult": "ALLOW"
                }
            }),
        ),
        (
            "logging configurations",
            json!({
                "loggingConfigurationIdentifiers": [
                    format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:logging-configuration/upd123UPD456")
                ]
            }),
        ),
        (
            "every updatable member at once",
            json!({
                "name": "all-updated",
                "maximumMessageRatePerSecond": 42,
                "maximumMessageLength": 99,
                "messageReviewHandler": { "uri": format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:all"), "fallbackResult": "DENY" },
                "loggingConfigurationIdentifiers": []
            }),
        ),
        ("no updatable member at all", json!({})),
    ];

    for (case, patch) in cases {
        let created = emulator
            .create_room(&json!({
                "name": "before",
                "maximumMessageRatePerSecond": 5,
                "maximumMessageLength": 60,
                "tags": { "keep": "me" }
            }))
            .await;
        let arn = str_field(&created, "arn");

        let mut request = patch.clone();
        request["identifier"] = json!(arn);
        let (status, updated) = emulator.call("UpdateRoom", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateRoom must answer 200, got {status} {updated}"
        );

        for member in [
            "name",
            "maximumMessageRatePerSecond",
            "maximumMessageLength",
            "messageReviewHandler",
            "loggingConfigurationIdentifiers",
        ] {
            let expected = patch.get(member).or_else(|| created.get(member));
            assert_eq!(
                updated.get(member),
                expected,
                "case {case:?}: expected {member} {expected:?}, got {updated}"
            );
        }

        // Identity, creation time and tags are not the update's business.
        for member in ["arn", "id", "createTime", "tags"] {
            assert_eq!(
                updated.get(member),
                created.get(member),
                "case {case:?}: {member} must survive an update unchanged, got {updated}"
            );
        }
        assert!(
            seconds(&updated, "updateTime") >= seconds(&created, "createTime"),
            "case {case:?}: updateTime must be bumped to the time of the update, got {updated}"
        );

        // The mutation is in the STORE, not only in the response.
        let (status, fetched) = emulator
            .call("GetRoom", &json!({ "identifier": arn }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetRoom after an update must answer 200, got {fetched}"
        );
        assert_eq!(
            fetched, updated,
            "case {case:?}: expected GetRoom to observe {updated}, got {fetched}"
        );
    }
}

#[tokio::test]
async fn list_rooms_pages_cover_every_room_exactly_once() {
    let emulator = Emulator::new();

    let mut expected = BTreeSet::new();
    for index in 0..7 {
        let created = emulator
            .create_room(&json!({ "name": format!("room-{index}") }))
            .await;
        expected.insert(str_field(&created, "id"));
    }

    // Exhaustive over the bounded space: every page size from one room per page to more
    // than the whole store, plus the default page size. The invariant is that following
    // nextToken to the end yields each room exactly once.
    let page_sizes: Vec<Option<i64>> = (1..=8).map(Some).chain(std::iter::once(None)).collect();
    for page_size in page_sizes {
        let mut seen: Vec<String> = Vec::new();
        let mut next_token: Option<String> = None;
        let mut pages = 0;

        loop {
            let mut request = json!({});
            if let Some(size) = page_size {
                request["maxResults"] = json!(size);
            }
            if let Some(token) = &next_token {
                request["nextToken"] = json!(token);
            }
            let (status, body) = emulator.call("ListRooms", &request).await;
            assert_eq!(
                status, 200,
                "case maxResults={page_size:?}: ListRooms must answer 200, got {status} {body}"
            );
            let rooms = body
                .get("rooms")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("case maxResults={page_size:?}: rooms missing: {body}"))
                .clone();
            if let Some(size) = page_size {
                assert!(
                    i64::try_from(rooms.len()).unwrap_or(i64::MAX) <= size,
                    "case maxResults={page_size:?}: a page may not exceed maxResults, got {body}"
                );
            }
            for room in &rooms {
                seen.push(str_field(room, "id"));
            }
            next_token = body
                .get("nextToken")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            pages += 1;
            assert!(
                pages <= 20,
                "case maxResults={page_size:?}: pagination did not terminate"
            );
            if next_token.is_none() {
                break;
            }
        }

        let unique: BTreeSet<String> = seen.iter().cloned().collect();
        assert_eq!(
            unique.len(),
            seen.len(),
            "case maxResults={page_size:?}: a room was returned twice: {seen:?}"
        );
        assert_eq!(
            unique, expected,
            "case maxResults={page_size:?}: expected every room exactly once, got {seen:?}"
        );
    }
}

#[tokio::test]
async fn list_rooms_reports_the_modelled_order_and_an_empty_list_when_nothing_matches() {
    let emulator = Emulator::new();

    let (status, body) = emulator.call("ListRooms", &json!({})).await;
    assert_eq!(status, 200, "ListRooms on an empty store must answer 200");
    assert_eq!(
        body.get("rooms"),
        Some(&json!([])),
        "rooms is required, so an empty store answers an empty list, got {body}"
    );
    assert_eq!(
        body.get("nextToken"),
        None,
        "no token when there is nothing to resume from, got {body}"
    );

    let mut arns = Vec::new();
    for index in 0..4 {
        let created = emulator
            .create_room(&json!({ "name": format!("ordered-{index}") }))
            .await;
        arns.push(str_field(&created, "arn"));
    }
    // Touch the rooms in a known order, so the expected order is not the creation order:
    // the model documents "Results are sorted in descending order of updateTime".
    for arn in [&arns[1], &arns[3], &arns[0], &arns[2]] {
        let (status, _) = emulator
            .call("UpdateRoom", &json!({ "identifier": arn, "name": "touched" }))
            .await;
        assert_eq!(status, 200, "UpdateRoom {arn} must answer 200");
    }

    let (status, body) = emulator.call("ListRooms", &json!({})).await;
    assert_eq!(status, 200, "ListRooms must answer 200, got {body}");
    let rooms = body
        .get("rooms")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("rooms missing from {body}"));
    let times: Vec<i64> = rooms.iter().map(|room| seconds(room, "updateTime")).collect();
    let mut descending = times.clone();
    descending.sort_by(|a, b| b.cmp(a));
    assert_eq!(
        times, descending,
        "expected updateTime descending, got {times:?}"
    );
}

#[tokio::test]
async fn list_rooms_narrows_on_each_filter_the_request_carries() {
    let emulator = Emulator::new();

    let handler_uri = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:reviewer");
    let other_handler_uri = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:other");
    let logging = format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:logging-configuration/log123LOG456");
    let other_logging =
        format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:logging-configuration/log789LOG012");

    let wanted = emulator
        .create_room(&json!({
            "name": "wanted",
            "messageReviewHandler": { "uri": handler_uri, "fallbackResult": "ALLOW" },
            "loggingConfigurationIdentifiers": [logging]
        }))
        .await;
    let wanted_id = str_field(&wanted, "id");
    emulator
        .create_room(&json!({
            "name": "unwanted",
            "messageReviewHandler": { "uri": other_handler_uri, "fallbackResult": "ALLOW" },
            "loggingConfigurationIdentifiers": [other_logging]
        }))
        .await;
    emulator.create_room(&json!({})).await;

    // One row per filter the model declares, each matching exactly the one room.
    let cases = vec![
        ("name", json!({ "name": "wanted" })),
        (
            "messageReviewHandlerUri",
            json!({ "messageReviewHandlerUri": handler_uri }),
        ),
        (
            "loggingConfigurationIdentifier",
            json!({ "loggingConfigurationIdentifier": logging }),
        ),
        (
            "every filter at once",
            json!({
                "name": "wanted",
                "messageReviewHandlerUri": handler_uri,
                "loggingConfigurationIdentifier": logging
            }),
        ),
    ];

    for (case, request) in cases {
        let (status, body) = emulator.call("ListRooms", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListRooms must answer 200, got {status} {body}"
        );
        let ids: Vec<String> = body
            .get("rooms")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: rooms missing from {body}"))
            .iter()
            .map(|room| str_field(room, "id"))
            .collect();
        assert_eq!(
            ids,
            vec![wanted_id.clone()],
            "case {case:?}: expected only the matching room, got {body}"
        );
    }

    // A filter that matches nothing answers the empty list, not every room.
    let (status, body) = emulator
        .call("ListRooms", &json!({ "name": "no-such-room" }))
        .await;
    assert_eq!(status, 200, "a filter matching nothing still answers 200");
    assert_eq!(
        body.get("rooms"),
        Some(&json!([])),
        "a filter matching nothing answers an empty list, got {body}"
    );
}

#[tokio::test]
async fn list_rooms_refuses_a_next_token_it_never_issued() {
    let emulator = Emulator::new();
    emulator.create_room(&json!({ "name": "one" })).await;

    // Rows differ in how the token is wrong: not hex, hex but not a position, and a
    // plausible-looking plaintext.
    for token in ["not-a-token", "zz", "6162", "abc123ABC456"] {
        let (status, body) = emulator
            .call("ListRooms", &json!({ "nextToken": token }))
            .await;
        assert_eq!(
            status, 400,
            "case {token:?}: expected HTTP 400, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {token:?}: expected ValidationException, got {body}"
        );
    }
}

#[tokio::test]
async fn create_chat_token_mints_a_unique_token_with_the_modelled_expirations() {
    let emulator = Emulator::new();
    let room = emulator.create_room(&json!({ "name": "tokens" })).await;
    let arn = str_field(&room, "arn");

    // Rows differ in session duration (both published bounds, a middle value, and the
    // documented default when the member is absent) and in the capabilities requested.
    let cases: Vec<(&str, Value, i64)> = vec![
        ("the documented default duration", json!({}), 60),
        ("the lower bound", json!({ "sessionDurationInMinutes": 1 }), 1),
        (
            "a middle value",
            json!({ "sessionDurationInMinutes": 90 }),
            90,
        ),
        (
            "the upper bound",
            json!({ "sessionDurationInMinutes": 180 }),
            180,
        ),
        (
            "every modelled capability",
            json!({ "capabilities": CAPABILITIES }),
            60,
        ),
        (
            "one capability and attributes",
            json!({
                "capabilities": [CAPABILITIES[CAPABILITIES.len() - 1]],
                "attributes": { "displayName": "Alice" }
            }),
            60,
        ),
    ];

    let mut tokens = BTreeSet::new();
    for (case, extra, expected_minutes) in cases {
        let mut request = extra.clone();
        request["roomIdentifier"] = json!(arn);
        request["userId"] = json!("alice");

        let before = now_secs();
        let (status, body) = emulator.call("CreateChatToken", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateChatToken must answer 200, got {status} {body}"
        );

        let token = str_field(&body, "token");
        assert!(!token.is_empty(), "case {case:?}: the token must not be empty");
        assert!(
            tokens.insert(token.clone()),
            "case {case:?}: token {token} was issued twice"
        );

        let token_expiry = seconds(&body, "tokenExpirationTime");
        let session_expiry = seconds(&body, "sessionExpirationTime");
        assert!(
            token_expiry > before,
            "case {case:?}: tokenExpirationTime {token_expiry} must be in the future"
        );
        let session_seconds = session_expiry - before;
        let expected_seconds = expected_minutes * 60;
        assert!(
            (session_seconds - expected_seconds).abs() <= 5,
            "case {case:?}: expected a session of about {expected_seconds}s, got {session_seconds}s"
        );
    }

    // Two identical calls: the token is minted per call, never a constant.
    let request = json!({ "roomIdentifier": arn, "userId": "alice" });
    let (_, first) = emulator.call("CreateChatToken", &request).await;
    let (_, second) = emulator.call("CreateChatToken", &request).await;
    assert_ne!(
        str_field(&first, "token"),
        str_field(&second, "token"),
        "two identical calls must not answer the same token"
    );
}

#[tokio::test]
async fn create_chat_token_accepts_every_modelled_capability_and_refuses_anything_else() {
    let emulator = Emulator::new();
    let room = emulator.create_room(&json!({ "name": "capabilities" })).await;
    let arn = str_field(&room, "arn");

    // The catalog comes from the service crate's generated `CHAT_TOKEN_CAPABILITY_VALUES`,
    // i.e. the model's own `ChatTokenCapability` enum.
    for capability in CAPABILITIES {
        let (status, body) = emulator
            .call(
                "CreateChatToken",
                &json!({
                    "roomIdentifier": arn,
                    "userId": "moderator",
                    "capabilities": [capability]
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {capability:?}: a modelled capability is accepted, got {status} {body}"
        );
    }

    for capability in ["send_message", "BAN_USER", ""] {
        let (status, body) = emulator
            .call(
                "CreateChatToken",
                &json!({
                    "roomIdentifier": arn,
                    "userId": "moderator",
                    "capabilities": [capability]
                }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {capability:?}: expected HTTP 400, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {capability:?}: expected ValidationException, got {body}"
        );
    }
}

#[tokio::test]
async fn delete_room_removes_the_room_from_every_later_read() {
    // Rows differ in how many rooms share the store, so a delete is shown to remove one
    // room and leave the rest.
    for room_count in 1..=3 {
        let emulator = Emulator::new();
        let mut arns = Vec::new();
        for index in 0..room_count {
            let created = emulator
                .create_room(&json!({ "name": format!("room-{index}") }))
                .await;
            arns.push(str_field(&created, "arn"));
        }
        let doomed = arns.remove(0);

        let (status, body) = emulator
            .call("DeleteRoom", &json!({ "identifier": doomed }))
            .await;
        assert_eq!(
            status, 204,
            "case {room_count} rooms: DeleteRoom answers the modelled 204, got {status} {body}"
        );
        assert_eq!(
            body,
            Value::Null,
            "case {room_count} rooms: a 204 carries no body, got {body}"
        );

        let (status, body) = emulator
            .call("GetRoom", &json!({ "identifier": doomed }))
            .await;
        assert_eq!(
            status, 404,
            "case {room_count} rooms: GetRoom after a delete is 404, got {status} {body}"
        );

        let (status, body) = emulator
            .call("DeleteRoom", &json!({ "identifier": doomed }))
            .await;
        assert_eq!(
            status, 404,
            "case {room_count} rooms: deleting twice is 404, got {status} {body}"
        );

        let (status, body) = emulator
            .call(
                "CreateChatToken",
                &json!({ "roomIdentifier": doomed, "userId": "alice" }),
            )
            .await;
        assert_eq!(
            status, 404,
            "case {room_count} rooms: a token cannot be minted for a deleted room, got {status} {body}"
        );

        let (status, listed) = emulator.call("ListRooms", &json!({})).await;
        assert_eq!(status, 200, "case {room_count} rooms: ListRooms must answer 200");
        let remaining: Vec<String> = listed
            .get("rooms")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("rooms missing from {listed}"))
            .iter()
            .map(|room| str_field(room, "arn"))
            .collect();
        assert!(
            !remaining.contains(&doomed),
            "case {room_count} rooms: ListRooms still reports the deleted room: {remaining:?}"
        );
        for survivor in &arns {
            assert!(
                remaining.contains(survivor),
                "case {room_count} rooms: ListRooms dropped {survivor}: {remaining:?}"
            );
        }
    }
}

#[tokio::test]
async fn create_room_is_refused_once_the_store_holds_the_region_quota() {
    let emulator = Emulator::new();

    // Fill the shared store to the quota through the state the handlers read, so the
    // refusal is exercised over the wire without 50,000 HTTP creates.
    {
        let state = emulator.engine.state::<ChatState>();
        let mut store = state.lock();
        let now = SystemTime::now();
        for index in 0..ROOMS_PER_REGION {
            let id = format!("{index:012}");
            store.rooms.insert(
                id.clone(),
                Room {
                    arn: format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:room/{id}"),
                    id,
                    name: None,
                    create_time: now,
                    update_time: now,
                    maximum_message_rate_per_second: 10,
                    maximum_message_length: 500,
                    message_review_handler: None,
                    logging_configuration_identifiers: Vec::new(),
                    tags: BTreeMap::new(),
                },
            );
        }
    }

    // Rows differ in the request shape: the quota is about the store, not the request.
    for (case, request) in [
        ("an empty request", json!({})),
        ("a named room", json!({ "name": "over-quota" })),
    ] {
        let (status, body) = emulator.call("CreateRoom", &request).await;
        assert_eq!(
            status, 402,
            "case {case:?}: expected the modelled HTTP 402, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ServiceQuotaExceededException",
            "case {case:?}: expected ServiceQuotaExceededException, got {body}"
        );
    }

    // One delete frees exactly one room's worth of quota, and the next create succeeds.
    let (status, _) = emulator
        .call(
            "DeleteRoom",
            &json!({ "identifier": format!("arn:aws:ivschat:{REGION}:{ACCOUNT}:room/000000000000") }),
        )
        .await;
    assert_eq!(status, 204, "deleting a room under quota must answer 204");
    let (status, body) = emulator.call("CreateRoom", &json!({})).await;
    assert_eq!(
        status, 200,
        "a create under the quota must succeed again, got {status} {body}"
    );
}

#[tokio::test]
async fn reading_a_room_does_not_change_what_a_later_caller_sees() {
    let emulator = Emulator::new();
    let created = emulator
        .create_room(&json!({ "name": "read-only", "maximumMessageLength": 123 }))
        .await;
    let arn = str_field(&created, "arn");

    // Rows differ in the reporting call made in between; none of them may write.
    let (_, baseline) = emulator.call("GetRoom", &json!({ "identifier": arn })).await;
    for case in ["GetRoom", "ListRooms"] {
        let request = if case == "GetRoom" {
            json!({ "identifier": arn })
        } else {
            json!({})
        };
        let (status, body) = emulator.call(case, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a reporting call must answer 200, got {status} {body}"
        );
        let (_, after) = emulator.call("GetRoom", &json!({ "identifier": arn })).await;
        assert_eq!(
            after, baseline,
            "case {case:?}: a read changed the stored room: expected {baseline}, got {after}"
        );
    }
}

/// Whether `token` is rendered the way this service renders an issued chat token: the
/// `.`-separated parts of an encrypted token's compact serialization, each part in the
/// URL-safe base64 alphabet without padding, which is what a value carried verbatim in the
/// chat connection's URL query has to be.
fn is_compact_serialization(token: &str) -> bool {
    let parts: Vec<&str> = token.split('.').collect();
    parts.len() > 1
        && parts.iter().all(|part| {
            part.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
}

/// `time` as whole seconds since the Unix epoch, so a sealed instant can be compared with
/// the ISO 8601 timestamp the response reported it as.
fn epoch_secs(time: SystemTime) -> i64 {
    i64::try_from(
        time.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs(),
    )
    .unwrap_or(i64::MAX)
}

/// The capability values a request asked for, in the order it listed them.
fn requested_list(request: &Value, member: &str) -> Vec<String> {
    request
        .get(member)
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .map(|value| value.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The attributes a request asked to encode into the token.
fn requested_map(request: &Value, member: &str) -> BTreeMap<String, String> {
    request
        .get(member)
        .and_then(Value::as_object)
        .map(|members| {
            members
                .iter()
                .map(|(key, value)| (key.clone(), value.as_str().unwrap_or_default().to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// THE RULE UNDER TEST: `CreateChatToken` "creates an encrypted token", answers it as "the
/// issued client token, encrypted" and encodes the session's attributes into it, so the
/// value is the session sealed under a key the service holds — opaque, high-entropy material
/// whose size follows the claims it carries, never a fixed-width rendering of anything the
/// store counted.
#[tokio::test]
async fn create_chat_token_issues_encrypted_material_carrying_the_session() {
    let emulator = Emulator::new();
    let room = emulator.create_room(&json!({ "name": "token-form" })).await;
    let arn = str_field(&room, "arn");
    let room_id = str_field(&room, "id");

    // Rows differ in what the session carries — the user id's length, how many capabilities
    // and the number and size of the attributes — which is what the value's size follows.
    let cases: Vec<(&str, Value)> = vec![
        (
            "no capabilities and no attributes",
            json!({ "userId": "alice" }),
        ),
        (
            "one capability",
            json!({ "userId": "bob", "capabilities": [CAPABILITIES[0]] }),
        ),
        (
            "every modelled capability",
            json!({ "userId": "carol", "capabilities": CAPABILITIES }),
        ),
        (
            "several attributes",
            json!({
                "userId": "dave",
                "attributes": {
                    "displayName": "Dave",
                    "icon": "https://example.test/avatar.png",
                    "badge": "moderator"
                }
            }),
        ),
        (
            "a long user id and a long attribute value",
            json!({
                "userId": "u".repeat(128),
                "capabilities": [CAPABILITIES[CAPABILITIES.len() - 1]],
                "attributes": { "bio": "x".repeat(600) }
            }),
        ),
    ];

    let mut widths = BTreeSet::new();
    let mut issued = BTreeSet::new();
    for (case, extra) in cases {
        let mut request = extra.clone();
        request["roomIdentifier"] = json!(arn);
        let (status, body) = emulator.call("CreateChatToken", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateChatToken must answer 200, got {status} {body}"
        );

        let token = str_field(&body, "token");
        assert!(
            token.len() >= CHAT_TOKEN_MIN_LENGTH,
            "case {case:?}: expected at least {CHAT_TOKEN_MIN_LENGTH} characters of encrypted \
             material, got {} in {token}",
            token.len()
        );
        assert!(
            is_compact_serialization(&token),
            "case {case:?}: expected the URL-safe, '.'-separated rendering, got {token}"
        );
        let distinct: BTreeSet<char> = token.chars().collect();
        assert!(
            distinct.len() >= 24,
            "case {case:?}: expected high-entropy material, got {} distinct characters in \
             {token}",
            distinct.len()
        );
        assert!(
            issued.insert(token.clone()),
            "case {case:?}: token {token} was issued twice"
        );
        widths.insert(token.len());

        // The value IS the session: what the service sealed into it is exactly what the
        // request asked for, which no digest and no counter rendering could carry.
        let claims = chat_token_claims(&token).unwrap_or_else(|| {
            panic!("case {case:?}: the issued token must decrypt to its session, got {token}")
        });
        assert_eq!(
            claims.room_id, room_id,
            "case {case:?}: expected the room {room_id} sealed in, got {:?}",
            claims.room_id
        );
        let expected_user = str_field(&request, "userId");
        assert_eq!(
            claims.user_id, expected_user,
            "case {case:?}: expected the user {expected_user} sealed in, got {:?}",
            claims.user_id
        );
        let expected_capabilities = requested_list(&request, "capabilities");
        assert_eq!(
            claims.capabilities, expected_capabilities,
            "case {case:?}: expected {expected_capabilities:?} sealed in, got {:?}",
            claims.capabilities
        );
        let expected_attributes = requested_map(&request, "attributes");
        assert_eq!(
            claims.attributes, expected_attributes,
            "case {case:?}: expected {expected_attributes:?} sealed in, got {:?}",
            claims.attributes
        );
        let reported_token_expiry = seconds(&body, "tokenExpirationTime");
        assert_eq!(
            epoch_secs(claims.token_expiration_time),
            reported_token_expiry,
            "case {case:?}: the sealed token expiry must be the one reported"
        );
        let reported_session_expiry = seconds(&body, "sessionExpirationTime");
        assert_eq!(
            epoch_secs(claims.session_expiration_time),
            reported_session_expiry,
            "case {case:?}: the sealed session expiry must be the one reported"
        );

        // And the store holds the record under exactly the value the response carried.
        {
            let state = emulator.engine.state::<ChatState>();
            let store = state.lock();
            let stored = store
                .chat_tokens
                .get(&token)
                .unwrap_or_else(|| panic!("case {case:?}: the store must hold token {token}"));
            assert_eq!(
                stored.session, claims,
                "case {case:?}: the stored session must be the sealed one, got {:?}",
                stored.session
            );
        }
    }

    assert!(
        widths.len() > 1,
        "case the table as a whole: a token's size must follow the claims it carries, got one \
         width for every session: {widths:?}"
    );
}

/// THE RULE UNDER TEST, second half: nothing about an issued token's material follows from
/// the ones issued before it, so the material of two tokens for one identical request
/// differs from its very first characters — which a rendering of a monotonic counter cannot
/// do.
#[tokio::test]
async fn consecutive_chat_tokens_are_unpredictable_from_one_another() {
    let emulator = Emulator::new();
    let room = emulator.create_room(&json!({ "name": "token-entropy" })).await;
    let arn = str_field(&room, "arn");

    // Rows: the SAME request repeated, which is the case a value derived from the request or
    // from a mint counter could not tell apart.
    let request = json!({ "roomIdentifier": arn, "userId": "alice" });
    let mut previous: Option<String> = None;
    for mint in 0..6 {
        let (status, body) = emulator.call("CreateChatToken", &request).await;
        assert_eq!(
            status, 200,
            "case mint {mint}: CreateChatToken must answer 200, got {status} {body}"
        );
        let token = str_field(&body, "token");
        if let Some(earlier) = previous.replace(token.clone()) {
            assert_ne!(
                earlier, token,
                "case mint {mint}: two identical calls must not answer the same token"
            );
            // The header and the claim set's own member name are the same for every token;
            // what carries material is the sealed session inside the claim set, and that must
            // differ from its first characters.
            let shared = sealed_session(&earlier)
                .chars()
                .zip(sealed_session(&token).chars())
                .take_while(|(left, right)| left == right)
                .count();
            assert!(
                shared < 8,
                "case mint {mint}: expected tokens whose sealed material differs from its \
                 first characters, got {shared} shared leading characters between {earlier} \
                 and {token}"
            );
            assert_eq!(
                earlier.len(),
                token.len(),
                "case mint {mint}: one session's claims must seal to one size"
            );
        }
    }
}

/// How many `.`-separated parts the compact serialization of the issued token has: the
/// header, the claim set and the signature — the three-part compact form clients of a token
/// split on `.` (RFC 7515 §3.1, RFC 7519 §3 state that form; the operation's own
/// documentation is what makes the token one a participant carries in the chat connection's
/// URL).
const COMPACT_SERIALIZATION_PARTS: usize = 3;

/// The sealed material an issued token carries: the longest string in its claim set — the
/// claim the session is sealed into, which is an order of magnitude longer than any other —
/// read back with the same base64url coder the service rendered it through.
fn sealed_session(token: &str) -> String {
    let part = token.split('.').nth(1).unwrap_or_default();
    let decoded = service_common::jwt::decode_base64url(part).unwrap_or_default();
    let claim_set: Value = serde_json::from_slice(&decoded).unwrap_or(Value::Null);
    claim_set
        .as_object()
        .map(|members| {
            members
                .values()
                .filter_map(Value::as_str)
                .max_by_key(|value| value.len())
                .unwrap_or_default()
                .to_string()
        })
        .unwrap_or_default()
}

/// Whether every byte of `value` is one a URI carries with no escaping at all — the
/// unreserved set `ALPHA / DIGIT / "-" / "." / "_" / "~"` of RFC 3986 §2.3.
fn needs_no_url_escaping(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~'))
}

/// THE RULE UNDER TEST: the token `CreateChatToken` issues is the value a participant
/// carries verbatim as the `token` query parameter of the WebSocket chat connection it
/// "establish[es] ... to a room", and clients read such a token by splitting it on `.`, so
/// the issued value is the compact serialization of an encrypted token — `.`-separated
/// parts, each in the URL-safe base64 alphabet with no padding — and therefore contains no
/// character a URL query would have to escape, whatever the session it carries.
#[tokio::test]
async fn an_issued_chat_token_is_url_safe_and_segmented_whatever_it_carries() {
    let emulator = Emulator::new();
    let room = emulator
        .create_room(&json!({ "name": "token-rendering" }))
        .await;
    let arn = str_field(&room, "arn");

    // Rows differ along what the sealed material follows — the session's duration, how many
    // capabilities, and the number, size and BYTES of the attributes, including values whose
    // own characters are the ones a standard-alphabet rendering would leak.
    let cases: Vec<(&str, Value)> = vec![
        ("the smallest session", json!({ "userId": "a" })),
        (
            "every modelled capability",
            json!({ "userId": "bob", "capabilities": CAPABILITIES }),
        ),
        (
            "the shortest session duration",
            json!({ "userId": "carol", "sessionDurationInMinutes": 1 }),
        ),
        (
            "attributes whose own values are not URL-safe",
            json!({
                "userId": "dave",
                "attributes": { "sig": "a+b/c=", "note": "x y&z?#", "emoji": "héllo ☃" }
            }),
        ),
        (
            "a long user id and a long attribute value",
            json!({
                "userId": "u".repeat(128),
                "capabilities": [CAPABILITIES[CAPABILITIES.len() - 1]],
                "attributes": { "bio": "x".repeat(900) }
            }),
        ),
    ];

    let mut headers = BTreeSet::new();
    for (case, extra) in cases {
        let mut request = extra.clone();
        request["roomIdentifier"] = json!(arn);
        let (status, body) = emulator.call("CreateChatToken", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateChatToken must answer 200, got {status} {body}"
        );
        let token = str_field(&body, "token");

        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(
            parts.len(),
            COMPACT_SERIALIZATION_PARTS,
            "case {case:?}: expected {COMPACT_SERIALIZATION_PARTS} '.'-separated parts, got {} \
             in {token}",
            parts.len()
        );
        for (index, part) in parts.iter().enumerate() {
            assert!(
                part.bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
                "case {case:?}: part {index} must be URL-safe base64 without padding, got \
                 {part:?} in {token}"
            );
        }
        assert!(
            needs_no_url_escaping(&token),
            "case {case:?}: the token must carry no character a URL query escapes, got {token}"
        );

        // A client that splits the token reads its header and claim set as JSON, whatever
        // the session it was issued for.
        for (member, part) in [("header", parts[0]), ("claim set", parts[1])] {
            let decoded = service_common::jwt::decode_base64url(part).unwrap_or_else(|| {
                panic!("case {case:?}: the {member} must be base64url, got {part}")
            });
            let document: Value = serde_json::from_slice(&decoded).unwrap_or(Value::Null);
            assert!(
                document.is_object(),
                "case {case:?}: expected the {member} to decode to a JSON object, got {document}"
            );
        }
        // And what it reads there says nothing about the session: the claim set carries the
        // sealed material, not what the request supplied. Checked on an id long enough that
        // finding it in base64 material would not be chance.
        let user = str_field(&request, "userId");
        let claim_set = String::from_utf8(
            service_common::jwt::decode_base64url(parts[1]).unwrap_or_default(),
        )
        .unwrap_or_default();
        if user.len() >= 4 {
            assert!(
                !claim_set.contains(&user),
                "case {case:?}: expected the user id to be readable only by the service, got \
                 it in {claim_set}"
            );
        }

        // What the rule is FOR: the token travels verbatim in the connection's query and
        // comes back out of it byte for byte, so what the participant presents is what the
        // service issued.
        let url = format!("wss://chat.example.test/?token={token}");
        let carried = url
            .split_once("?token=")
            .map(|(_, value)| value.to_string())
            .unwrap_or_default();
        assert_eq!(
            carried, token,
            "case {case:?}: the query parameter must carry the token unchanged, got {carried}"
        );

        // And it is still the session sealed: the rendering changed the characters, not what
        // the service can read back out of them.
        let claims = chat_token_claims(&token).unwrap_or_else(|| {
            panic!("case {case:?}: the issued token must decrypt to its session, got {token}")
        });
        let expected_attributes = requested_map(&request, "attributes");
        assert_eq!(
            claims.attributes, expected_attributes,
            "case {case:?}: expected {expected_attributes:?} sealed in, got {:?}",
            claims.attributes
        );
        assert!(
            token.len() >= CHAT_TOKEN_MIN_LENGTH,
            "case {case:?}: expected at least {CHAT_TOKEN_MIN_LENGTH} characters of encrypted \
             material, got {} in {token}",
            token.len()
        );
        headers.insert(parts[0].to_string());
    }

    // The leading part says how the token is sealed, so every token this service issues
    // carries the same one — a client that reads it is not told something different per call.
    assert_eq!(
        headers.len(),
        1,
        "case the table as a whole: expected one leading part across every session, got \
         {headers:?}"
    );
}

// ===========================================================================
// The calls that act on a LIVE room's participants, messages and events:
// `SendEvent`, `DeleteMessage` and `DisconnectUser`
// ===========================================================================

/// The length the model constrains the `ID` these calls answer with to (`ID`, len 12..12,
/// pattern `^[a-zA-Z0-9]+$`), as the service crate states it.
const OPERATION_ID_LEN: usize =
    service_com_amazonaws_ivschat_amazoninteractivevideoservicechat::state::OPERATION_ID_LEN;

#[tokio::test]
async fn a_call_on_a_live_room_answers_a_generated_identifier() {
    let emulator = Emulator::new();
    let room = emulator.create_room(&json!({ "name": "moderated" })).await;
    let arn = str_field(&room, "arn");

    // Rows differ in the operation, in which optional members they carry and in the values
    // of the ones they do — the name's length, the message id, whether a reason is sent —
    // because what the rule generalises over is the CALL and not one body. The last column
    // is whether the operation's output declares the generated identifier at all.
    let cases: Vec<(&str, &str, Value, bool)> = vec![
        (
            "an event with attributes",
            "SendEvent",
            json!({ "eventName": "app.moderation", "attributes": { "k": "v" } }),
            true,
        ),
        (
            "an event whose name is one character",
            "SendEvent",
            json!({ "eventName": "a" }),
            true,
        ),
        (
            "an event whose name is as long as the member admits",
            "SendEvent",
            json!({ "eventName": "e".repeat(100) }),
            true,
        ),
        (
            "an event with many attributes",
            "SendEvent",
            json!({
                "eventName": "app.state",
                "attributes": { "one": "1", "two": "2", "three": "3" },
            }),
            true,
        ),
        (
            "a message deletion with a reason",
            "DeleteMessage",
            json!({ "id": "ABCDEFGHIJKL", "reason": "moderated" }),
            true,
        ),
        (
            "a message deletion with no reason",
            "DeleteMessage",
            json!({ "id": "000000000000" }),
            true,
        ),
        (
            "a disconnect with a reason",
            "DisconnectUser",
            json!({ "userId": "audit-member", "reason": "moderated" }),
            false,
        ),
        (
            "a disconnect of a one-character user id",
            "DisconnectUser",
            json!({ "userId": "u" }),
            false,
        ),
    ];

    let mut answered_ids: BTreeSet<String> = BTreeSet::new();
    for (case, operation, extra, answers_an_id) in cases {
        let mut request = extra.clone();
        request["roomIdentifier"] = json!(arn);
        let (status, body) = emulator.call(operation, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: {operation} against a live room must answer 200, got {status} {body}"
        );
        if !answers_an_id {
            assert_eq!(
                body.get("id"),
                None,
                "case {case:?}: this operation's output declares no member, got {body}"
            );
            continue;
        }
        let id = str_field(&body, "id");
        assert_eq!(
            (id.chars().count(), id.chars().all(char::is_alphanumeric)),
            (OPERATION_ID_LEN, true),
            "case {case:?}: expected {OPERATION_ID_LEN} characters of ^[a-zA-Z0-9]+$, got {id:?}"
        );
        assert!(
            answered_ids.insert(id.clone()),
            "case {case:?}: every call answers an identifier of its own, got the \
             already-answered {id:?}"
        );
    }

    // What these calls do NOT do: they are addressed by the room and leave the account's
    // record of it exactly as it was, so a read after them answers what the create did.
    let (status, read_back) = emulator.call("GetRoom", &json!({ "identifier": arn })).await;
    assert_eq!(
        status, 200,
        "case the room after the calls: GetRoom must answer 200, got {status} {read_back}"
    );
    assert_eq!(
        str_field(&read_back, "name"),
        "moderated",
        "case the room after the calls: expected the room unchanged, got {read_back}"
    );
}

#[tokio::test]
async fn a_call_on_a_room_the_account_does_not_hold_is_refused_as_not_found() {
    let emulator = Emulator::new();
    // A live room exists, so the refusal is about the identifier and not about an empty
    // store; and one that was created and then deleted, so a room can also STOP being held.
    emulator.create_room(&json!({ "name": "present" })).await;
    let deleted = str_field(
        &emulator.create_room(&json!({ "name": "deleted" })).await,
        "arn",
    );
    let (status, body) = emulator
        .call("DeleteRoom", &json!({ "identifier": deleted }))
        .await;
    assert_eq!(
        status, 204,
        "DeleteRoom must answer 204 No Content, got {status} {body}"
    );

    // Rows differ in the region and the id the ARN names, and in whether the room never
    // existed or was deleted.
    let unknown = [
        absent_room_arn(REGION, "abc123ABC456"),
        absent_room_arn("eu-west-2", "000000000000"),
        deleted.clone(),
    ];
    // One row per operation, each carrying the members its model requires beside the room.
    let calls: Vec<(&str, Value)> = vec![
        ("SendEvent", json!({ "eventName": "app.moderation" })),
        ("DeleteMessage", json!({ "id": "ABCDEFGHIJKL" })),
        ("DisconnectUser", json!({ "userId": "audit-member" })),
    ];

    for identifier in unknown {
        for (operation, extra) in &calls {
            let mut request = extra.clone();
            request["roomIdentifier"] = json!(identifier);
            let (status, body) = emulator.call(operation, &request).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (404, "ResourceNotFoundException"),
                "case {operation} {identifier:?}: expected 404 ResourceNotFoundException, got \
                 {status} {body}"
            );
            assert_eq!(
                body.get("message").and_then(Value::as_str),
                Some(format!("Resource: {identifier} not found").as_str()),
                "case {operation} {identifier:?}: the refusal names the identifier the caller \
                 sent, got {body}"
            );
            assert_eq!(
                (
                    body.get("resourceId").and_then(Value::as_str),
                    body.get("resourceType").and_then(Value::as_str),
                ),
                (Some(identifier.as_str()), Some("ROOM")),
                "case {operation} {identifier:?}: the refusal carries the modelled members, \
                 got {body}"
            );
        }
    }
}
