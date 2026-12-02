// SPDX-License-Identifier: CC0-1.0

//! RULE: a request that addresses ONE attendee by `AttendeeId` inside the meeting its path
//! names is refused with the modelled `ForbiddenException` (HTTP 403, `Code` "Forbidden",
//! `Message` "Attendee <AttendeeId> is not in the meeting <MeetingId>") whenever this
//! service holds that attendee under a meeting OTHER than the one named — settled BEFORE
//! the named `MeetingId` is resolved, so a meeting this service does not hold never turns
//! that pairing into a report of an absent meeting. The modelled `NotFoundException`
//! (HTTP 404) is left for the request that established nothing but a `MeetingId` this
//! service cannot resolve: one whose `AttendeeId` names no attendee of any meeting here.
//!
//! The rows span what the rule generalises over:
//!
//! * WHICH operation addresses the attendee — the reader (`GetAttendee`), the writer
//!   (`UpdateAttendeeCapabilities`) and the deleter (`DeleteAttendee`), the three that take
//!   an `AttendeeId` as an `httpLabel` and declare both errors
//!   (`smithy_query(query="operation",operation="GetAttendee,DeleteAttendee,UpdateAttendeeCapabilities",
//!   model_path="services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/smithy-model/com-amazonaws-chimesdkmeetings-chimemeetingssdkservice.json")`);
//! * WHAT the `MeetingId` it is paired with is — another LIVE meeting, a well-formed id
//!   that never named a meeting here (every form the modelled `GuidString` pattern
//!   admits), and a meeting that EXISTED and was deleted;
//! * which SIDE of the pair the service knows nothing about, which is what decides between
//!   the two modelled refusals.
//!
//! None of the rows uses an id the issue recorded: every meeting and attendee id here is
//! either minted by this service during the test or one of the written-out `GuidString`
//! forms below.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_chimesdkmeetings_chimemeetingssdkservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header whose credential scope names the `chime` signing name
/// this service publishes (`OPERATIONS.md`, `## Wire protocol`). The scope is how the
/// router picks the claiming service; the signature itself is never checked here, since the
/// harness turns request authentication off. EVERY call below carries this same header, so
/// no 403 in this file can be a verdict about the caller.
const SIGNED_FOR_CHIME: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTCHIME/20260101/us-east-1/chime/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// Well-formed `GuidString`s (the modelled pattern
/// `^[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$`, from the `smithy_query` named
/// in the module documentation) that name nothing in this store: the pattern's whole
/// character class — lower-case hex, upper-case hex and both numeric extremes.
const ABSENT_IDS: &[(&str, &str)] = &[
    ("lower-case hex", "1b2c3d4e-5f6a-4b7c-8d9e-0f1a2b3c4d5e"),
    ("upper-case hex", "1B2C3D4E-5F6A-4B7C-8D9E-0F1A2B3C4D5E"),
    ("all zeroes", "00000000-0000-0000-0000-000000000000"),
    ("all f", "ffffffff-ffff-ffff-ffff-ffffffffffff"),
];

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_type: Option<String>,
    body: Value,
}

impl Reply {
    /// A named member of the body, as a string.
    fn text(&self, name: &str) -> Option<String> {
        self.body
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
    }
}

/// The emulator under test: ONE shared engine with this service mounted on it, reached the
/// way the production router reaches it.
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
        // restJson1 names the error SHAPE in `x-amzn-errortype`; the body's `__type` is the
        // fallback so a missing header never reads as "no error shape".
        let header_type = response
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
        let error_type = header_type.or_else(|| {
            body.get("__type")
                .and_then(Value::as_str)
                .map(|wire| wire.rsplit('#').next().unwrap_or(wire).to_string())
        });
        Reply {
            status,
            error_type,
            body,
        }
    }

    /// Create a meeting and return its minted `MeetingId`.
    async fn new_meeting_id(&self, token: &str) -> String {
        let reply = self
            .call(
                "POST",
                "/meetings",
                Some(&json!({
                    "ClientRequestToken": token,
                    "MediaRegion": "us-east-1",
                    "ExternalMeetingId": format!("ext-{token}"),
                })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "CreateMeeting {token:?}: expected 200, got {} with {:?}",
            reply.status, reply.body
        );
        reply
            .body
            .get("Meeting")
            .and_then(|meeting| meeting.get("MeetingId"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("CreateMeeting {token:?} returned no MeetingId"))
            .to_string()
    }

    /// Create an attendee of `meeting_id` and return its minted `AttendeeId`.
    async fn new_attendee_id(&self, meeting_id: &str, user: &str) -> String {
        let reply = self
            .call(
                "POST",
                &format!("/meetings/{meeting_id}/attendees"),
                Some(&json!({ "ExternalUserId": user })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "CreateAttendee {user:?}: expected 200, got {} with {:?}",
            reply.status, reply.body
        );
        reply
            .body
            .get("Attendee")
            .and_then(|attendee| attendee.get("AttendeeId"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("CreateAttendee {user:?} returned no AttendeeId"))
            .to_string()
    }

    async fn get_attendee(&self, meeting_id: &str, attendee_id: &str) -> Reply {
        self.call(
            "GET",
            &format!("/meetings/{meeting_id}/attendees/{attendee_id}"),
            None,
        )
        .await
    }

    async fn delete_meeting(&self, meeting_id: &str) -> Reply {
        self.call("DELETE", &format!("/meetings/{meeting_id}"), None)
            .await
    }

    /// The three operations that address ONE attendee inside a meeting, each called with
    /// the pair of ids given.
    async fn attendee_calls(&self, meeting_id: &str, attendee_id: &str) -> Vec<(&str, Reply)> {
        vec![
            ("GetAttendee", self.get_attendee(meeting_id, attendee_id).await),
            (
                "UpdateAttendeeCapabilities",
                self.call(
                    "PUT",
                    &format!("/meetings/{meeting_id}/attendees/{attendee_id}/capabilities"),
                    Some(&json!({ "Capabilities": admissible_capabilities() })),
                )
                .await,
            ),
            (
                "DeleteAttendee",
                self.call(
                    "DELETE",
                    &format!("/meetings/{meeting_id}/attendees/{attendee_id}"),
                    None,
                )
                .await,
            ),
        ]
    }
}

/// A capability set every meeting created with the documented default `MeetingFeatures`
/// admits (`AttendeeCapabilities`' documented corner cases: content reception needs video
/// reception), so an `UpdateAttendeeCapabilities` row is refused for the pair of ids it
/// names rather than for the set it carries.
fn admissible_capabilities() -> Value {
    json!({ "Audio": "SendReceive", "Video": "Receive", "Content": "Receive" })
}

/// How a pairing this service refuses is worded: both ids come from the REQUEST, so a
/// caller that passed two can see which pair was refused.
fn not_in_meeting_message(attendee_id: &str, meeting_id: &str) -> String {
    format!("Attendee <{attendee_id}> is not in the meeting <{meeting_id}>")
}

/// Assert one reply is the modelled 403 `ForbiddenException` for the pair it named.
fn assert_pairing_forbidden(case: &str, reply: &Reply, attendee_id: &str, meeting_id: &str) {
    let expected = not_in_meeting_message(attendee_id, meeting_id);
    assert_eq!(
        (reply.status, reply.error_type.as_deref()),
        (403, Some("ForbiddenException")),
        "case {case:?}: expected the modelled 403 ForbiddenException, got {} {:?} with {:?}",
        reply.status,
        reply.error_type,
        reply.body
    );
    assert_eq!(
        reply.text("Code").as_deref(),
        Some("Forbidden"),
        "case {case:?}: expected Code Forbidden, got {:?}",
        reply.text("Code")
    );
    assert_eq!(
        reply.text("Message").as_deref(),
        Some(expected.as_str()),
        "case {case:?}: expected Message {expected:?}, got {:?}",
        reply.text("Message")
    );
}

/// Assert one reply is the modelled 404 `NotFoundException` carrying `expected`.
fn assert_not_found(case: &str, reply: &Reply, expected: &str) {
    assert_eq!(
        (reply.status, reply.error_type.as_deref()),
        (404, Some("NotFoundException")),
        "case {case:?}: expected the modelled 404 NotFoundException, got {} {:?} with {:?}",
        reply.status,
        reply.error_type,
        reply.body
    );
    assert_eq!(
        reply.text("Code").as_deref(),
        Some("NotFound"),
        "case {case:?}: expected Code NotFound, got {:?}",
        reply.text("Code")
    );
    assert_eq!(
        reply.text("Message").as_deref(),
        Some(expected),
        "case {case:?}: expected Message {expected:?}, got {:?}",
        reply.text("Message")
    );
}

/// The `Capabilities` of the attendee a reply reports.
fn capabilities_of(case: &str, reply: &Reply) -> Value {
    reply
        .body
        .get("Attendee")
        .and_then(|attendee| attendee.get("Capabilities"))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: reply reports no Capabilities: {reply:?}"))
}

/// The pairing is refused with the modelled `ForbiddenException` whatever the `MeetingId`
/// it was paired with is — a live meeting that is not the attendee's, an id that never
/// named a meeting here, or a meeting that has ended — and for every operation that
/// addresses a single attendee.
#[tokio::test]
async fn an_attendee_paired_with_another_meeting_is_forbidden_whatever_that_meeting_is() {
    let emulator = Emulator::new();

    // The attendee's OWN meeting, and the attendee of it every row below names.
    let home = emulator.new_meeting_id("tok-home").await;
    let attendee = emulator.new_attendee_id(&home, "user-home").await;
    let home_capabilities = capabilities_of(
        "the attendee as created",
        &emulator.get_attendee(&home, &attendee).await,
    );

    // Another LIVE meeting, with an attendee of its own, so a row can pair the attendee
    // with a meeting that exists and is not its own.
    let other = emulator.new_meeting_id("tok-other").await;
    let other_attendee = emulator.new_attendee_id(&other, "user-other").await;

    // A meeting that EXISTED here and was deleted, so a row pairs the attendee with an id
    // whose meeting has ENDED rather than one that never named a meeting.
    let ended = emulator.new_meeting_id("tok-ended").await;
    let gone = emulator.delete_meeting(&ended).await;
    assert_eq!(
        gone.status, 204,
        "DeleteMeeting on a meeting that exists: expected 204, got {} with {:?}",
        gone.status, gone.body
    );

    // (case, the MeetingId the attendee is paired with)
    let mut rows: Vec<(String, String)> = vec![
        ("another live meeting".to_string(), other.clone()),
        ("a meeting that existed and was deleted".to_string(), ended),
    ];
    rows.extend(
        ABSENT_IDS
            .iter()
            .map(|(form, id)| (format!("a MeetingId that never named a meeting, {form}"), (*id).to_string())),
    );

    for (case, meeting_id) in &rows {
        for (operation, reply) in emulator.attendee_calls(meeting_id, &attendee).await {
            assert_pairing_forbidden(
                &format!("{operation} pairing the attendee with {case}"),
                &reply,
                &attendee,
                meeting_id,
            );
        }
    }

    // Every row refused, so nothing was read, written or removed: the attendee is still
    // reachable through its own meeting, with the capability set it was created with — and
    // the SAME caller that every 403 above answered is served it.
    let intact = emulator.get_attendee(&home, &attendee).await;
    assert_eq!(
        intact.status, 200,
        "the attendee must still be readable through its own meeting, got {} with {:?}",
        intact.status, intact.body
    );
    assert_eq!(
        capabilities_of("the attendee after the refusals", &intact),
        home_capabilities,
        "a refused pairing must not change the attendee's capabilities, got {:?}",
        intact.body
    );
    // The other meeting's own attendee is untouched too: a refused call on that meeting
    // never reached its attendees.
    let untouched = emulator.get_attendee(&other, &other_attendee).await;
    assert_eq!(
        untouched.status, 200,
        "the other meeting's attendee must be readable through its own meeting, got {} \
         with {:?}",
        untouched.status, untouched.body
    );
}

/// The modelled `NotFoundException` is what is left for the request that established
/// nothing but a `MeetingId` this service cannot resolve: its `AttendeeId` names no
/// attendee of any meeting here. The contrast rows pin the two sides of the order — the
/// same absent meeting answers 403 when the attendee is one this service holds, and a live
/// meeting answers 403 for an `AttendeeId` it holds no attendee under.
#[tokio::test]
async fn a_pair_naming_no_attendee_anywhere_reports_the_meeting_it_named() {
    let emulator = Emulator::new();

    let home = emulator.new_meeting_id("tok-known").await;
    let attendee = emulator.new_attendee_id(&home, "user-known").await;

    // A meeting that EXISTED and was deleted, reported as ended rather than as an id that
    // never named a meeting.
    let ended = emulator.new_meeting_id("tok-ended-404").await;
    let gone = emulator.delete_meeting(&ended).await;
    assert_eq!(
        gone.status, 204,
        "DeleteMeeting on a meeting that exists: expected 204, got {} with {:?}",
        gone.status, gone.body
    );

    // (case, the absent MeetingId, the absent AttendeeId, the sentence that situation is
    // reported with) — every form of the modelled pattern on both halves of the pair, plus
    // the ended meeting.
    let mut rows: Vec<(String, String, String, String)> = ABSENT_IDS
        .iter()
        .zip(ABSENT_IDS.iter().rev())
        .map(|((meeting_form, meeting_id), (attendee_form, attendee_id))| {
            (
                format!("MeetingId {meeting_form}, AttendeeId {attendee_form}"),
                (*meeting_id).to_string(),
                (*attendee_id).to_string(),
                format!("Meeting <{meeting_id}> not found"),
            )
        })
        .collect();
    rows.push((
        "a meeting that existed and was deleted".to_string(),
        ended.clone(),
        ABSENT_IDS[0].1.to_string(),
        "The meeting has ended".to_string(),
    ));

    for (case, meeting_id, attendee_id, expected) in &rows {
        for (operation, reply) in emulator.attendee_calls(meeting_id, attendee_id).await {
            assert_not_found(
                &format!("{operation} on a pair naming nothing: {case}"),
                &reply,
                expected,
            );
        }
    }

    // The SAME ids, with the attendee half naming an attendee this service holds: the
    // pairing is refused instead, so the order is what decides and not the meeting alone.
    for (case, meeting_id, _absent_attendee, _expected) in &rows {
        for (operation, reply) in emulator.attendee_calls(meeting_id, &attendee).await {
            assert_pairing_forbidden(
                &format!("{operation} pairing a held attendee with {case}"),
                &reply,
                &attendee,
                meeting_id,
            );
        }
    }

    // And a LIVE meeting that holds no attendee under the id named is the pairing refusal
    // too, so the 404 is not simply "the attendee is unknown".
    for (form, absent_attendee) in ABSENT_IDS {
        for (operation, reply) in emulator.attendee_calls(&home, absent_attendee).await {
            assert_pairing_forbidden(
                &format!("{operation} on a live meeting, AttendeeId {form}"),
                &reply,
                absent_attendee,
                &home,
            );
        }
    }

    // None of the refusals above disturbed the attendee this service does hold.
    let intact = emulator.get_attendee(&home, &attendee).await;
    assert_eq!(
        intact.status, 200,
        "the attendee must still be readable through its own meeting, got {} with {:?}",
        intact.status, intact.body
    );
}
