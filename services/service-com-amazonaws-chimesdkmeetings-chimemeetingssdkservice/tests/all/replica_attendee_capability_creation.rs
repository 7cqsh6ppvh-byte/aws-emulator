// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the ONE verdict on whether an attendee's capability set may
//! be written at all, driven through every operation that CREATES attendees.
//!
//! The rule under test: a meeting that replicates another meeting's media (one created with
//! `PrimaryMeetingId`) does not own its attendees' capability set, so EVERY request that
//! explicitly sets a capability set for an attendee of such a meeting is refused with the
//! modelled `BadRequestException` and writes nothing — whichever operation carries the set.
//! The three creation routes (`CreateAttendee`, `BatchCreateAttendee`,
//! `CreateMeetingWithAttendees`) therefore answer a capability-carrying item on a replica
//! exactly as `UpdateAttendeeCapabilities` answers the same set on the same meeting, and a
//! create that carries NO set asks for no such write: it is admitted and takes the meeting's
//! documented defaults. A meeting that replicates nobody is served, so what is asserted is
//! the verdict and not a blanket refusal.
//!
//! Whether the set may be written at all is settled BEFORE the value is judged against the
//! meeting's `MeetingFeatures`, so a set a replica's features would also reject is refused
//! for the replica rather than for the value — which is what the row carrying
//! `Video:MaxResolution:None` pins, against the same set on the primary.
//!
//! The tables span what the rule generalises over: every creation route, the capability sets
//! asked for (receive-only, send-and-receive, no media at all, a mixed set, and one the
//! meeting's features do not admit either), the meeting features that move the features
//! verdict, whether the meeting addressed replicates another, how many items the request
//! carries and WHICH of them carry a set, and — for the agreement property — the same set
//! offered to the create and to the update of the same attendee.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over restJson1
//! requests signed for the `chime` signing name — so what is asserted is what an AWS SDK
//! client would see, not an internal return value. The harness and the capability sentences
//! are the sibling suite's, so the expected wording lives in exactly one place.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::capability_refusal_message::{
    call, capability_set, expected_refusal, get_attendee, new_meeting, router,
    update_capabilities, Reply,
};

/// The sentence this service serves for a call that would set a replica meeting's attendee
/// capabilities. Entirely fixed text for that error class: nothing of the request is in it,
/// which is why the sibling suite that drives the two UPDATE routes matches on the same
/// string.
const REPLICA_REFUSAL: &str = "Cannot set capabilities for replica meeting attendees";

/// The `Code` every `BadRequestException` of this service carries — what a client branches
/// on, and what a per-item `Errors` entry reports as `ErrorCode`.
const BAD_REQUEST_CODE: &str = "BadRequest";

/// The wire error type of the modelled `BadRequestException` (HTTP 400).
const BAD_REQUEST_TYPE: &str = "BadRequestException";

/// The capability set an attendee created without one gets in a meeting with default
/// features: "If you don't specify capabilities, all users have send and receive
/// capabilities on all media channels by default"
/// (`smithy_query(query="doc",shape="CreateAttendeeRequest",member="Capabilities",
/// model_path="services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/smithy-model/com-amazonaws-chimesdkmeetings-chimemeetingssdkservice.json")`).
fn documented_defaults() -> Value {
    capability_set("SendReceive", "SendReceive", "SendReceive")
}

/// An operation an attendee can be created through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// `POST /meetings/{MeetingId}/attendees`: ONE item, so a refusal fails the whole call.
    CreateAttendee,
    /// `POST /meetings/{MeetingId}/attendees?operation=batch-create`: items into a meeting
    /// this service already holds, a refused item reported in the modelled `Errors` list.
    BatchCreateAttendee,
    /// `POST /meetings?operation=create-attendees`: items into the meeting the same call
    /// mints, a refused item reported the same way.
    CreateMeetingWithAttendees,
}

/// Every creation route the rule has to agree across.
const ROUTES: [Route; 3] = [
    Route::CreateAttendee,
    Route::BatchCreateAttendee,
    Route::CreateMeetingWithAttendees,
];

/// The routes that carry a LIST of items, which is what the mixed-request table needs.
const BATCH_ROUTES: [Route; 2] = [Route::BatchCreateAttendee, Route::CreateMeetingWithAttendees];

impl Route {
    fn name(self) -> &'static str {
        match self {
            Route::CreateAttendee => "CreateAttendee",
            Route::BatchCreateAttendee => "BatchCreateAttendee",
            Route::CreateMeetingWithAttendees => "CreateMeetingWithAttendees",
        }
    }
}

/// Whether the meeting an item lands in replicates another meeting's media.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A meeting created with no `PrimaryMeetingId`: its attendees' capabilities are its own
    /// to set.
    Own,
    /// A meeting created WITH `PrimaryMeetingId` — a replica of that primary.
    Replica,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Own => "a meeting that replicates nobody",
            Kind::Replica => "a replica meeting",
        }
    }
}

/// One item of a creation request as the wire carries it; `capabilities` is `None` for an
/// item that asks for no capability write at all.
fn item(external_user_id: &str, capabilities: Option<&Value>) -> Value {
    let mut item = json!({ "ExternalUserId": external_user_id });
    if let Some(capabilities) = capabilities {
        item["Capabilities"] = capabilities.clone();
    }
    item
}

/// A named member of a JSON record, as a string.
fn string_member(record: &Value, member: &str) -> String {
    record
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("member `{member}` is not a string in {record:?}"))
        .to_string()
}

/// Create a meeting replicating `primary`, with `features` when the row names any, and
/// answer its minted `MeetingId`.
///
/// `CreateMeetingRequest$PrimaryMeetingId` is what makes a meeting a replica of another
/// ("When specified, replicates the media from the primary meeting to the new meeting",
/// `smithy_query(query="doc",shape="CreateMeetingRequest",member="PrimaryMeetingId")`), so
/// the meeting's own projection is read back to confirm the row really is about a replica.
async fn new_replica(
    router: &MultiServiceRouter,
    token: &str,
    primary: &str,
    features: Option<Value>,
) -> String {
    let mut request = json!({
        "ClientRequestToken": token,
        "MediaRegion": "us-east-1",
        "ExternalMeetingId": format!("ext-{token}"),
        "PrimaryMeetingId": primary,
    });
    if let Some(features) = features {
        request["MeetingFeatures"] = features;
    }
    let reply = call(router, "POST", "/meetings", Some(&request)).await;
    assert_eq!(
        reply.status, 200,
        "CreateMeeting {token:?} replicating {primary:?}: expected 200, got {} with {:?}",
        reply.status, reply.body
    );
    let replica = string_member(
        reply
            .body
            .get("Meeting")
            .unwrap_or_else(|| panic!("CreateMeeting {token:?} returned no Meeting")),
        "MeetingId",
    );
    let read_back = call(router, "GET", &format!("/meetings/{replica}"), None).await;
    assert_eq!(
        read_back
            .body
            .get("Meeting")
            .and_then(|meeting| meeting.get("PrimaryMeetingId"))
            .and_then(Value::as_str),
        Some(primary),
        "GetMeeting must report the PrimaryMeetingId the replica was created with, got {:?}",
        read_back.body
    );
    replica
}

/// The answer one creation route gave, together with the meeting its items landed in.
#[derive(Debug)]
struct RouteAnswer {
    meeting_id: String,
    reply: Reply,
}

/// Send `items` through `route` into a meeting of `kind`, replicating `primary` when the row
/// is about a replica, with `features` when it names any.
///
/// The two routes that add to a STORED meeting create it first; `CreateMeetingWithAttendees`
/// creates it in the very call that carries the items, which is the case where the meeting
/// the verdict is about does not exist until the items are admitted.
async fn create_through(
    router: &MultiServiceRouter,
    route: Route,
    token: &str,
    kind: Kind,
    primary: &str,
    features: Option<Value>,
    items: &[Value],
) -> RouteAnswer {
    match route {
        Route::CreateAttendee => {
            assert_eq!(
                items.len(),
                1,
                "{} carries exactly one item, got {items:?}",
                route.name()
            );
            let meeting_id = match kind {
                Kind::Own => new_meeting(router, token, features).await,
                Kind::Replica => new_replica(router, token, primary, features).await,
            };
            let reply = call(
                router,
                "POST",
                &format!("/meetings/{meeting_id}/attendees"),
                Some(&items[0]),
            )
            .await;
            RouteAnswer { meeting_id, reply }
        }
        Route::BatchCreateAttendee => {
            let meeting_id = match kind {
                Kind::Own => new_meeting(router, token, features).await,
                Kind::Replica => new_replica(router, token, primary, features).await,
            };
            let reply = call(
                router,
                "POST",
                &format!("/meetings/{meeting_id}/attendees?operation=batch-create"),
                Some(&json!({ "Attendees": items })),
            )
            .await;
            RouteAnswer { meeting_id, reply }
        }
        Route::CreateMeetingWithAttendees => {
            let mut request = json!({
                "ClientRequestToken": token,
                "MediaRegion": "us-east-1",
                "ExternalMeetingId": format!("ext-{token}"),
                "Attendees": items,
            });
            if let Some(features) = features {
                request["MeetingFeatures"] = features;
            }
            if kind == Kind::Replica {
                request["PrimaryMeetingId"] = json!(primary);
            }
            let reply = call(
                router,
                "POST",
                "/meetings?operation=create-attendees",
                Some(&request),
            )
            .await;
            let meeting_id = string_member(
                reply
                    .body
                    .get("Meeting")
                    .unwrap_or_else(|| panic!("CreateMeetingWithAttendees returned no Meeting")),
                "MeetingId",
            );
            RouteAnswer { meeting_id, reply }
        }
    }
}

/// Assert that `answer` refused the single item it carried with `message`, in the shape the
/// route reports a refusal in: the single-item route fails the whole call with the modelled
/// `BadRequestException`, while a batch route serves the call and reports the item in its
/// modelled `Errors` list, naming the `ExternalUserId` the caller sent.
fn assert_item_refused(case: &str, route: Route, user: &str, answer: &RouteAnswer, message: &str) {
    let reply = &answer.reply;
    match route {
        Route::CreateAttendee => {
            assert_eq!(
                (reply.status, reply.error_code.as_deref()),
                (400, Some(BAD_REQUEST_TYPE)),
                "case {case:?} ({}): expected the modelled 400 {BAD_REQUEST_TYPE}, got {} {:?} \
                 with {:?}",
                route.name(),
                reply.status,
                reply.error_code,
                reply.body
            );
            assert_eq!(
                (
                    reply.body.get("Code").and_then(Value::as_str),
                    reply.message().as_deref(),
                ),
                (Some(BAD_REQUEST_CODE), Some(message)),
                "case {case:?} ({}): expected Code {BAD_REQUEST_CODE:?} and Message \
                 {message:?}, got {:?}",
                route.name(),
                reply.body
            );
        }
        Route::BatchCreateAttendee | Route::CreateMeetingWithAttendees => {
            assert_eq!(
                (reply.status, reply.error_code.as_deref()),
                (200, None),
                "case {case:?} ({}): a per-item refusal is reported in Errors, so the call \
                 itself is served; got {} {:?} with {:?}",
                route.name(),
                reply.status,
                reply.error_code,
                reply.body
            );
            let errors = reply
                .body
                .get("Errors")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                errors.len(),
                1,
                "case {case:?} ({}): expected exactly one Errors entry, got {errors:?}",
                route.name()
            );
            assert_eq!(
                (
                    string_member(&errors[0], "ExternalUserId"),
                    string_member(&errors[0], "ErrorCode"),
                    string_member(&errors[0], "ErrorMessage"),
                ),
                (
                    user.to_string(),
                    BAD_REQUEST_CODE.to_string(),
                    message.to_string(),
                ),
                "case {case:?} ({}): expected the item {user:?} refused as \
                 {BAD_REQUEST_CODE:?} / {message:?}, got {:?}",
                route.name(),
                errors[0]
            );
            let attendees = reply
                .body
                .get("Attendees")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            assert!(
                attendees.is_empty(),
                "case {case:?} ({}): a refused item must create nobody, got {attendees:?}",
                route.name()
            );
        }
    }
}

/// Assert that `answer` admitted the single item it carried, and answer the `Attendee`
/// record it reported.
fn assert_item_admitted(case: &str, route: Route, answer: &RouteAnswer) -> Value {
    let reply = &answer.reply;
    assert_eq!(
        (reply.status, reply.error_code.as_deref()),
        (200, None),
        "case {case:?} ({}): expected the modelled 200, got {} {:?} with {:?}",
        route.name(),
        reply.status,
        reply.error_code,
        reply.body
    );
    match route {
        Route::CreateAttendee => reply
            .body
            .get("Attendee")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: no Attendee in {:?}", reply.body)),
        Route::BatchCreateAttendee | Route::CreateMeetingWithAttendees => {
            let errors = reply
                .body
                .get("Errors")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            assert!(
                errors.is_empty(),
                "case {case:?} ({}): expected no refusal, got {errors:?}",
                route.name()
            );
            let attendees = reply
                .body
                .get("Attendees")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                attendees.len(),
                1,
                "case {case:?} ({}): expected exactly one admitted attendee, got {attendees:?}",
                route.name()
            );
            attendees[0].clone()
        }
    }
}

/// The attendees the meeting HOLDS, keyed by `ExternalUserId`, read back through
/// `ListAttendees` — the store's own answer, not the creating call's.
async fn held_attendees(router: &MultiServiceRouter, meeting_id: &str) -> BTreeMap<String, Value> {
    let reply = call(
        router,
        "GET",
        &format!("/meetings/{meeting_id}/attendees"),
        None,
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "ListAttendees {meeting_id:?}: expected 200, got {} with {:?}",
        reply.status, reply.body
    );
    reply
        .body
        .get("Attendees")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|attendee| (string_member(&attendee, "ExternalUserId"), attendee))
        .collect()
}

/// The capability set the store holds for one attendee, read back through `GetAttendee`.
async fn stored_set(router: &MultiServiceRouter, meeting_id: &str, attendee_id: &str) -> Value {
    let reply = get_attendee(router, meeting_id, attendee_id).await;
    assert_eq!(
        reply.status, 200,
        "GetAttendee {attendee_id:?}: expected 200, got {} with {:?}",
        reply.status, reply.body
    );
    reply
        .body
        .get("Attendee")
        .and_then(|attendee| attendee.get("Capabilities"))
        .cloned()
        .unwrap_or(Value::Null)
}

/// One row of the capability-set table: the set a creation item carries, the meeting features
/// it is offered under, and that meeting's effective maximum resolutions — which is what
/// decides whether a meeting of its OWN would admit the set
/// ([`expected_refusal`]).
struct SetRow {
    name: &'static str,
    capabilities: Value,
    features: Option<Value>,
    video_resolution: &'static str,
    content_resolution: &'static str,
}

/// The sets the table spans, under the feature configurations that move the features
/// verdict.
///
/// The documented default maximum resolutions are `HD` for video and `FHD` for content
/// (`VideoFeatures$MaxResolution` / `ContentFeatures$MaxResolution`, "Defaults to …"), so a
/// default-features meeting of its own admits every one of the first four sets; the last row
/// is a set NO meeting with those features admits, which is what pins that the replica
/// verdict is reached first.
fn set_rows() -> Vec<SetRow> {
    vec![
        SetRow {
            name: "receive only",
            capabilities: capability_set("Receive", "Receive", "Receive"),
            features: None,
            video_resolution: "HD",
            content_resolution: "FHD",
        },
        SetRow {
            name: "send and receive on every channel",
            capabilities: capability_set("SendReceive", "SendReceive", "SendReceive"),
            features: None,
            video_resolution: "HD",
            content_resolution: "FHD",
        },
        SetRow {
            name: "no media at all",
            capabilities: capability_set("None", "None", "None"),
            features: None,
            video_resolution: "HD",
            content_resolution: "FHD",
        },
        SetRow {
            name: "audio send only, no video or content",
            capabilities: capability_set("Send", "None", "None"),
            features: None,
            video_resolution: "HD",
            content_resolution: "FHD",
        },
        SetRow {
            name: "video the meeting's features do not admit either",
            capabilities: capability_set("SendReceive", "Send", "None"),
            features: Some(json!({ "Video": { "MaxResolution": "None" } })),
            video_resolution: "None",
            content_resolution: "FHD",
        },
    ]
}

/// RULE: a meeting that replicates another's media does not own its attendees' capability
/// set, so every creation request that explicitly sets one for such a meeting is refused with
/// the modelled `BadRequestException` and stores nobody — while the same request against a
/// meeting that replicates nobody is served and stores exactly the set it asked for (or, when
/// the meeting's own features do not admit the set, refuses it for THAT reason, which is the
/// verdict reached only after the replica one).
#[tokio::test]
async fn every_creation_route_refuses_a_capability_set_on_a_replica_meeting() {
    let router = router();
    let primary = new_meeting(&router, "tok-primary", None).await;

    for (row_index, row) in set_rows().into_iter().enumerate() {
        for (route_index, route) in ROUTES.into_iter().enumerate() {
            let user = format!("user-{row_index}-{route_index}");
            let item = item(&user, Some(&row.capabilities));

            // The replica: refused for being a replica, whatever its features say about the
            // value, and nothing is stored.
            let case = format!("{} on a replica, {}", row.name, route.name());
            let answer = create_through(
                &router,
                route,
                &format!("tok-r-{row_index}-{route_index}"),
                Kind::Replica,
                &primary,
                row.features.clone(),
                std::slice::from_ref(&item),
            )
            .await;
            assert_item_refused(&case, route, &user, &answer, REPLICA_REFUSAL);
            let held = held_attendees(&router, &answer.meeting_id).await;
            assert!(
                held.is_empty(),
                "case {case:?}: a refused create must leave the replica holding no attendee, \
                 got {held:?}"
            );

            // The same request against a meeting that replicates nobody: the verdict is the
            // one its own features give.
            let case = format!("{} on a meeting of its own, {}", row.name, route.name());
            let answer = create_through(
                &router,
                route,
                &format!("tok-o-{row_index}-{route_index}"),
                Kind::Own,
                &primary,
                row.features.clone(),
                std::slice::from_ref(&item),
            )
            .await;
            let video = string_member(&row.capabilities, "Video");
            let content = string_member(&row.capabilities, "Content");
            match expected_refusal(
                &video,
                &content,
                row.video_resolution,
                row.content_resolution,
            ) {
                Some(message) => {
                    assert_item_refused(&case, route, &user, &answer, message);
                }
                None => {
                    let attendee = assert_item_admitted(&case, route, &answer);
                    let attendee_id = string_member(&attendee, "AttendeeId");
                    let stored = stored_set(&router, &answer.meeting_id, &attendee_id).await;
                    assert_eq!(
                        stored, row.capabilities,
                        "case {case:?}: expected the stored set {:?}, got {stored:?}",
                        row.capabilities
                    );
                }
            }
        }
    }
}

/// RULE (the other half): an item that carries NO capability set asks for no capability
/// write, so a replica admits it exactly as any other meeting does, and the attendee takes
/// the documented defaults — which is what keeps a replica a meeting attendees can be created
/// in at all.
#[tokio::test]
async fn a_replica_admits_a_create_that_asks_for_no_capability_set() {
    let router = router();
    let primary = new_meeting(&router, "tok-primary", None).await;

    for (route_index, route) in ROUTES.into_iter().enumerate() {
        for (kind_index, kind) in [Kind::Own, Kind::Replica].into_iter().enumerate() {
            let user = format!("user-{route_index}-{kind_index}");
            let case = format!("no capability set on {}, {}", kind.name(), route.name());
            let answer = create_through(
                &router,
                route,
                &format!("tok-d-{route_index}-{kind_index}"),
                kind,
                &primary,
                None,
                &[item(&user, None)],
            )
            .await;
            let attendee = assert_item_admitted(&case, route, &answer);
            let attendee_id = string_member(&attendee, "AttendeeId");
            let stored = stored_set(&router, &answer.meeting_id, &attendee_id).await;
            assert_eq!(
                stored,
                documented_defaults(),
                "case {case:?}: expected the documented defaults {:?}, got {stored:?}",
                documented_defaults()
            );
            let held = held_attendees(&router, &answer.meeting_id).await;
            assert!(
                held.contains_key(&user),
                "case {case:?}: the meeting must hold the admitted attendee {user:?}, got \
                 {held:?}"
            );
        }
    }
}

/// RULE applied per ITEM: the refusal follows from the item carrying a set, so a list that
/// mixes items carrying one with items carrying none is served for the latter and reports
/// only the former in the modelled `Errors` list.
///
/// The rows span how many items the request carries and WHICH of them carry a set: the first,
/// the last, every one, and none.
#[tokio::test]
async fn a_batch_on_a_replica_serves_only_the_items_that_ask_for_no_set() {
    let router = router();
    let primary = new_meeting(&router, "tok-primary", None).await;
    let requested = capability_set("Receive", "Receive", "Receive");

    // (case, how many items, which of them carry a capability set).
    let rows: Vec<(&str, usize, &[usize])> = vec![
        ("three items, the first carries a set", 3, &[0]),
        ("three items, the last carries a set", 3, &[2]),
        ("three items, the middle one carries a set", 3, &[1]),
        ("three items, two of them carry a set", 3, &[0, 2]),
        ("three items, all carry a set", 3, &[0, 1, 2]),
        ("three items, none carries a set", 3, &[]),
        ("one item carrying a set", 1, &[0]),
        ("one item carrying none", 1, &[]),
    ];

    for (row_index, (case_name, count, carrying)) in rows.into_iter().enumerate() {
        for (route_index, route) in BATCH_ROUTES.into_iter().enumerate() {
            let case = format!("{case_name}, {}", route.name());
            let users: Vec<String> = (0..count)
                .map(|index| format!("user-{row_index}-{route_index}-{index}"))
                .collect();
            let items: Vec<Value> = users
                .iter()
                .enumerate()
                .map(|(index, user)| {
                    item(
                        user,
                        carrying.contains(&index).then_some(&requested),
                    )
                })
                .collect();
            let answer = create_through(
                &router,
                route,
                &format!("tok-m-{row_index}-{route_index}"),
                Kind::Replica,
                &primary,
                None,
                &items,
            )
            .await;
            let reply = &answer.reply;
            assert_eq!(
                (reply.status, reply.error_code.as_deref()),
                (200, None),
                "case {case:?}: a per-item refusal leaves the call served, got {} {:?} with \
                 {:?}",
                reply.status,
                reply.error_code,
                reply.body
            );

            // Exactly the items that carried a set are refused, each with the one sentence.
            let refused: BTreeMap<String, String> = reply
                .body
                .get("Errors")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|entry| {
                    assert_eq!(
                        string_member(&entry, "ErrorCode"),
                        BAD_REQUEST_CODE,
                        "case {case:?}: expected ErrorCode {BAD_REQUEST_CODE:?}, got {entry:?}"
                    );
                    (
                        string_member(&entry, "ExternalUserId"),
                        string_member(&entry, "ErrorMessage"),
                    )
                })
                .collect();
            let expected_refused: BTreeMap<String, String> = carrying
                .iter()
                .map(|index| (users[*index].clone(), REPLICA_REFUSAL.to_string()))
                .collect();
            assert_eq!(
                refused, expected_refused,
                "case {case:?}: expected {expected_refused:?} refused, got {refused:?}"
            );

            // And exactly the rest were created, holding the meeting's defaults — read back
            // from the STORE, not from the creating call's answer.
            let held = held_attendees(&router, &answer.meeting_id).await;
            let expected_held: Vec<String> = users
                .iter()
                .enumerate()
                .filter(|(index, _)| !carrying.contains(index))
                .map(|(_, user)| user.clone())
                .collect();
            assert_eq!(
                held.keys().cloned().collect::<Vec<String>>(),
                expected_held,
                "case {case:?}: expected the meeting to hold {expected_held:?}, got {:?}",
                held.keys().collect::<Vec<&String>>()
            );
            for user in &expected_held {
                let attendee_id = string_member(&held[user], "AttendeeId");
                let stored = stored_set(&router, &answer.meeting_id, &attendee_id).await;
                assert_eq!(
                    stored,
                    documented_defaults(),
                    "case {case:?}: attendee {user:?} asked for no set, so it must hold the \
                     documented defaults {:?}, got {stored:?}",
                    documented_defaults()
                );
            }
        }
    }
}

/// INVARIANT: one verdict decides whether an attendee's capability set may be written, so a
/// CREATE that installs a set and an UPDATE that installs the same set on the same meeting
/// agree — both are served, or both are refused with the same sentence. A set no update could
/// install can therefore never be found on a stored attendee.
#[tokio::test]
async fn a_create_and_an_update_agree_on_whether_a_set_may_be_written() {
    let router = router();
    let primary = new_meeting(&router, "tok-primary", None).await;

    for (row_index, row) in set_rows().into_iter().enumerate() {
        for (kind_index, kind) in [Kind::Own, Kind::Replica].into_iter().enumerate() {
            for (route_index, route) in ROUTES.into_iter().enumerate() {
                let case = format!(
                    "{} on {}, created through {}",
                    row.name,
                    kind.name(),
                    route.name()
                );
                let token = format!("tok-a-{row_index}-{kind_index}-{route_index}");

                // The create: the item carries the set.
                let setter = format!("setter-{row_index}-{kind_index}-{route_index}");
                let created = create_through(
                    &router,
                    route,
                    &token,
                    kind,
                    &primary,
                    row.features.clone(),
                    &[item(&setter, Some(&row.capabilities))],
                )
                .await;
                let create_refusal = match route {
                    Route::CreateAttendee => (created.reply.status != 200)
                        .then(|| created.reply.message().unwrap_or_default()),
                    Route::BatchCreateAttendee | Route::CreateMeetingWithAttendees => created
                        .reply
                        .body
                        .get("Errors")
                        .and_then(Value::as_array)
                        .and_then(|errors| errors.first().cloned())
                        .map(|entry| string_member(&entry, "ErrorMessage")),
                };

                // The update: an attendee of the SAME meeting, created without a set (so
                // its own creation asked for no capability write), then asked for exactly
                // the set the create offered.
                let updated_user = format!("updated-{row_index}-{kind_index}-{route_index}");
                let joining = call(
                    &router,
                    "POST",
                    &format!("/meetings/{}/attendees", created.meeting_id),
                    Some(&item(&updated_user, None)),
                )
                .await;
                assert_eq!(
                    joining.status, 200,
                    "case {case:?}: an attendee carrying no set must be admitted, got {} with \
                     {:?}",
                    joining.status, joining.body
                );
                let attendee_id = string_member(
                    joining
                        .body
                        .get("Attendee")
                        .unwrap_or_else(|| panic!("case {case:?}: no Attendee in {:?}", joining.body)),
                    "AttendeeId",
                );
                // The set that attendee holds before any update: the meeting's own
                // defaults, which is what a refused update has to leave in place.
                let before = stored_set(&router, &created.meeting_id, &attendee_id).await;
                let update = update_capabilities(
                    &router,
                    &created.meeting_id,
                    &attendee_id,
                    &row.capabilities,
                )
                .await;
                let update_refusal =
                    (update.status != 200).then(|| update.message().unwrap_or_default());

                assert_eq!(
                    create_refusal, update_refusal,
                    "case {case:?}: the create and the update must agree on the set {:?}; the \
                     create answered {create_refusal:?} and the update {update_refusal:?}",
                    row.capabilities
                );
                // Whatever the verdict, the stored set is one the update route could have
                // installed: a refused pair left the set the attendee already held, a served
                // pair the requested one.
                let stored = stored_set(&router, &created.meeting_id, &attendee_id).await;
                let expected = if update_refusal.is_some() {
                    before.clone()
                } else {
                    row.capabilities.clone()
                };
                assert_eq!(
                    stored, expected,
                    "case {case:?}: expected the stored set {expected:?}, got {stored:?}"
                );
            }
        }
    }
}
