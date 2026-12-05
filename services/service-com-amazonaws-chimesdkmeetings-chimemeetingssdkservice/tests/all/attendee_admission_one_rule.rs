// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the ONE rule by which a meeting admits one attendee,
//! driven through EVERY operation that creates attendees.
//!
//! The rule under test: admitting one request item is five steps, in this order — the
//! documented `ExternalUserId` rules refuse the item; a capability set the ITEM carries is
//! judged against the MEETING's features BEFORE the identity it names is resolved; an
//! identity the meeting already holds an attendee for is answered with THAT attendee and
//! nothing is minted; the meeting's attendee ceiling refuses what the meeting cannot hold;
//! and only then are the `AttendeeId` and the `JoinToken` minted and the record stored.
//! The verdict and its wording are the same whichever operation the item was sent through
//! — `CreateAttendee`, `BatchCreateAttendee` or `CreateMeetingWithAttendees`. Only the
//! SHAPE the answer is reported in differs, and only for what the MEETING refuses: the
//! single-item route fails the whole call with the modelled exception, while a batch route
//! reports that item in the modelled `Errors` list, naming the `ExternalUserId` the caller
//! sent and the `Code` of that exception, and serves the rest of the request. What the
//! REQUEST itself got wrong — a documented rule on the item's own `ExternalUserId` — fails
//! the whole call on every route alike, since it is true before anything is resolved.
//!
//! The table spans the class the rule generalises over: which of the five steps decides the
//! item (the documented character pattern, the reserved prefix, each of the three
//! documented capability corner cases, the documented defaults, an admissible set the
//! request supplied), the meeting features that move those verdicts, and every route an
//! item can arrive through.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over restJson1
//! requests signed for the `chime` signing name — so what is asserted is what an AWS SDK
//! client would see, not an internal return value. The harness and the three capability
//! sentences are the sibling suite's, so the expected wording lives in exactly one place.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::capability_refusal_message::{
    call, capability_set, new_meeting, router, CONTENT_MAX_RESOLUTION_NONE_MESSAGE,
    CONTENT_NEEDS_VIDEO_MESSAGE, VIDEO_MAX_RESOLUTION_NONE_MESSAGE,
};

/// The `Code` every `BadRequestException` of this service carries, which is what a client
/// branches on and what the per-item `Errors` entry reports as `ErrorCode`.
const BAD_REQUEST_CODE: &str = "BadRequest";

/// The prefix the model reserves in `ExternalUserId`
/// (`smithy_query(query="doc",shape="CreateAttendeeRequest",member="ExternalUserId",
/// model_path="services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/smithy-model/com-amazonaws-chimesdkmeetings-chimemeetingssdkservice.json")`
/// -> "Values that begin with aws: are reserved. You can't configure a value that uses
/// this prefix. Case insensitive.").
const RESERVED_PREFIX: &str = "aws:";

/// The character pattern the same documentation states for that member ("Pattern:
/// `[-_&@+=,(){}\[\]\/«».:|'"#a-zA-Z0-9À-ÿ\s]*`"), quoted as it writes it.
const DOCUMENTED_PATTERN: &str = r##"[-_&@+=,(){}\[\]\/«».:|'"#a-zA-Z0-9À-ÿ\s]*"##;

/// How this service words the refusal of a value in the reserved namespace.
fn reserved_prefix_message() -> String {
    format!("Validation error for ExternalUserId, prefix '{RESERVED_PREFIX}' is reserved.")
}

/// How it words the refusal of a value carrying a character the pattern excludes.
fn pattern_message() -> String {
    format!(
        "Validation error for ExternalUserId, value must match the pattern \
         '{DOCUMENTED_PATTERN}'."
    )
}

/// An operation an attendee can be created through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// `POST /meetings/{MeetingId}/attendees`: one item, refusals fail the whole call.
    CreateAttendee,
    /// `POST /meetings/{MeetingId}/attendees?operation=batch-create`: items into a meeting
    /// this service already holds, refusals reported in `Errors`.
    BatchCreateAttendee,
    /// `POST /meetings?operation=create-attendees`: items into the meeting the same call
    /// mints, refusals reported in `Errors`.
    CreateMeetingWithAttendees,
}

/// Every route the rule has to agree across.
const ROUTES: [Route; 3] = [
    Route::CreateAttendee,
    Route::BatchCreateAttendee,
    Route::CreateMeetingWithAttendees,
];

impl Route {
    fn name(self) -> &'static str {
        match self {
            Route::CreateAttendee => "CreateAttendee",
            Route::BatchCreateAttendee => "BatchCreateAttendee",
            Route::CreateMeetingWithAttendees => "CreateMeetingWithAttendees",
        }
    }

    /// The status this route answers a refusal of CLASS `refused_by` with.
    ///
    /// What the REQUEST itself got wrong fails the whole call on EVERY route, batch or not:
    /// it is true before anything is resolved, so there is no well-formed request left to
    /// serve the other items of. What the MEETING refuses about an otherwise well-formed
    /// item is the per-item verdict a batch route reports in its modelled `Errors` list,
    /// serving the call; the single-item route has no such list and fails.
    fn refusal_status(self, refused_by: RefusedBy) -> u16 {
        match (self, refused_by) {
            (_, RefusedBy::Request) | (Route::CreateAttendee, RefusedBy::Meeting) => 400,
            (
                Route::BatchCreateAttendee | Route::CreateMeetingWithAttendees,
                RefusedBy::Meeting,
            ) => 200,
        }
    }
}

/// Which of the two judgements refused an item — the class of answer, not its wording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefusedBy {
    /// A rule the model documents on the item's own `ExternalUserId`: a fact about the
    /// REQUEST, true whatever the meeting holds.
    Request,
    /// A capability set the MEETING's features do not admit.
    Meeting,
}

/// What a route answered for one item, reduced to what the rule is about.
#[derive(Debug)]
enum Outcome {
    /// The meeting admitted the item: the `Attendee` record the route answered with.
    Admitted(Value),
    /// The meeting refused it: the `Code` a client branches on and the sentence.
    Refused { code: String, message: String },
}

/// One route's whole answer: the meeting the item was admitted into (minted by the call
/// itself, for the route that creates one — and `None` when that call was refused as a
/// whole, since then it minted none) and the verdict.
#[derive(Debug)]
struct Answer {
    meeting_id: Option<String>,
    status: u16,
    outcome: Outcome,
}

fn string_member(record: &Value, member: &str) -> String {
    record
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("member `{member}` is not a string in {record:?}"))
        .to_string()
}

/// Does `candidate` satisfy the modelled `GuidString` pattern
/// `^[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$`
/// (`smithy_query(query="shape",shape="Attendee")` -> `AttendeeId`)?
fn is_modelled_guid(candidate: &str) -> bool {
    let groups: Vec<&str> = candidate.split('-').collect();
    let widths = [8usize, 4, 4, 4, 12];
    groups.len() == widths.len()
        && groups.iter().zip(widths).all(|(group, width)| {
            group.len() == width && group.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

/// One request item as the wire carries it.
fn item(external_user_id: &str, capabilities: Option<Value>) -> Value {
    let mut item = json!({ "ExternalUserId": external_user_id });
    if let Some(capabilities) = capabilities {
        item["Capabilities"] = capabilities;
    }
    item
}

/// The verdict a route that takes a LIST of items answered with: the refusal of the whole
/// call it answers when the REQUEST was malformed, and otherwise the per-item verdict its
/// modelled `Errors` list reports.
fn per_item_outcome(case: &str, route: Route, status: u16, body: &Value) -> Outcome {
    if status != 200 {
        return Outcome::Refused {
            code: string_member(body, "Code"),
            message: string_member(body, "Message"),
        };
    }
    let errors = body
        .get("Errors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let attendees = body
        .get("Attendees")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    match errors.first() {
        Some(entry) => {
            assert!(
                attendees.is_empty(),
                "case {case:?} ({}): a refused item must create nobody, got {attendees:?}",
                route.name()
            );
            Outcome::Refused {
                code: string_member(entry, "ErrorCode"),
                message: string_member(entry, "ErrorMessage"),
            }
        }
        None => {
            assert_eq!(
                attendees.len(),
                1,
                "case {case:?} ({}): expected exactly one admitted attendee, got \
                 {attendees:?}",
                route.name()
            );
            Outcome::Admitted(attendees[0].clone())
        }
    }
}

/// Send `requested` through `route` into a meeting whose `MeetingFeatures` are `features`.
async fn admit_one(
    router: &MultiServiceRouter,
    route: Route,
    token: &str,
    features: Option<Value>,
    requested: &Value,
    case: &str,
) -> Answer {
    match route {
        Route::CreateAttendee => {
            let meeting_id = new_meeting(router, token, features).await;
            let reply = call(
                router,
                "POST",
                &format!("/meetings/{meeting_id}/attendees"),
                Some(requested),
            )
            .await;
            let outcome = if reply.status == 200 {
                Outcome::Admitted(
                    reply
                        .body
                        .get("Attendee")
                        .cloned()
                        .unwrap_or_else(|| panic!("case {case:?}: no Attendee in {:?}", reply.body)),
                )
            } else {
                Outcome::Refused {
                    code: string_member(&reply.body, "Code"),
                    message: string_member(&reply.body, "Message"),
                }
            };
            Answer {
                meeting_id: Some(meeting_id),
                status: reply.status,
                outcome,
            }
        }
        Route::BatchCreateAttendee => {
            let meeting_id = new_meeting(router, token, features).await;
            let reply = call(
                router,
                "POST",
                &format!("/meetings/{meeting_id}/attendees?operation=batch-create"),
                Some(&json!({ "Attendees": [requested] })),
            )
            .await;
            let outcome = per_item_outcome(case, route, reply.status, &reply.body);
            Answer {
                meeting_id: Some(meeting_id),
                status: reply.status,
                outcome,
            }
        }
        Route::CreateMeetingWithAttendees => {
            let mut request = json!({
                "ClientRequestToken": token,
                "MediaRegion": "us-east-1",
                "ExternalMeetingId": format!("ext-{token}"),
                "Attendees": [requested],
            });
            if let Some(features) = features {
                request["MeetingFeatures"] = features;
            }
            let reply = call(
                router,
                "POST",
                "/meetings?operation=create-attendees",
                Some(&request),
            )
            .await;
            // A call refused as a whole minted no meeting, so there is none to name.
            let meeting_id = reply
                .body
                .get("Meeting")
                .map(|meeting| string_member(meeting, "MeetingId"));
            let outcome = per_item_outcome(case, route, reply.status, &reply.body);
            Answer {
                meeting_id,
                status: reply.status,
                outcome,
            }
        }
    }
}

/// What the rule says a meeting answers for one item.
#[derive(Debug)]
enum Expected {
    /// Admitted, holding exactly this capability set.
    Admitted(Value),
    /// Refused, with this sentence, by the judgement named — which is what decides whether
    /// a batch route fails the call or reports the item ([`Route::refusal_status`]).
    Refused(RefusedBy, String),
}

/// One row: the meeting's features, the item, and the one answer every route owes it.
struct Case {
    name: &'static str,
    features: Option<Value>,
    external_user_id: &'static str,
    capabilities: Option<Value>,
    expected: Expected,
}

/// A meeting whose video maximum resolution the model's `None` turns off.
fn video_none() -> Value {
    json!({ "Video": { "MaxResolution": "None" } })
}

/// The same for the content axis.
fn content_none() -> Value {
    json!({ "Content": { "MaxResolution": "None" } })
}

/// Every route answers one item with one verdict, in the one wording this service serves
/// for it, and reports it in the shape its own model declares.
#[tokio::test]
async fn one_item_gets_one_verdict_whichever_creation_route_it_arrives_through() {
    let send_receive = capability_set("SendReceive", "SendReceive", "SendReceive");

    let cases: Vec<Case> = vec![
        Case {
            name: "a fresh identity carrying no capabilities takes the documented defaults",
            features: None,
            external_user_id: "user-defaults",
            capabilities: None,
            expected: Expected::Admitted(capability_set(
                "SendReceive",
                "SendReceive",
                "SendReceive",
            )),
        },
        Case {
            // `AttendeeCapabilities`: "If meeting features is defined as
            // Video:MaxResolution:None but Content:MaxResolution is defined as something
            // other than None … the default attendee video capability is set to Receive and
            // attendee content capability is set to SendReceive."
            name: "the documented defaults of a Video:MaxResolution:None meeting",
            features: Some(video_none()),
            external_user_id: "user-video-none-defaults",
            capabilities: None,
            expected: Expected::Admitted(capability_set("SendReceive", "Receive", "SendReceive")),
        },
        Case {
            name: "an admissible set the request supplied is stored as supplied",
            features: None,
            external_user_id: "user-admissible",
            capabilities: Some(capability_set("Receive", "Receive", "Receive")),
            expected: Expected::Admitted(capability_set("Receive", "Receive", "Receive")),
        },
        Case {
            name: "a set asking to send video in a Video:MaxResolution:None meeting",
            features: Some(video_none()),
            external_user_id: "user-video-forbidden",
            capabilities: Some(capability_set("SendReceive", "Send", "None")),
            expected: Expected::Refused(
                RefusedBy::Meeting,
                VIDEO_MAX_RESOLUTION_NONE_MESSAGE.to_string(),
            ),
        },
        Case {
            name: "a set asking to send content in a Content:MaxResolution:None meeting",
            features: Some(content_none()),
            external_user_id: "user-content-forbidden",
            capabilities: Some(send_receive.clone()),
            expected: Expected::Refused(
                RefusedBy::Meeting,
                CONTENT_MAX_RESOLUTION_NONE_MESSAGE.to_string(),
            ),
        },
        Case {
            name: "content reception asked for without video reception",
            features: None,
            external_user_id: "user-content-needs-video",
            capabilities: Some(capability_set("SendReceive", "Send", "Receive")),
            expected: Expected::Refused(
                RefusedBy::Meeting,
                CONTENT_NEEDS_VIDEO_MESSAGE.to_string(),
            ),
        },
        Case {
            name: "an ExternalUserId in the reserved namespace",
            features: None,
            external_user_id: "AWS:reserved-identity",
            capabilities: None,
            expected: Expected::Refused(RefusedBy::Request, reserved_prefix_message()),
        },
        Case {
            name: "an ExternalUserId carrying a character the documented pattern excludes",
            features: None,
            external_user_id: "user~excluded",
            capabilities: None,
            expected: Expected::Refused(RefusedBy::Request, pattern_message()),
        },
        Case {
            // The identifier rules are read before the capability set, so an item breaking
            // both is reported as the identifier it is.
            name: "an out-of-pattern ExternalUserId carrying a forbidden set too",
            features: Some(video_none()),
            external_user_id: "user~both",
            capabilities: Some(send_receive.clone()),
            expected: Expected::Refused(RefusedBy::Request, pattern_message()),
        },
    ];

    let emulator = router();
    for (index, case) in cases.iter().enumerate() {
        for route in ROUTES {
            let name = case.name;
            let token = format!("tok-admit-{index}-{}", route.name());
            let requested = item(case.external_user_id, case.capabilities.clone());
            let answer = admit_one(
                &emulator,
                route,
                &token,
                case.features.clone(),
                &requested,
                name,
            )
            .await;

            match (&case.expected, &answer.outcome) {
                (Expected::Admitted(capabilities), Outcome::Admitted(attendee)) => {
                    assert_eq!(
                        answer.status,
                        200,
                        "case {name:?} ({}): expected 200 for an admitted item, got {}",
                        route.name(),
                        answer.status
                    );
                    assert_eq!(
                        string_member(attendee, "ExternalUserId"),
                        case.external_user_id,
                        "case {name:?} ({}): the attendee names another identity: \
                         {attendee:?}",
                        route.name()
                    );
                    assert_eq!(
                        attendee.get("Capabilities"),
                        Some(capabilities),
                        "case {name:?} ({}): expected the capabilities the rule resolves, \
                         got {attendee:?}",
                        route.name()
                    );
                    let attendee_id = string_member(attendee, "AttendeeId");
                    assert!(
                        is_modelled_guid(&attendee_id),
                        "case {name:?} ({}): AttendeeId {attendee_id:?} is not a GuidString",
                        route.name()
                    );
                    assert!(
                        !string_member(attendee, "JoinToken").is_empty(),
                        "case {name:?} ({}): expected a minted JoinToken, got {attendee:?}",
                        route.name()
                    );
                    // The record the route answered with is the record the store holds:
                    // the mint is the last step of the rule, and it stores what it answers.
                    let meeting_id = answer
                        .meeting_id
                        .as_deref()
                        .unwrap_or_else(|| panic!("case {name:?}: an admitted item has a \
                             meeting to be read back from"));
                    let read_back = call(
                        &emulator,
                        "GET",
                        &format!("/meetings/{meeting_id}/attendees/{attendee_id}"),
                        None,
                    )
                    .await;
                    assert_eq!(
                        read_back.status,
                        200,
                        "case {name:?} ({}): GetAttendee expected 200, got {} with {:?}",
                        route.name(),
                        read_back.status,
                        read_back.body
                    );
                    assert_eq!(
                        read_back.body.get("Attendee"),
                        Some(attendee),
                        "case {name:?} ({}): GetAttendee read back another record: {:?}",
                        route.name(),
                        read_back.body
                    );
                }
                (
                    Expected::Refused(refused_by, message),
                    Outcome::Refused { code, message: served },
                ) => {
                    assert_eq!(
                        answer.status,
                        route.refusal_status(*refused_by),
                        "case {name:?} ({}): expected {} for an item refused by the {:?}, \
                         got {}",
                        route.name(),
                        route.refusal_status(*refused_by),
                        refused_by,
                        answer.status
                    );
                    assert_eq!(
                        code,
                        BAD_REQUEST_CODE,
                        "case {name:?} ({}): expected the refusal's Code, got {code:?}",
                        route.name()
                    );
                    assert_eq!(
                        served,
                        message,
                        "case {name:?} ({}): expected {message:?}, got {served:?}",
                        route.name()
                    );
                    // A refused item creates nobody, whichever route refused it — and a
                    // request refused as a whole minted no meeting to hold anybody.
                    let Some(meeting_id) = answer.meeting_id.as_deref() else {
                        continue;
                    };
                    let listed = call(
                        &emulator,
                        "GET",
                        &format!("/meetings/{meeting_id}/attendees"),
                        None,
                    )
                    .await;
                    let held = listed
                        .body
                        .get("Attendees")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    assert!(
                        held.is_empty(),
                        "case {name:?} ({}): a refused item left {held:?} in the meeting",
                        route.name()
                    );
                }
                (expected, served) => panic!(
                    "case {name:?} ({}): expected {expected:?}, got {served:?}",
                    route.name()
                ),
            }
        }
    }
}

/// Every route judges the values the REQUEST carries before it resolves the `MeetingId`
/// that request names: a call naming both a value its `ExternalUserId` may not hold and a
/// meeting that does not exist is refused for the value, not for the meeting, because the
/// value is wrong whatever the meeting. (A well-formed request naming no meeting is the
/// modelled `NotFoundException`, which the sibling suites pin.)
#[tokio::test]
async fn every_route_judges_the_requests_own_values_before_it_resolves_the_meeting() {
    let emulator = router();
    // A `GuidString` the store holds no meeting under, so the member's own pattern is
    // satisfied and the id simply names nothing.
    let absent = "00000000-0000-4000-8000-000000000000";
    let refused_item = item("user~excluded", None);

    let single = call(
        &emulator,
        "POST",
        &format!("/meetings/{absent}/attendees"),
        Some(&refused_item),
    )
    .await;
    assert_eq!(
        single.status, 400,
        "case \"CreateAttendee\": expected the item's own refusal, got {} with {:?}",
        single.status, single.body
    );
    assert_eq!(
        string_member(&single.body, "Message"),
        pattern_message(),
        "case \"CreateAttendee\": expected the documented pattern refusal, got {:?}",
        single.body
    );

    let batch = call(
        &emulator,
        "POST",
        &format!("/meetings/{absent}/attendees?operation=batch-create"),
        Some(&json!({ "Attendees": [refused_item] })),
    )
    .await;
    assert_eq!(
        batch.status, 400,
        "case \"BatchCreateAttendee\": expected the item's own refusal rather than the \
         absent meeting, got {} with {:?}",
        batch.status, batch.body
    );
    assert_eq!(
        string_member(&batch.body, "Message"),
        pattern_message(),
        "case \"BatchCreateAttendee\": expected the documented pattern refusal, got {:?}",
        batch.body
    );
}

/// `ExternalUserId` is an idempotency token, so one identity gets ONE attendee however
/// often it is named — and a capability set a repeat carries is still judged against the
/// meeting's features, because that refusal is a fact about the REQUEST and not about what
/// the meeting already holds. Every route answers both halves the same way.
#[tokio::test]
async fn a_repeated_identity_gets_one_attendee_and_a_forbidden_set_is_still_refused() {
    let emulator = router();
    let identity = "user-repeated";
    // A set this meeting cannot admit: content reception without video reception.
    let forbidden = capability_set("SendReceive", "None", "Receive");

    for route in ROUTES {
        let token = format!("tok-repeat-{}", route.name());
        let admissible = item(identity, None);
        let repeat = item(identity, Some(forbidden.clone()));

        // The first answer: the attendee this identity was minted.
        let first = admit_one(&emulator, route, &token, None, &admissible, "first create").await;
        let Outcome::Admitted(minted) = &first.outcome else {
            panic!(
                "case \"first create\" ({}): expected the item admitted, got {:?}",
                route.name(),
                first.outcome
            );
        };
        let meeting_id = first
            .meeting_id
            .clone()
            .unwrap_or_else(|| panic!("case \"first create\" ({}): an admitted item has a \
                 meeting", route.name()));

        // The same identity again, through the same route and into the same meeting. The
        // route that mints its own meeting cannot be sent a second call for it, so its
        // repeat is a second item of the ONE request below.
        let repeated = match route {
            Route::CreateAttendee => {
                call(
                    &emulator,
                    "POST",
                    &format!("/meetings/{meeting_id}/attendees"),
                    Some(&admissible),
                )
                .await
            }
            Route::BatchCreateAttendee | Route::CreateMeetingWithAttendees => {
                call(
                    &emulator,
                    "POST",
                    &format!("/meetings/{meeting_id}/attendees?operation=batch-create"),
                    Some(&json!({ "Attendees": [admissible] })),
                )
                .await
            }
        };
        assert_eq!(
            repeated.status,
            200,
            "case \"repeat\" ({}): expected 200, got {} with {:?}",
            route.name(),
            repeated.status,
            repeated.body
        );
        let answered = match route {
            Route::CreateAttendee => repeated.body.get("Attendee").cloned(),
            Route::BatchCreateAttendee | Route::CreateMeetingWithAttendees => repeated
                .body
                .get("Attendees")
                .and_then(Value::as_array)
                .and_then(|attendees| attendees.first().cloned()),
        };
        assert_eq!(
            answered.as_ref(),
            Some(minted),
            "case \"repeat\" ({}): expected the attendee the first call minted, got \
             {answered:?}",
            route.name()
        );
        let listed = call(
            &emulator,
            "GET",
            &format!("/meetings/{meeting_id}/attendees"),
            None,
        )
        .await;
        let held = listed
            .body
            .get("Attendees")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            held.len(),
            1,
            "case \"repeat\" ({}): one identity must hold one attendee, got {held:?}",
            route.name()
        );

        // And the repeat carrying a set the meeting forbids is REFUSED, rather than
        // answered with the stored attendee — the set is judged before the identity is
        // resolved.
        let refused = match route {
            Route::CreateAttendee => {
                let reply = call(
                    &emulator,
                    "POST",
                    &format!("/meetings/{meeting_id}/attendees"),
                    Some(&repeat),
                )
                .await;
                assert_eq!(
                    reply.status,
                    400,
                    "case \"forbidden repeat\" ({}): expected 400, got {} with {:?}",
                    route.name(),
                    reply.status,
                    reply.body
                );
                (
                    string_member(&reply.body, "Code"),
                    string_member(&reply.body, "Message"),
                )
            }
            Route::BatchCreateAttendee | Route::CreateMeetingWithAttendees => {
                let reply = call(
                    &emulator,
                    "POST",
                    &format!("/meetings/{meeting_id}/attendees?operation=batch-create"),
                    Some(&json!({ "Attendees": [repeat] })),
                )
                .await;
                match per_item_outcome("forbidden repeat", route, reply.status, &reply.body) {
                    Outcome::Refused { code, message } => (code, message),
                    admitted => panic!(
                        "case \"forbidden repeat\" ({}): expected the item refused, got \
                         {admitted:?}",
                        route.name()
                    ),
                }
            }
        };
        assert_eq!(
            refused,
            (
                BAD_REQUEST_CODE.to_string(),
                CONTENT_NEEDS_VIDEO_MESSAGE.to_string()
            ),
            "case \"forbidden repeat\" ({}): expected the documented refusal, got {refused:?}",
            route.name()
        );

        // The stored attendee is untouched: changing a capability set is
        // `UpdateAttendeeCapabilities`.
        let still = call(
            &emulator,
            "GET",
            &format!(
                "/meetings/{meeting_id}/attendees/{}",
                string_member(minted, "AttendeeId")
            ),
            None,
        )
        .await;
        assert_eq!(
            still.body.get("Attendee"),
            Some(minted),
            "case \"forbidden repeat\" ({}): the stored attendee changed: {:?}",
            route.name(),
            still.body
        );
    }
}
