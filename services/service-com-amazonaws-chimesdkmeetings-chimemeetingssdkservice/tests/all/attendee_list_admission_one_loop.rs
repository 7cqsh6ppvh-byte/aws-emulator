// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the ONE way a LIST of attendee request items is collected
//! into an answer, driven through BOTH operations that carry such a list.
//!
//! The rule under test: a route that carries a list of attendee items walks the items in
//! request order and sorts each outcome the same way — an admitted item's attendee AS
//! STORED is appended to the answer's `Attendees` in request order, an item the MEETING
//! refuses is appended to the modelled `Errors` list naming the `ExternalUserId` the caller
//! sent and the `Code` of the modelled exception, and neither outcome stops the walk, so the
//! call still answers 200 and still serves every other item. `BatchCreateAttendee` and
//! `CreateMeetingWithAttendees` differ only in which meeting the items go into, never in how
//! an outcome is reported.
//!
//! The table spans the class the rule generalises over: how many items the list carries (1,
//! 3, 4), which positions the refused items occupy (none, first, interleaved, all), which
//! documented capability rule refuses them (a meeting feature forbidding the set, and the
//! content-needs-video rule that holds in a meeting with the documented defaults), and both
//! routes a list can arrive through. The last suite adds the outcome only the
//! already-populated route can present: an item naming an identity the meeting already holds
//! is reported in `Attendees` as the stored attendee and MINTS nobody, so the meeting's
//! attendee count does not move.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over restJson1
//! requests signed for the `chime` signing name — so what is asserted is what an AWS SDK
//! client would see, not an internal return value. The harness and the capability sentences
//! are the sibling suites', so the expected wording lives in exactly one place.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::capability_refusal_message::{
    call, capability_set, new_meeting, router, Reply, CONTENT_NEEDS_VIDEO_MESSAGE,
    VIDEO_MAX_RESOLUTION_NONE_MESSAGE,
};

/// The `Code` every `BadRequestException` of this service carries, which is what the
/// per-item `Errors` entry reports as `ErrorCode`.
const BAD_REQUEST_CODE: &str = "BadRequest";

/// One request item: the identity it names, the capability set it carries (when any), and
/// the sentence the meeting must refuse it with — `None` when the meeting admits it.
struct Item {
    user: &'static str,
    capabilities: Option<Value>,
    refused_with: Option<&'static str>,
}

impl Item {
    /// An item carrying no capability set, which takes the meeting's documented defaults and
    /// so is admitted by every meeting.
    fn admitted(user: &'static str) -> Self {
        Self {
            user,
            capabilities: None,
            refused_with: None,
        }
    }

    /// An item carrying `capabilities`, which the meeting must refuse with `message`.
    fn refused(user: &'static str, capabilities: Value, message: &'static str) -> Self {
        Self {
            user,
            capabilities: Some(capabilities),
            refused_with: Some(message),
        }
    }

    /// The item as the wire carries it.
    fn wire(&self) -> Value {
        let mut item = json!({ "ExternalUserId": self.user });
        if let Some(capabilities) = &self.capabilities {
            item["Capabilities"] = capabilities.clone();
        }
        item
    }
}

/// One row: a list of items and the meeting features it is sent against.
struct Case {
    name: &'static str,
    features: Option<Value>,
    items: Vec<Item>,
}

impl Case {
    fn wire_items(&self) -> Value {
        Value::Array(self.items.iter().map(Item::wire).collect())
    }

    /// The `ExternalUserId`s the meeting must admit, in REQUEST order.
    fn admitted(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|item| item.refused_with.is_none())
            .map(|item| item.user.to_string())
            .collect()
    }

    /// The `ExternalUserId`s the meeting must refuse, with the sentence each is refused
    /// with, in REQUEST order.
    fn refused(&self) -> Vec<(String, &'static str)> {
        self.items
            .iter()
            .filter_map(|item| {
                item.refused_with
                    .map(|message| (item.user.to_string(), message))
            })
            .collect()
    }
}

/// An operation that carries a LIST of attendee items.
#[derive(Debug, Clone, Copy)]
enum Route {
    /// `POST /meetings/{MeetingId}/attendees?operation=batch-create`: items into a meeting
    /// this service already holds.
    BatchCreateAttendee,
    /// `POST /meetings?operation=create-attendees`: items into the meeting the same call
    /// mints.
    CreateMeetingWithAttendees,
}

/// Both routes the collection rule has to agree across.
const ROUTES: [Route; 2] = [
    Route::BatchCreateAttendee,
    Route::CreateMeetingWithAttendees,
];

impl Route {
    fn name(self) -> &'static str {
        match self {
            Route::BatchCreateAttendee => "BatchCreateAttendee",
            Route::CreateMeetingWithAttendees => "CreateMeetingWithAttendees",
        }
    }

    /// Send `case`'s list of items through this route, answering the reply and the
    /// `MeetingId` the attendees ended up in.
    async fn send(self, router: &MultiServiceRouter, case: &Case, token: &str) -> (Reply, String) {
        match self {
            Route::BatchCreateAttendee => {
                let meeting_id = new_meeting(router, token, case.features.clone()).await;
                let reply = call(
                    router,
                    "POST",
                    &format!("/meetings/{meeting_id}/attendees?operation=batch-create"),
                    Some(&json!({ "Attendees": case.wire_items() })),
                )
                .await;
                (reply, meeting_id)
            }
            Route::CreateMeetingWithAttendees => {
                let mut request = json!({
                    "ClientRequestToken": token,
                    "MediaRegion": "us-east-1",
                    "ExternalMeetingId": format!("ext-{token}"),
                    "Attendees": case.wire_items(),
                });
                if let Some(features) = &case.features {
                    request["MeetingFeatures"] = features.clone();
                }
                let reply = call(
                    router,
                    "POST",
                    "/meetings?operation=create-attendees",
                    Some(&request),
                )
                .await;
                let meeting_id = reply
                    .body
                    .get("Meeting")
                    .and_then(|meeting| meeting.get("MeetingId"))
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!(
                            "CreateMeetingWithAttendees returned no MeetingId: {:?}",
                            reply.body
                        )
                    })
                    .to_string();
                (reply, meeting_id)
            }
        }
    }
}

/// A named member of a reply body read as a list.
fn list(reply: &Reply, name: &str, case: &str) -> Vec<Value> {
    match reply.body.get(name) {
        Some(Value::Array(items)) => items.clone(),
        other => panic!("case {case:?}: member `{name}` is not a list: {other:?}"),
    }
}

fn string_member(record: &Value, member: &str, case: &str) -> String {
    record
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: member `{member}` is not a string in {record:?}"))
        .to_string()
}

/// The `ExternalUserId`s of a list of records, in the order the response carries them.
fn external_user_ids(records: &[Value], case: &str) -> Vec<String> {
    records
        .iter()
        .map(|record| string_member(record, "ExternalUserId", case))
        .collect()
}

/// Every `ExternalUserId` the meeting holds, read back through `ListAttendees`.
async fn attendees_in_meeting(
    router: &MultiServiceRouter,
    meeting_id: &str,
    case: &str,
) -> Vec<String> {
    let reply = call(
        router,
        "GET",
        &format!("/meetings/{meeting_id}/attendees?max-results=100"),
        None,
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: ListAttendees expected 200, got {} with {:?}",
        reply.status, reply.body
    );
    let mut found = external_user_ids(&list(&reply, "Attendees", case), case);
    found.sort();
    found
}

/// The cases the collection rule has to answer the same way on both routes.
fn cases() -> Vec<Case> {
    // The meeting feature that makes a video capability asking to send or receive media
    // inadmissible, which is how a row refuses an item without touching the list's own rules.
    let video_none = json!({ "Video": { "MaxResolution": "None" } });
    vec![
        Case {
            name: "one item, admitted",
            features: None,
            items: vec![Item::admitted("solo")],
        },
        Case {
            name: "three items, all admitted",
            features: None,
            items: vec![
                Item::admitted("first"),
                Item::admitted("second"),
                Item::admitted("third"),
            ],
        },
        Case {
            name: "the refused item comes first",
            features: Some(video_none.clone()),
            items: vec![
                Item::refused(
                    "refused-head",
                    capability_set("SendReceive", "SendReceive", "None"),
                    VIDEO_MAX_RESOLUTION_NONE_MESSAGE,
                ),
                Item::admitted("admitted-tail"),
            ],
        },
        Case {
            name: "refused items interleaved with admitted ones",
            features: Some(video_none.clone()),
            items: vec![
                Item::admitted("head"),
                Item::refused(
                    "refused-middle",
                    capability_set("Send", "Receive", "None"),
                    VIDEO_MAX_RESOLUTION_NONE_MESSAGE,
                ),
                Item::admitted("middle"),
                Item::refused(
                    "refused-tail",
                    capability_set("None", "Send", "None"),
                    VIDEO_MAX_RESOLUTION_NONE_MESSAGE,
                ),
            ],
        },
        Case {
            name: "every item refused, in a meeting with the documented defaults",
            features: None,
            items: vec![
                Item::refused(
                    "needs-video-one",
                    capability_set("SendReceive", "None", "Receive"),
                    CONTENT_NEEDS_VIDEO_MESSAGE,
                ),
                Item::refused(
                    "needs-video-two",
                    capability_set("Send", "Send", "SendReceive"),
                    CONTENT_NEEDS_VIDEO_MESSAGE,
                ),
            ],
        },
    ]
}

/// Both routes that carry a list of items collect every outcome of that list the same way:
/// admitted attendees in `Attendees` in request order, refused items in `Errors` in request
/// order, nothing stopping the walk, and exactly the admitted items stored.
#[tokio::test]
async fn both_list_routes_collect_every_outcome_the_same_way() {
    let router = router();

    for (row, case) in cases().into_iter().enumerate() {
        for (index, route) in ROUTES.into_iter().enumerate() {
            let label = format!("{} via {}", case.name, route.name());
            // The token names the row and the route rather than the case's prose, so every
            // create carries a value the modelled `ClientRequestToken` admits.
            let token = format!("tok-{row}-{index}");
            let (reply, meeting_id) = route.send(&router, &case, &token).await;

            // An item the MEETING refuses is reported, not a failure: the call is served.
            assert_eq!(
                reply.status, 200,
                "case {label:?}: expected 200, got {} with {:?}",
                reply.status, reply.body
            );

            let created = list(&reply, "Attendees", &label);
            assert_eq!(
                external_user_ids(&created, &label),
                case.admitted(),
                "case {label:?}: expected the admitted items in request order, got {created:?}"
            );
            for record in &created {
                assert!(
                    !string_member(record, "AttendeeId", &label).is_empty(),
                    "case {label:?}: an admitted attendee carries no AttendeeId: {record:?}"
                );
                assert!(
                    !string_member(record, "JoinToken", &label).is_empty(),
                    "case {label:?}: an admitted attendee carries no JoinToken: {record:?}"
                );
            }

            let errors = list(&reply, "Errors", &label);
            let reported: Vec<(String, String)> = errors
                .iter()
                .map(|entry| {
                    (
                        string_member(entry, "ExternalUserId", &label),
                        string_member(entry, "ErrorMessage", &label),
                    )
                })
                .collect();
            let expected: Vec<(String, String)> = case
                .refused()
                .into_iter()
                .map(|(user, message)| (user, message.to_string()))
                .collect();
            assert_eq!(
                reported, expected,
                "case {label:?}: expected the refused items in request order, got {errors:?}"
            );
            for entry in &errors {
                assert_eq!(
                    string_member(entry, "ErrorCode", &label),
                    BAD_REQUEST_CODE,
                    "case {label:?}: expected the modelled exception's Code, got {entry:?}"
                );
            }

            // The answer is what the store holds: a refused item created nobody.
            let mut stored_expected = case.admitted();
            stored_expected.sort();
            assert_eq!(
                attendees_in_meeting(&router, &meeting_id, &label).await,
                stored_expected,
                "case {label:?}: the meeting must hold exactly the admitted items"
            );
        }
    }
}

/// The outcome only a list sent to an already-populated meeting can present: an item naming
/// an identity the meeting already holds is reported in `Attendees` as THAT attendee and
/// mints nobody, so the meeting's attendee count does not move.
#[tokio::test]
async fn an_item_naming_a_held_identity_mints_nobody() {
    let router = router();
    let meeting_id = new_meeting(&router, "tok-held-identity", None).await;
    let case = "an item naming a held identity";

    let first = call(
        &router,
        "POST",
        &format!("/meetings/{meeting_id}/attendees?operation=batch-create"),
        Some(&json!({ "Attendees": [{ "ExternalUserId": "held" }] })),
    )
    .await;
    assert_eq!(
        first.status, 200,
        "case {case:?}: the first batch expected 200, got {} with {:?}",
        first.status, first.body
    );
    let held = string_member(&list(&first, "Attendees", case)[0], "AttendeeId", case);

    // The same identity again, beside a new one: the held attendee is answered unchanged and
    // only the new identity is minted.
    let second = call(
        &router,
        "POST",
        &format!("/meetings/{meeting_id}/attendees?operation=batch-create"),
        Some(&json!({
            "Attendees": [
                { "ExternalUserId": "held" },
                { "ExternalUserId": "fresh" },
            ]
        })),
    )
    .await;
    assert_eq!(
        second.status, 200,
        "case {case:?}: the second batch expected 200, got {} with {:?}",
        second.status, second.body
    );
    let answered = list(&second, "Attendees", case);
    assert_eq!(
        external_user_ids(&answered, case),
        vec!["held".to_string(), "fresh".to_string()],
        "case {case:?}: expected both items in request order, got {answered:?}"
    );
    assert_eq!(
        string_member(&answered[0], "AttendeeId", case),
        held,
        "case {case:?}: expected the attendee the meeting already held, got {:?}",
        answered[0]
    );
    assert_eq!(
        list(&second, "Errors", case),
        Vec::<Value>::new(),
        "case {case:?}: expected no refusal, got {:?}",
        second.body
    );
    assert_eq!(
        attendees_in_meeting(&router, &meeting_id, case).await,
        vec!["fresh".to_string(), "held".to_string()],
        "case {case:?}: the repeated identity must have minted nobody"
    );
}
