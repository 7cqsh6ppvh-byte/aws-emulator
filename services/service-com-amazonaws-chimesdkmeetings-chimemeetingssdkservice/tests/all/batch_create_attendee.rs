// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of `BatchCreateAttendee`.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! `POST /meetings/{MeetingId}/attendees?operation=batch-create` signed for the `chime`
//! signing name — so what is asserted is what an AWS SDK client would see, not an internal
//! return value.
//!
//! The rule under test: ONE call adds every attendee the request lists to the meeting it
//! names and PERSISTS each of them, minting that attendee's own `AttendeeId` and
//! `JoinToken`, so each record the call returns reads back through `GetAttendee` and
//! `ListAttendees`; an item the MEETING refuses — a capability set its features forbid — is
//! reported in the modelled `Errors` list naming the `ExternalUserId` the caller sent,
//! instead of failing the call or the other items; a request that would take the meeting
//! past its attendees-per-meeting ceiling is refused AS A WHOLE with the modelled
//! `LimitExceededException` and creates nobody, because that ceiling limits the meeting and
//! not an item; anything the REQUEST itself got wrong (a documented rule on an item's
//! `ExternalUserId`, a list naming one attendee twice) likewise refuses the whole call and
//! creates nobody, which the sibling suites pin; and a `MeetingId` naming no meeting fails
//! the whole call with `NotFoundException`, creating nothing.
//!
//! The table spans the class the rule generalises over: how many items the request carries
//! (1, 3, and the modelled maximum of 100), whether each item names its own capabilities
//! or takes the meeting's documented defaults, how many attendees the meeting already
//! holds when the batch arrives, and which items the meeting's own `MeetingFeatures`
//! admit.
//!
//! The last suite below pins the per-item half of that rule: EVERY item carrying a
//! capability set is judged against the meeting's features, so one call's items get their
//! own answers whatever the identities they name — including an identity the meeting
//! already holds an attendee for, whose stored attendee is answered unchanged when the set
//! is admissible and refused in `Errors` when it is not.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_chimesdkmeetings_chimemeetingssdkservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::capability_refusal_message::{capability_set, expected_refusal};

/// A SigV4 `Authorization` header whose credential scope names the `chime` signing name
/// this service publishes (`OPERATIONS.md`, `## Wire protocol`). The scope is how the
/// router picks the claiming service; the signature itself is never checked here, since
/// the harness turns request authentication off.
const SIGNED_FOR_CHIME: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTCHIME/20260101/us-east-1/chime/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// The modelled maximum length of `BatchCreateAttendeeRequest$Attendees`
/// (`smithy_query(query="operation",operation="BatchCreateAttendee",
/// model_path="services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/smithy-model/com-amazonaws-chimesdkmeetings-chimemeetingssdkservice.json")`
/// -> `Attendees` `@length(1..100)`).
const MAX_ITEMS_PER_REQUEST: usize = 100;

/// The modelled bounds of `JoinTokenString` (`smithy_query(query="shape",
/// shape="JoinTokenString")` -> `@length(min: 2, max: 2048)`).
const JOIN_TOKEN_LENGTH: (usize, usize) = (2, 2048);

/// How many `ListAttendees` pages a read-back walks before the walk is called broken: a
/// generous bound on a listing of at most the attendee ceiling, so the loop ends even if a
/// token stops advancing.
const MAX_PAGES_WALKED: usize = 16;

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    body: Value,
}

impl Reply {
    /// A named member of a success body.
    fn member(&self, name: &str) -> Value {
        self.body
            .get(name)
            .cloned()
            .unwrap_or_else(|| panic!("response has no `{name}` member: {self:?}"))
    }

    /// A named member read as a list.
    fn list(&self, name: &str) -> Vec<Value> {
        match self.member(name) {
            Value::Array(items) => items,
            other => panic!("member `{name}` is not a list: {other:?}"),
        }
    }

    /// The `message` of an error body, whatever casing the wire member carries.
    fn message(&self) -> String {
        self.body
            .get("Message")
            .or_else(|| self.body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("error body carries no message: {self:?}"))
            .to_string()
    }
}

/// The emulator under test: ONE shared engine with this service mounted on it, reached
/// the way the production router reaches it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://meetings-chime.us-east-1.amazonaws.com{path}"))
            .header("authorization", SIGNED_FOR_CHIME)
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let header_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        // restJson1 carries the wire error code in `x-amzn-errortype`; fall back to the
        // body's `__type` so a missing header never reads as "no error code".
        let error_code = header_code.or_else(|| {
            body.get("__type")
                .and_then(Value::as_str)
                .map(|wire| wire.rsplit('#').next().unwrap_or(wire).to_string())
        });
        Reply {
            status,
            error_code,
            body,
        }
    }

    /// The operation under test: `POST /meetings/{MeetingId}/attendees?operation=batch-create`,
    /// the URI the model binds it to.
    async fn batch_create_attendee(&self, meeting_id: &str, items: &Value) -> Reply {
        self.call(
            "POST",
            &format!("/meetings/{meeting_id}/attendees?operation=batch-create"),
            Some(&json!({ "Attendees": items })),
        )
        .await
    }

    async fn create_meeting(&self, request: &Value) -> Reply {
        self.call("POST", "/meetings", Some(request)).await
    }

    async fn create_attendee(&self, meeting_id: &str, external_user_id: &str) -> Reply {
        self.call(
            "POST",
            &format!("/meetings/{meeting_id}/attendees"),
            Some(&json!({ "ExternalUserId": external_user_id })),
        )
        .await
    }

    async fn delete_meeting(&self, meeting_id: &str) -> Reply {
        self.call("DELETE", &format!("/meetings/{meeting_id}"), None)
            .await
    }

    async fn list_attendees(&self, meeting_id: &str) -> Reply {
        self.call(
            "GET",
            &format!("/meetings/{meeting_id}/attendees?MaxResults=100"),
            None,
        )
        .await
    }

    async fn get_attendee(&self, meeting_id: &str, attendee_id: &str) -> Reply {
        self.call(
            "GET",
            &format!("/meetings/{meeting_id}/attendees/{attendee_id}"),
            None,
        )
        .await
    }

    /// Every `ExternalUserId` `meeting_id` holds, read back through `ListAttendees` over
    /// as many pages as the listing takes, so a count is right whatever the page size
    /// bounds one answer to.
    async fn every_attendee(&self, meeting_id: &str, case: &str) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0usize;
        loop {
            pages += 1;
            assert!(
                pages <= MAX_PAGES_WALKED,
                "case {case:?}: ListAttendees did not finish paging after {pages} pages"
            );
            let mut path = format!("/meetings/{meeting_id}/attendees?max-results=100");
            if let Some(next) = &token {
                path.push_str(&format!("&next-token={next}"));
            }
            let reply = self.call("GET", &path, None).await;
            assert_eq!(
                reply.status, 200,
                "case {case:?}: ListAttendees expected 200, got {} with {:?}",
                reply.status, reply.body
            );
            found.extend(external_user_ids(&reply.list("Attendees")));
            match reply.body.get("NextToken").and_then(Value::as_str) {
                Some(next) => token = Some(next.to_string()),
                None => return found,
            }
        }
    }

    /// A meeting to batch into, with the `MeetingFeatures` the case asks for, answering
    /// its minted `MeetingId`.
    async fn meeting(&self, token: &str, region: &str, features: Option<Value>) -> String {
        let mut request = json!({
            "ClientRequestToken": token,
            "MediaRegion": region,
            "ExternalMeetingId": format!("ext-{token}"),
        });
        if let Some(features) = features {
            request["MeetingFeatures"] = features;
        }
        let reply = self.create_meeting(&request).await;
        assert_eq!(
            reply.status, 200,
            "CreateMeeting for {token:?} expected 200, got {} with {:?}",
            reply.status, reply.body
        );
        string_member(&reply.member("Meeting"), "MeetingId")
    }
}

/// Does `candidate` satisfy the modelled `GuidString` pattern
/// `^[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$`?
/// (`smithy_query(query="shape",shape="Attendee")` -> `AttendeeId`.)
fn is_modelled_guid(candidate: &str) -> bool {
    let groups: Vec<&str> = candidate.split('-').collect();
    let widths = [8usize, 4, 4, 4, 12];
    groups.len() == widths.len()
        && groups.iter().zip(widths).all(|(group, width)| {
            group.len() == width && group.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

fn string_member(record: &Value, member: &str) -> String {
    record
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("member `{member}` is not a string in {record:?}"))
        .to_string()
}

/// `n` request items, each with its own `ExternalUserId` and no capabilities.
fn items(prefix: &str, n: usize) -> Value {
    Value::Array(
        (0..n)
            .map(|index| json!({ "ExternalUserId": format!("{prefix}-{index}") }))
            .collect(),
    )
}

/// The `ExternalUserId`s of a list of `Attendee` / `CreateAttendeeError` records, in the
/// order the response carries them.
fn external_user_ids(records: &[Value]) -> Vec<String> {
    records
        .iter()
        .map(|record| string_member(record, "ExternalUserId"))
        .collect()
}

/// One row: the meeting's features, how many attendees it already holds, the request
/// items, and the `ExternalUserId`s the meeting must admit (in request order) versus the
/// ones it must refuse into `Errors`.
struct Case {
    name: &'static str,
    token: &'static str,
    region: &'static str,
    features: Option<Value>,
    /// `ExternalUserId`s created one at a time through `CreateAttendee` BEFORE the batch,
    /// so the batch is seen to extend a meeting that is already populated.
    existing: Vec<&'static str>,
    items: Value,
    created: Vec<String>,
    refused: Vec<String>,
}

/// `BatchCreateAttendee` persists every attendee the meeting admits, reports the rest in
/// `Errors`, and every record it returns reads back through `GetAttendee` / `ListAttendees`.
#[tokio::test]
async fn batch_create_attendee_persists_every_admitted_attendee() {
    let hundred: Vec<String> = (0..MAX_ITEMS_PER_REQUEST)
        .map(|index| format!("user-max-{index}"))
        .collect();

    let cases: Vec<Case> = vec![
        Case {
            name: "a single item, required members only",
            token: "tok-one",
            region: "us-east-1",
            features: None,
            existing: Vec::new(),
            items: items("user-one", 1),
            created: vec!["user-one-0".to_string()],
            refused: Vec::new(),
        },
        Case {
            name: "three items in another Region",
            token: "tok-three",
            region: "eu-west-2",
            features: None,
            existing: Vec::new(),
            items: items("user-three", 3),
            created: vec![
                "user-three-0".to_string(),
                "user-three-1".to_string(),
                "user-three-2".to_string(),
            ],
            refused: Vec::new(),
        },
        Case {
            name: "the modelled maximum of one hundred items",
            token: "tok-max",
            region: "ap-southeast-2",
            features: None,
            existing: Vec::new(),
            items: items("user-max", MAX_ITEMS_PER_REQUEST),
            created: hundred.clone(),
            refused: Vec::new(),
        },
        Case {
            name: "items that name their own capabilities",
            token: "tok-caps",
            region: "us-west-2",
            features: None,
            existing: Vec::new(),
            items: json!([
                {
                    "ExternalUserId": "user-caps-0",
                    "Capabilities": {
                        "Audio": "SendReceive",
                        "Video": "Receive",
                        "Content": "Receive",
                    },
                },
                {
                    "ExternalUserId": "user-caps-1",
                    "Capabilities": { "Audio": "Send", "Video": "None", "Content": "None" },
                },
                { "ExternalUserId": "user-caps-2" },
            ]),
            created: vec![
                "user-caps-0".to_string(),
                "user-caps-1".to_string(),
                "user-caps-2".to_string(),
            ],
            refused: Vec::new(),
        },
        Case {
            name: "a batch into a meeting that already holds attendees",
            token: "tok-existing",
            region: "us-east-2",
            features: None,
            existing: vec!["user-already-a", "user-already-b"],
            items: items("user-added", 3),
            created: vec![
                "user-added-0".to_string(),
                "user-added-1".to_string(),
                "user-added-2".to_string(),
            ],
            refused: Vec::new(),
        },
        Case {
            // `AttendeeCapabilities`: with `Video:MaxResolution:None`, "all API requests
            // that include SendReceive, Send, or Receive for AttendeeCapabilities:Video
            // will be rejected" — per item, not per call, so the item that names no
            // capabilities at all is still created with the meeting's defaults.
            name: "one item whose capabilities the meeting's features forbid",
            token: "tok-forbidden",
            region: "ca-central-1",
            features: Some(json!({ "Video": { "MaxResolution": "None" } })),
            existing: Vec::new(),
            items: json!([
                {
                    "ExternalUserId": "user-forbidden-0",
                    "Capabilities": {
                        "Audio": "SendReceive",
                        "Video": "SendReceive",
                        "Content": "None",
                    },
                },
                { "ExternalUserId": "user-forbidden-1" },
            ]),
            created: vec!["user-forbidden-1".to_string()],
            refused: vec!["user-forbidden-0".to_string()],
        },
        Case {
            // Every item's capabilities are forbidden, so the call still succeeds and
            // creates nothing: a per-item refusal never fails the call.
            name: "every item's capabilities forbidden by the meeting's features",
            token: "tok-all-forbidden",
            region: "eu-central-1",
            features: Some(json!({ "Content": { "MaxResolution": "None" } })),
            existing: Vec::new(),
            items: json!([
                {
                    "ExternalUserId": "user-none-0",
                    "Capabilities": {
                        "Audio": "SendReceive",
                        "Video": "SendReceive",
                        "Content": "Receive",
                    },
                },
                {
                    "ExternalUserId": "user-none-1",
                    "Capabilities": {
                        "Audio": "Send",
                        "Video": "SendReceive",
                        "Content": "Send",
                    },
                },
            ]),
            created: Vec::new(),
            refused: vec!["user-none-0".to_string(), "user-none-1".to_string()],
        },
    ];

    let emulator = Emulator::new();
    let mut minted_attendee_ids = BTreeSet::new();
    let mut minted_join_tokens = BTreeSet::new();

    for case in cases {
        let Case {
            name,
            token,
            region,
            features,
            existing,
            items,
            created,
            refused,
        } = case;

        let meeting_id = emulator.meeting(token, region, features).await;
        let mut already: Vec<String> = Vec::new();
        for external_user_id in existing {
            let reply = emulator.create_attendee(&meeting_id, external_user_id).await;
            assert_eq!(
                reply.status, 200,
                "case {name:?}: CreateAttendee for {external_user_id:?} expected 200, got {} \
                 with {:?}",
                reply.status, reply.body
            );
            already.push(external_user_id.to_string());
        }

        let reply = emulator.batch_create_attendee(&meeting_id, &items).await;
        assert_eq!(
            (reply.status, reply.error_code.as_deref()),
            (200, None),
            "case {name:?}: expected HTTP 200 with no error code, got {} {:?} with {:?}",
            reply.status,
            reply.error_code,
            reply.body
        );

        // The attendees: exactly the items the meeting admits, in request order, each with
        // its own minted id and join token.
        let returned = reply.list("Attendees");
        assert_eq!(
            external_user_ids(&returned),
            created,
            "case {name:?}: expected the admitted items in request order, got {returned:?}"
        );
        for (index, attendee) in returned.iter().enumerate() {
            let attendee_id = string_member(attendee, "AttendeeId");
            assert!(
                is_modelled_guid(&attendee_id),
                "case {name:?} item {index}: expected a GuidString AttendeeId, got \
                 {attendee_id:?}"
            );
            assert!(
                minted_attendee_ids.insert(attendee_id.clone()),
                "case {name:?} item {index}: AttendeeId {attendee_id:?} is not distinct"
            );
            let join_token = string_member(attendee, "JoinToken");
            assert!(
                (JOIN_TOKEN_LENGTH.0..=JOIN_TOKEN_LENGTH.1).contains(&join_token.chars().count()),
                "case {name:?} item {index}: expected a JoinToken inside the modelled \
                 length {JOIN_TOKEN_LENGTH:?}, got one of {} characters",
                join_token.chars().count()
            );
            assert!(
                minted_join_tokens.insert(join_token.clone()),
                "case {name:?} item {index}: JoinToken {join_token:?} is not distinct"
            );
            assert!(
                attendee.get("Capabilities").is_some(),
                "case {name:?} item {index}: an attendee must report its capabilities, got \
                 {attendee:?}"
            );

            // Round trip: the record this call returned is the record a reader reads.
            let read_back = emulator.get_attendee(&meeting_id, &attendee_id).await;
            assert_eq!(
                read_back.status, 200,
                "case {name:?} item {index}: GetAttendee expected 200, got {} with {:?}",
                read_back.status, read_back.body
            );
            assert_eq!(
                &read_back.member("Attendee"),
                attendee,
                "case {name:?} item {index}: GetAttendee must read back the created attendee"
            );
        }

        // The refused items: reported in `Errors`, naming the ExternalUserId sent, with a
        // code and a message — and nothing else is refused.
        let errors = reply.list("Errors");
        assert_eq!(
            external_user_ids(&errors),
            refused,
            "case {name:?}: expected exactly the refused items in Errors, got {errors:?}"
        );
        for (index, error) in errors.iter().enumerate() {
            assert!(
                !string_member(error, "ErrorCode").is_empty(),
                "case {name:?} error {index}: expected an ErrorCode, got {error:?}"
            );
            assert!(
                !string_member(error, "ErrorMessage").is_empty(),
                "case {name:?} error {index}: expected an ErrorMessage, got {error:?}"
            );
        }

        // Round trip: the meeting holds exactly what it held before plus what was created,
        // and no refused item left a trace.
        let listed = emulator.list_attendees(&meeting_id).await;
        assert_eq!(
            listed.status, 200,
            "case {name:?}: ListAttendees expected 200, got {} with {:?}",
            listed.status, listed.body
        );
        let listed_ids: BTreeSet<String> = external_user_ids(&listed.list("Attendees"))
            .into_iter()
            .collect();
        let expected: BTreeSet<String> = already.iter().chain(created.iter()).cloned().collect();
        assert_eq!(
            listed_ids, expected,
            "case {name:?}: ListAttendees must hold exactly the attendees that exist"
        );
    }
}

/// A `MeetingId` that names no meeting fails the WHOLE call with the modelled
/// `NotFoundException`, and creates nothing — whatever the items say.
///
/// The rows differ along WHY the id names no meeting: it never named one here, and it
/// named one that has since been deleted (whose attendees went with it).
#[tokio::test]
async fn a_meeting_id_that_names_no_meeting_is_not_found() {
    let emulator = Emulator::new();

    let unknown = "00000000-0000-4000-8000-000000000000";
    let deleted = emulator.meeting("tok-deleted", "us-east-1", None).await;
    let seeded = emulator.create_attendee(&deleted, "user-doomed").await;
    assert_eq!(
        seeded.status, 200,
        "CreateAttendee before the delete expected 200, got {} with {:?}",
        seeded.status, seeded.body
    );
    let dropped = emulator.delete_meeting(&deleted).await;
    assert_eq!(
        dropped.status, 204,
        "DeleteMeeting expected the modelled 204, got {} with {:?}",
        dropped.status, dropped.body
    );

    // The message of each refusal is the one this service words for that case: an id that
    // named no meeting names itself, an ended meeting reports its outcome.
    let rows: Vec<(&str, &str, String)> = vec![
        (
            "an id that never named a meeting",
            unknown,
            format!("Meeting <{unknown}> not found"),
        ),
        (
            "an id whose meeting has been deleted",
            &deleted,
            "The meeting has ended".to_string(),
        ),
    ];

    for (case, meeting_id, message) in rows {
        let reply = emulator
            .batch_create_attendee(meeting_id, &items("user-absent", 2))
            .await;
        assert_eq!(
            (reply.status, reply.error_code.as_deref()),
            (404, Some("NotFoundException")),
            "case {case:?}: expected 404 NotFoundException, got {} {:?} with {:?}",
            reply.status,
            reply.error_code,
            reply.body
        );
        assert_eq!(
            reply.message(),
            message,
            "case {case:?}: unexpected refusal message"
        );

        // Nothing was created: the meeting is still unreadable.
        let listed = emulator.list_attendees(meeting_id).await;
        assert_eq!(
            listed.status, 404,
            "case {case:?}: ListAttendees expected 404 after the refusal, got {} with {:?}",
            listed.status, listed.body
        );
    }
}

/// One row of the per-item judgement table: the `MeetingFeatures` the meeting is created
/// with, the effective maximum resolutions those features give it — so the expectation is
/// read from the documentation and not from the handler — and the capability set the items
/// of the batch carry.
struct JudgementCase {
    name: &'static str,
    features: Option<Value>,
    /// The meeting's effective `Video`/`Content` `MaxResolution`. The documented defaults
    /// are `HD` for video and `FHD` for content (`VideoFeatures$MaxResolution` /
    /// `ContentFeatures$MaxResolution`, "Defaults to …").
    resolutions: (&'static str, &'static str),
    carried: Value,
}

/// What the documented rules give ONE item of a batch.
#[derive(Clone, Debug)]
enum Outcome {
    /// Reported in `Attendees` as the attendee the meeting ALREADY holds for the identity
    /// the item names: nothing is minted, and the set the item carried is not applied to
    /// it — changing those is `UpdateAttendeeCapabilities`.
    Replayed,
    /// Reported in `Attendees` as an attendee minted for this item.
    Minted,
    /// Reported in `Errors`, with the sentence of the class its set breaks.
    Refused(&'static str),
}

/// A capability set an item carries is judged against the meeting's `MeetingFeatures` for
/// EVERY item that carries one — `AttendeeCapabilities` documents that "all API requests
/// that include `SendReceive`, `Send`, or `Receive` for `AttendeeCapabilities:Video` will
/// be rejected with `ValidationError 400`", and the same sentence for
/// `AttendeeCapabilities:Content` — so an inadmissible item is reported in `Errors` even
/// when the meeting already holds an attendee for the identity it names, while every other
/// item of the same call is served and the stored attendee keeps what it holds.
///
/// The table spans what the rule generalises over: which of the three documented corner
/// cases the set breaks, which capability value breaks it, which `MeetingFeatures` make it
/// inadmissible, sets the same meetings DO admit, whether the identity an item names is
/// fresh or one the meeting already holds (named twice in the one call), whether an item
/// carries a set at all, and where in the request each item sits.
#[tokio::test]
async fn every_item_of_a_batch_is_judged_against_the_meetings_features() {
    let cases: Vec<JudgementCase> = vec![
        JudgementCase {
            name: "a video capability a Video:MaxResolution:None meeting forbids",
            features: Some(json!({ "Video": { "MaxResolution": "None" } })),
            resolutions: ("None", "FHD"),
            carried: capability_set("SendReceive", "SendReceive", "None"),
        },
        JudgementCase {
            name: "a video capability asking only to receive, in the same meeting",
            features: Some(json!({ "Video": { "MaxResolution": "None" } })),
            resolutions: ("None", "FHD"),
            carried: capability_set("None", "Receive", "None"),
        },
        JudgementCase {
            name: "a content capability a Content:MaxResolution:None meeting forbids",
            features: Some(json!({ "Content": { "MaxResolution": "None" } })),
            resolutions: ("HD", "None"),
            carried: capability_set("Send", "SendReceive", "Send"),
        },
        JudgementCase {
            name: "content reception without video reception, under the documented defaults",
            features: None,
            resolutions: ("HD", "FHD"),
            carried: capability_set("SendReceive", "None", "Receive"),
        },
        JudgementCase {
            name: "a set a meeting capping both axes at None forbids",
            features: Some(json!({
                "Video": { "MaxResolution": "None" },
                "Content": { "MaxResolution": "None" },
            })),
            resolutions: ("None", "None"),
            carried: capability_set("Send", "Send", "Send"),
        },
        JudgementCase {
            name: "a set the documented defaults admit",
            features: None,
            resolutions: ("HD", "FHD"),
            carried: capability_set("None", "Receive", "Receive"),
        },
        JudgementCase {
            name: "a set a Video:MaxResolution:None meeting admits",
            features: Some(json!({ "Video": { "MaxResolution": "None" } })),
            resolutions: ("None", "FHD"),
            carried: capability_set("Send", "None", "None"),
        },
    ];

    let emulator = Emulator::new();
    let mut refused_rows = 0usize;
    let mut admitted_rows = 0usize;

    for (index, case) in cases.into_iter().enumerate() {
        let JudgementCase {
            name,
            features,
            resolutions,
            carried,
        } = case;
        // The expectation comes from the documented corner cases, restated once in the
        // sibling suite, so it never reads back this crate's own judgement.
        let refusal = expected_refusal(
            &string_member(&carried, "Video"),
            &string_member(&carried, "Content"),
            resolutions.0,
            resolutions.1,
        );
        if refusal.is_some() {
            refused_rows += 1;
        } else {
            admitted_rows += 1;
        }

        let held = format!("user-held-{index}");
        let fresh = format!("user-fresh-{index}");
        let plain = format!("user-plain-{index}");
        // (what the item is, the identity it names, the set it carries, the answer the
        // documented rules give it).
        let plan: Vec<(&str, String, Option<Value>, Outcome)> = vec![
            (
                "the identity the meeting already holds, carrying the row's set",
                held.clone(),
                Some(carried.clone()),
                refusal.map_or(Outcome::Replayed, Outcome::Refused),
            ),
            (
                "a fresh identity carrying the row's set",
                fresh.clone(),
                Some(carried.clone()),
                refusal.map_or(Outcome::Minted, Outcome::Refused),
            ),
            (
                "a fresh identity carrying no set at all",
                plain.clone(),
                None,
                Outcome::Minted,
            ),
        ];

        // The same items in both directions: an item's answer is its own, so it cannot
        // depend on where in the request it sits.
        for reversed in [false, true] {
            let order = if reversed {
                "reverse request order"
            } else {
                "request order"
            };
            let mut plan = plan.clone();
            if reversed {
                plan.reverse();
            }

            let token = format!("tok-judge-{index}-{}", if reversed { "rev" } else { "fwd" });
            let meeting_id = emulator.meeting(&token, "us-east-1", features.clone()).await;
            // The meeting already holds one attendee for the held identity, created with
            // the meeting's own documented default capabilities.
            let seeded = emulator.create_attendee(&meeting_id, &held).await;
            assert_eq!(
                seeded.status, 200,
                "case {name:?} in {order}: CreateAttendee for the held identity expected \
                 200, got {} with {:?}",
                seeded.status, seeded.body
            );
            let stored = seeded.member("Attendee");
            let stored_id = string_member(&stored, "AttendeeId");
            let defaults = stored
                .get("Capabilities")
                .cloned()
                .unwrap_or_else(|| panic!("case {name:?}: the stored attendee reports no \
                     capabilities: {stored:?}"));

            let items = Value::Array(
                plan.iter()
                    .map(|(_, user, carried, _)| match carried {
                        Some(set) => json!({ "ExternalUserId": user, "Capabilities": set }),
                        None => json!({ "ExternalUserId": user }),
                    })
                    .collect(),
            );
            let reply = emulator.batch_create_attendee(&meeting_id, &items).await;
            assert_eq!(
                (reply.status, reply.error_code.as_deref()),
                (200, None),
                "case {name:?} in {order}: a per-item refusal never fails the call, got {} \
                 {:?} with {:?}",
                reply.status,
                reply.error_code,
                reply.body
            );

            // `Attendees` carries the served items and `Errors` the refused ones, each in
            // request order.
            let served: Vec<&(&str, String, Option<Value>, Outcome)> = plan
                .iter()
                .filter(|(_, _, _, outcome)| !matches!(outcome, Outcome::Refused(_)))
                .collect();
            let returned = reply.list("Attendees");
            assert_eq!(
                external_user_ids(&returned),
                served
                    .iter()
                    .map(|(_, user, _, _)| user.clone())
                    .collect::<Vec<String>>(),
                "case {name:?} in {order}: expected the served items in request order, got \
                 {returned:?}"
            );
            let reported: Vec<(String, String, String)> = reply
                .list("Errors")
                .iter()
                .map(|error| {
                    (
                        string_member(error, "ExternalUserId"),
                        string_member(error, "ErrorCode"),
                        string_member(error, "ErrorMessage"),
                    )
                })
                .collect();
            let expected_errors: Vec<(String, String, String)> = plan
                .iter()
                .filter_map(|(_, user, _, outcome)| match outcome {
                    Outcome::Refused(message) => Some((
                        user.clone(),
                        "BadRequest".to_string(),
                        (*message).to_string(),
                    )),
                    _ => None,
                })
                .collect();
            assert_eq!(
                reported, expected_errors,
                "case {name:?} in {order}: expected exactly the refused items, each naming \
                 its identity, the code of the refusal and the sentence of the class its \
                 set breaks, got {reported:?}"
            );

            for ((label, user, item_set, outcome), record) in served.iter().zip(returned.iter()) {
                match outcome {
                    Outcome::Replayed => {
                        assert_eq!(
                            *record, stored,
                            "case {name:?} in {order}, {label:?} ({user}): the replay must \
                             answer the stored attendee {stored:?} unchanged, got {record:?}"
                        );
                    }
                    Outcome::Minted => {
                        let minted_id = string_member(record, "AttendeeId");
                        assert_ne!(
                            minted_id, stored_id,
                            "case {name:?} in {order}, {label:?} ({user}): a fresh identity \
                             must get an attendee of its own, got the held identity's"
                        );
                        // An item that carried a set holds it; one that carried none holds
                        // the meeting's defaults, the set the held attendee was created
                        // with in this same meeting.
                        let expected = item_set.clone().unwrap_or_else(|| defaults.clone());
                        assert_eq!(
                            record.get("Capabilities"),
                            Some(&expected),
                            "case {name:?} in {order}, {label:?} ({user}): expected \
                             capabilities {expected:?}, got {:?}",
                            record.get("Capabilities")
                        );
                        // Round trip: the record this call returned is the record a reader
                        // reads.
                        let read_back = emulator.get_attendee(&meeting_id, &minted_id).await;
                        assert_eq!(
                            read_back.status, 200,
                            "case {name:?} in {order}, {label:?} ({user}): GetAttendee \
                             expected 200, got {} with {:?}",
                            read_back.status, read_back.body
                        );
                        assert_eq!(
                            read_back.member("Attendee"),
                            *record,
                            "case {name:?} in {order}, {label:?} ({user}): GetAttendee must \
                             read back the minted attendee"
                        );
                    }
                    Outcome::Refused(message) => unreachable!(
                        "case {name:?} in {order}, {label:?} ({user}): an item refused with \
                         {message:?} is reported in Errors, never in Attendees"
                    ),
                }
            }

            // Round trip: the meeting holds the identity it already held plus exactly the
            // ones minted here — a refused item left no trace — and the attendee of the
            // held identity still carries the capabilities it was created with.
            let listed = emulator.list_attendees(&meeting_id).await;
            assert_eq!(
                listed.status, 200,
                "case {name:?} in {order}: ListAttendees expected 200, got {} with {:?}",
                listed.status, listed.body
            );
            let stored_identities: BTreeSet<String> =
                external_user_ids(&listed.list("Attendees")).into_iter().collect();
            let expected_identities: BTreeSet<String> = std::iter::once(held.clone())
                .chain(
                    plan.iter()
                        .filter(|(_, _, _, outcome)| matches!(outcome, Outcome::Minted))
                        .map(|(_, user, _, _)| user.clone()),
                )
                .collect();
            assert_eq!(
                stored_identities, expected_identities,
                "case {name:?} in {order}: the meeting must hold exactly the identities that \
                 exist, got {stored_identities:?}"
            );
            let read_back = emulator.get_attendee(&meeting_id, &stored_id).await;
            assert_eq!(
                read_back.status, 200,
                "case {name:?} in {order}: GetAttendee for the held attendee expected 200, \
                 got {} with {:?}",
                read_back.status, read_back.body
            );
            assert_eq!(
                read_back.member("Attendee"),
                stored,
                "case {name:?} in {order}: the held identity's attendee must be unchanged by \
                 the batch"
            );
        }
    }

    assert!(
        refused_rows > 0 && admitted_rows > 0,
        "the table must both refuse and admit sets, got {refused_rows} refused and \
         {admitted_rows} admitted"
    );
}

/// The attendees-per-meeting ceiling of a meeting that asks for no `MeetingFeatures`.
///
/// From the model: `AttendeeFeatures` documents "If you specify `FHD` for
/// `MeetingFeatures:Video:MaxResolution`, or if you specify `UHD` for
/// `MeetingFeatures:Content:MaxResolution`, the maximum number of attendees changes from
/// the default of `250` to `25`"
/// (`smithy_query(query="shape",shape="AttendeeFeatures")`).
const DEFAULT_ATTENDEE_CEILING: usize = 250;

/// The ceiling the same documentation gives a meeting that asked for `FHD` video or `UHD`
/// content.
const REDUCED_ATTENDEE_CEILING: usize = 25;

/// The published bounds of `MeetingFeatures.Attendee.MaxCount`, which is what a meeting
/// names its own ceiling with (`smithy_query(query="shape",shape="AttendeeMax")` ->
/// `@range(min: 1, max: 250)`).
const ATTENDEE_MAX_COUNT_BOUNDS: (usize, usize) = (1, 250);

/// The refusal AWS words for a call that would take a meeting past its attendee ceiling:
/// fixed text apart from the ceiling it names.
fn capacity_refusal_message(ceiling: usize) -> String {
    format!("Exceeded maximum number of attendees ({ceiling}) in a meeting")
}

/// One row of the capacity table: the features that give the meeting its ceiling, that
/// ceiling, how many attendees the meeting already holds when the batch arrives, and how
/// many items the batch carries.
struct CapacityCase {
    name: &'static str,
    token: &'static str,
    features: Option<Value>,
    ceiling: usize,
    held: usize,
    items: usize,
}

/// RULE: the attendees-per-meeting ceiling limits the MEETING, so a `BatchCreateAttendee`
/// whose items would take the meeting past it is refused AS A WHOLE — HTTP 400, the
/// modelled `LimitExceededException`, and the message AWS words for that class naming the
/// ceiling — and creates none of its attendees; a batch that still fits is served in full.
///
/// The rows span what the rule generalises over: where the ceiling comes from (the
/// meeting's own `Attendee.MaxCount`, including both published bounds of `AttendeeMax`, and
/// the reduced ceiling the documentation gives an `FHD` video meeting), how many places are
/// left (all of them, some, none), how many items the batch carries (one, several, the
/// modelled maximum of 100), and whether the batch fits exactly, overshoots by one or
/// overshoots by many.
#[tokio::test]
async fn a_batch_past_the_attendee_ceiling_is_refused_as_a_whole() {
    let rows: Vec<CapacityCase> = vec![
        CapacityCase {
            name: "the lowest ceiling AttendeeMax admits, exactly filled by the batch",
            token: "tok-cap-one-fits",
            features: Some(json!({ "Attendee": { "MaxCount": ATTENDEE_MAX_COUNT_BOUNDS.0 } })),
            ceiling: ATTENDEE_MAX_COUNT_BOUNDS.0,
            held: 0,
            items: 1,
        },
        CapacityCase {
            name: "the lowest ceiling AttendeeMax admits, one item past it",
            token: "tok-cap-one-over",
            features: Some(json!({ "Attendee": { "MaxCount": ATTENDEE_MAX_COUNT_BOUNDS.0 } })),
            ceiling: ATTENDEE_MAX_COUNT_BOUNDS.0,
            held: 0,
            items: 2,
        },
        CapacityCase {
            name: "a ceiling of three, the batch filling the places that are left",
            token: "tok-cap-three-fits",
            features: Some(json!({ "Attendee": { "MaxCount": 3 } })),
            ceiling: 3,
            held: 1,
            items: 2,
        },
        CapacityCase {
            name: "a ceiling of three, one item more than the places that are left",
            token: "tok-cap-three-over",
            features: Some(json!({ "Attendee": { "MaxCount": 3 } })),
            ceiling: 3,
            held: 1,
            items: 3,
        },
        CapacityCase {
            name: "a meeting already at its ceiling, a single-item batch",
            token: "tok-cap-full",
            features: Some(json!({ "Attendee": { "MaxCount": 5 } })),
            ceiling: 5,
            held: 5,
            items: 1,
        },
        CapacityCase {
            name: "a ceiling of two, the modelled maximum of one hundred items",
            token: "tok-cap-hundred",
            features: Some(json!({ "Attendee": { "MaxCount": 2 } })),
            ceiling: 2,
            held: 0,
            items: MAX_ITEMS_PER_REQUEST,
        },
        CapacityCase {
            name: "the reduced ceiling an FHD video meeting carries, a hundred items",
            token: "tok-cap-reduced",
            features: Some(json!({ "Video": { "MaxResolution": "FHD" } })),
            ceiling: REDUCED_ATTENDEE_CEILING,
            held: 0,
            items: MAX_ITEMS_PER_REQUEST,
        },
        CapacityCase {
            name: "the highest ceiling AttendeeMax admits, a hundred items into it",
            token: "tok-cap-highest",
            features: Some(json!({ "Attendee": { "MaxCount": ATTENDEE_MAX_COUNT_BOUNDS.1 } })),
            ceiling: ATTENDEE_MAX_COUNT_BOUNDS.1,
            held: 0,
            items: MAX_ITEMS_PER_REQUEST,
        },
    ];

    let emulator = Emulator::new();
    let mut refused_rows = 0usize;
    let mut served_rows = 0usize;

    for case in rows {
        let CapacityCase {
            name,
            token,
            features,
            ceiling,
            held,
            items: item_count,
        } = case;
        let fits = held + item_count <= ceiling;
        if fits {
            served_rows += 1;
        } else {
            refused_rows += 1;
        }

        let meeting_id = emulator.meeting(token, "us-east-1", features).await;
        let mut already: Vec<String> = Vec::new();
        for index in 0..held {
            let external_user_id = format!("{token}-held-{index}");
            let seeded = emulator.create_attendee(&meeting_id, &external_user_id).await;
            assert_eq!(
                seeded.status, 200,
                "case {name:?}: CreateAttendee for {external_user_id:?} expected 200, got {} \
                 with {:?}",
                seeded.status, seeded.body
            );
            already.push(external_user_id);
        }

        let batch = items(&format!("{token}-new"), item_count);
        let reply = emulator.batch_create_attendee(&meeting_id, &batch).await;
        let asked: Vec<String> = (0..item_count)
            .map(|index| format!("{token}-new-{index}"))
            .collect();

        if fits {
            assert_eq!(
                (reply.status, reply.error_code.as_deref()),
                (200, None),
                "case {name:?}: a batch inside the ceiling must be served, got {} {:?} \
                 with {:?}",
                reply.status,
                reply.error_code,
                reply.body
            );
            assert_eq!(
                external_user_ids(&reply.list("Attendees")),
                asked,
                "case {name:?}: expected every item created, got {:?}",
                reply.member("Attendees")
            );
            assert_eq!(
                reply.list("Errors"),
                Vec::<Value>::new(),
                "case {name:?}: a batch inside the ceiling refuses nothing, got {:?}",
                reply.member("Errors")
            );
        } else {
            assert_eq!(
                (reply.status, reply.error_code.as_deref()),
                (400, Some("LimitExceededException")),
                "case {name:?}: expected the modelled 400 LimitExceededException, got {} \
                 {:?} with {:?}",
                reply.status,
                reply.error_code,
                reply.body
            );
            assert_eq!(
                reply.message(),
                capacity_refusal_message(ceiling),
                "case {name:?}: unexpected refusal message"
            );
        }

        // What the meeting holds afterwards: the attendees it already held plus, only when
        // the batch was served, the ones it asked for. A refused batch adds nobody — not
        // even the items that would have fitted.
        let listed: BTreeSet<String> = emulator
            .every_attendee(&meeting_id, name)
            .await
            .into_iter()
            .collect();
        let expected: BTreeSet<String> = if fits {
            already.iter().chain(asked.iter()).cloned().collect()
        } else {
            already.iter().cloned().collect()
        };
        assert_eq!(
            listed, expected,
            "case {name:?}: expected the meeting to hold {expected:?}, got {listed:?}"
        );
    }

    assert!(
        refused_rows > 0 && served_rows > 0,
        "the table must both refuse and serve batches, got {refused_rows} refused and \
         {served_rows} served"
    );
}

/// The same rule at the ceiling a meeting that configures no `MeetingFeatures` carries: the
/// documented default of 250.
///
/// The three steps differ along how much of the batch would fit: all of it (the batch that
/// fills the meeting to two places short of the ceiling), part of it (three items for two
/// places), and none of it (one item into a full meeting).
#[tokio::test]
async fn the_default_attendee_ceiling_refuses_a_batch_as_a_whole() {
    let emulator = Emulator::new();
    let meeting_id = emulator.meeting("tok-cap-default", "us-east-1", None).await;

    // Fill the meeting to two places short of the ceiling, in batches of the modelled
    // maximum: every one of these is inside the ceiling, so every one is served in full.
    let short_of_ceiling = DEFAULT_ATTENDEE_CEILING - 2;
    let mut filled = 0usize;
    while filled < short_of_ceiling {
        let chunk = MAX_ITEMS_PER_REQUEST.min(short_of_ceiling - filled);
        let reply = emulator
            .batch_create_attendee(&meeting_id, &items(&format!("user-fill-{filled}"), chunk))
            .await;
        assert_eq!(
            (reply.status, reply.error_code.as_deref()),
            (200, None),
            "filling to {short_of_ceiling}: a batch of {chunk} inside the ceiling must be \
             served, got {} {:?} with {:?}",
            reply.status,
            reply.error_code,
            reply.body
        );
        assert_eq!(
            reply.list("Attendees").len(),
            chunk,
            "filling to {short_of_ceiling}: expected {chunk} attendees created, got {:?}",
            reply.member("Attendees")
        );
        filled += chunk;
    }
    let held = emulator
        .every_attendee(&meeting_id, "filled to two short of the ceiling")
        .await;
    assert_eq!(
        held.len(),
        short_of_ceiling,
        "the meeting must hold {short_of_ceiling} attendees before the refusals, got {}",
        held.len()
    );

    // Three items for the two places that are left: AWS refuses the whole call, so neither
    // the two that would have fitted nor the third is created.
    let overshooting = items("user-late", 3);
    let refused = emulator
        .batch_create_attendee(&meeting_id, &overshooting)
        .await;
    assert_eq!(
        (refused.status, refused.error_code.as_deref()),
        (400, Some("LimitExceededException")),
        "a batch of three for two places must be the modelled 400 LimitExceededException, \
         got {} {:?} with {:?}",
        refused.status,
        refused.error_code,
        refused.body
    );
    assert_eq!(
        refused.message(),
        capacity_refusal_message(DEFAULT_ATTENDEE_CEILING),
        "unexpected refusal message for a batch of three for two places"
    );
    let after_refusal = emulator
        .every_attendee(&meeting_id, "after the overshooting batch")
        .await;
    assert_eq!(
        after_refusal, held,
        "a refused batch must create nobody, expected the meeting to still hold {} \
         attendees, got {}",
        held.len(),
        after_refusal.len()
    );

    // The two places that are left, asked for exactly: served in full.
    let exact = emulator
        .batch_create_attendee(&meeting_id, &items("user-last", 2))
        .await;
    assert_eq!(
        (exact.status, exact.error_code.as_deref()),
        (200, None),
        "a batch filling the last two places must be served, got {} {:?} with {:?}",
        exact.status,
        exact.error_code,
        exact.body
    );
    let full = emulator.every_attendee(&meeting_id, "the full meeting").await;
    assert_eq!(
        full.len(),
        DEFAULT_ATTENDEE_CEILING,
        "the meeting must now hold the ceiling of {DEFAULT_ATTENDEE_CEILING} attendees, \
         got {}",
        full.len()
    );

    // A full meeting: no part of the next batch fits, and it is refused the same way.
    let none_fits = emulator
        .batch_create_attendee(&meeting_id, &items("user-too-late", 1))
        .await;
    assert_eq!(
        (none_fits.status, none_fits.error_code.as_deref()),
        (400, Some("LimitExceededException")),
        "a batch into a full meeting must be the modelled 400 LimitExceededException, got \
         {} {:?} with {:?}",
        none_fits.status,
        none_fits.error_code,
        none_fits.body
    );
    assert_eq!(
        none_fits.message(),
        capacity_refusal_message(DEFAULT_ATTENDEE_CEILING),
        "unexpected refusal message for a batch into a full meeting"
    );
    let unchanged = emulator
        .every_attendee(&meeting_id, "after the batch into a full meeting")
        .await;
    assert_eq!(
        unchanged, full,
        "a refused batch must leave the meeting's attendee set untouched"
    );
}

/// An identity the meeting ALREADY holds an attendee for takes no further place, so a batch
/// of repeats is served against a meeting that is already full.
///
/// `ExternalUserId` is an idempotency token
/// (`smithy_query(query="doc",shape="CreateAttendeeRequest",member="ExternalUserId")`), so
/// such an item adds nobody and cannot take the meeting past its ceiling. The rows differ
/// along how many identities the batch names, in which order, and whether one fresh identity
/// rides along. (One item per identity: a list that repeats one is a malformed request, which
/// the sibling suites pin.)
#[tokio::test]
async fn repeats_of_attendees_a_full_meeting_holds_take_no_place() {
    let emulator = Emulator::new();
    const CEILING: usize = 3;
    let meeting_id = emulator
        .meeting(
            "tok-cap-repeat",
            "us-east-1",
            Some(json!({ "Attendee": { "MaxCount": CEILING } })),
        )
        .await;
    let held: Vec<String> = (0..CEILING).map(|n| format!("user-held-{n}")).collect();
    let filled = emulator
        .batch_create_attendee(
            &meeting_id,
            &Value::Array(
                held.iter()
                    .map(|user| json!({ "ExternalUserId": user }))
                    .collect(),
            ),
        )
        .await;
    assert_eq!(
        (filled.status, filled.error_code.as_deref()),
        (200, None),
        "filling the meeting to its ceiling must be served, got {} {:?} with {:?}",
        filled.status,
        filled.error_code,
        filled.body
    );
    let stored = emulator.every_attendee(&meeting_id, "the full meeting").await;

    // (case, the items the batch carries, whether it fits)
    let rows: Vec<(&str, Vec<String>, bool)> = vec![
        ("one identity the meeting holds", vec![held[0].clone()], true),
        ("every identity the meeting holds", held.clone(), true),
        (
            "two identities it holds, in the other order",
            vec![held[1].clone(), held[0].clone()],
            true,
        ),
        (
            "the identities it holds plus one fresh identity",
            held.iter().cloned().chain(["user-fresh".to_string()]).collect(),
            false,
        ),
    ];

    for (case, users, fits) in rows {
        let batch = Value::Array(
            users
                .iter()
                .map(|user| json!({ "ExternalUserId": user }))
                .collect(),
        );
        let reply = emulator.batch_create_attendee(&meeting_id, &batch).await;
        if fits {
            assert_eq!(
                (reply.status, reply.error_code.as_deref()),
                (200, None),
                "case {case:?}: a batch that adds nobody must be served, got {} {:?} \
                 with {:?}",
                reply.status,
                reply.error_code,
                reply.body
            );
            assert_eq!(
                external_user_ids(&reply.list("Attendees")),
                users,
                "case {case:?}: every item must answer with the attendee the meeting holds, \
                 got {:?}",
                reply.member("Attendees")
            );
        } else {
            assert_eq!(
                (reply.status, reply.error_code.as_deref()),
                (400, Some("LimitExceededException")),
                "case {case:?}: one fresh identity past the ceiling must refuse the whole \
                 call, got {} {:?} with {:?}",
                reply.status,
                reply.error_code,
                reply.body
            );
            assert_eq!(
                reply.message(),
                capacity_refusal_message(CEILING),
                "case {case:?}: unexpected refusal message"
            );
        }
        let after = emulator.every_attendee(&meeting_id, case).await;
        assert_eq!(
            after, stored,
            "case {case:?}: the meeting must still hold exactly {stored:?}, got {after:?}"
        );
    }
}
