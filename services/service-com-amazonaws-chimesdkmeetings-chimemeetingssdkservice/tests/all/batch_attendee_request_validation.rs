// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of WHAT a list of attendee items is judged for before any
//! attendee is created, and of what a request refused that way leaves behind.
//!
//! The rule under test: an operation that takes a list of attendee items judges the REQUEST
//! before it resolves or mints anything, and anything the request itself got wrong refuses
//! the WHOLE call and creates nobody — neither the offending item, nor the items beside it,
//! nor (for the call that would mint its own meeting) the meeting. Two rules are judged
//! there:
//!
//! 1. the rules the model documents on each item's `ExternalUserId` — the character pattern
//!    and the reserved prefix
//!    (`smithy_query(query="shape",shape="CreateAttendeeRequestItem",
//!    model_path="services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/smithy-model/com-amazonaws-chimesdkmeetings-chimemeetingssdkservice.json")`
//!    -> "Pattern: `[-_&@+=,(){}\[\]\/«».:|'\"#a-zA-Z0-9À-ÿ\s]*`" and "Values that begin
//!    with `aws:` are reserved. You can't configure a value that uses this prefix. Case
//!    insensitive.") — refused with the MODELLED `BadRequestException` (HTTP 400,
//!    `smithy_query(query="operation",operation="BatchCreateAttendee")`), whose body carries
//!    that structure's own members: `Code`, `Message` and the `RequestId` of the refused
//!    call;
//! 2. whether the list names one attendee more than once — a rule the model cannot express
//!    (nothing marks the list `@uniqueItems`), so the boundary validator passes it and the
//!    refusal is the one such a validator answers: HTTP 400 under the generic client-input
//!    class, carrying the sentence alone in the member that validator writes it in.
//!
//! What the MEETING refuses about an otherwise well-formed item — a capability set its
//! features forbid — is the other class of answer entirely: it is reported per item in the
//! modelled `Errors` list while the rest of the request is served, which the sibling suites
//! pin. This suite is about the request.
//!
//! The rows span what the rule generalises over: which of the two request rules the list
//! breaks, the FORM of the offending value (the bare reserved prefix, the prefix in upper
//! and mixed case, ASCII punctuation the documented class omits, a code point just outside
//! the `À-ÿ` range it lists), WHERE in the list the offending item sits (first, between
//! others, last), how long the list is (one item up to four), how many times a repeat
//! occurs, and a list that breaks both rules at once. Two rows break neither, so the table
//! also shows what a well-formed list is still served. Every row is driven through both
//! operations that take such a list — `BatchCreateAttendee`, against a meeting that already
//! holds an attendee, and `CreateMeetingWithAttendees`, which would mint the meeting in the
//! same call.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over restJson1
//! requests signed for the `chime` signing name — so what is asserted is what an AWS SDK
//! client would see, not an internal return value. The harness is the sibling suite's.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::capability_refusal_message::{call, new_attendee, new_meeting, router, Reply};

/// The prefix the model reserves in `ExternalUserId`, as its documentation writes it (see
/// the module header for the `smithy_query` call).
const RESERVED_PREFIX: &str = "aws:";

/// The character class the same documentation states for that member, quoted as it writes
/// it.
const DOCUMENTED_PATTERN: &str = r##"[-_&@+=,(){}\[\]\/«».:|'"#a-zA-Z0-9À-ÿ\s]*"##;

/// The `Code` every `BadRequestException` of this service carries, which is what a client
/// branches on.
const BAD_REQUEST_CODE: &str = "BadRequest";

/// The error SHAPE a refusal of the modelled client-input class is named by on the wire.
const BAD_REQUEST_SHAPE: &str = "BadRequestException";

/// The error class the boundary validator's own refusals are named by.
const VALIDATION_SHAPE: &str = "ValidationException";

/// The sentence a list naming one attendee more than once is refused with: FIXED text,
/// carrying neither the repeated identity (the member is `@sensitive`) nor how many times
/// it was named.
const DUPLICATE_ATTENDEE_ITEMS: &str = "Provided list of attendee items contains duplicates";

/// How this service words the refusal of a value in the reserved namespace: fixed text
/// apart from the input member it names.
fn reserved_prefix_message() -> String {
    format!("Validation error for ExternalUserId, prefix '{RESERVED_PREFIX}' is reserved.")
}

/// How it words the refusal of a value carrying a character the documented class excludes.
fn pattern_message() -> String {
    format!(
        "Validation error for ExternalUserId, value must match the pattern \
         '{DOCUMENTED_PATTERN}'."
    )
}

/// What the rule says a list of items earns.
#[derive(Debug)]
enum Expected {
    /// The whole call is refused for a rule the model documents on a member, with this
    /// sentence, in the modelled structure's own envelope.
    Member(String),
    /// The whole call is refused because the list repeats an attendee, in the boundary
    /// validator's envelope.
    Duplicates,
    /// The list is well formed and every item is created.
    Served,
}

/// One row: the list of `ExternalUserId`s a request carries and the answer it owes.
struct Row {
    name: &'static str,
    items: Vec<String>,
    expected: Expected,
}

/// The identity the meeting a batch is sent to already holds an attendee for, which a
/// refused batch must leave exactly as it was.
const PRESENT: &str = "user-already-present";

/// Build the table. Written as a function so the two refusal sentences are computed once.
fn rows() -> Vec<Row> {
    // One excluded ASCII character, and one code point immediately outside the `À-ÿ` range
    // the documented class lists (`¿` is `À` - 1), so the table does not rest on a single
    // excluded character.
    let out_of_pattern_first = "$user-dollar".to_string();
    let out_of_pattern_inside = "user~tilde".to_string();
    let out_of_pattern_edge = "¿user-just-outside".to_string();

    vec![
        Row {
            name: "the bare reserved prefix, the only item",
            items: vec![RESERVED_PREFIX.to_string()],
            expected: Expected::Member(reserved_prefix_message()),
        },
        Row {
            name: "the reserved prefix in upper case, first of two",
            items: vec!["AWS:builder-identity".to_string(), "user-beside".to_string()],
            expected: Expected::Member(reserved_prefix_message()),
        },
        Row {
            name: "the reserved prefix in mixed case, last of three",
            items: vec![
                "user-one".to_string(),
                "user-two".to_string(),
                "aWs:builder-identity".to_string(),
            ],
            expected: Expected::Member(reserved_prefix_message()),
        },
        Row {
            name: "the reserved prefix between two admitted identities",
            items: vec![
                "user-one".to_string(),
                "Aws:builder-identity".to_string(),
                "user-three".to_string(),
            ],
            expected: Expected::Member(reserved_prefix_message()),
        },
        Row {
            name: "an excluded character first in the value, first of two",
            items: vec![out_of_pattern_first, "user-beside".to_string()],
            expected: Expected::Member(pattern_message()),
        },
        Row {
            name: "an excluded character inside the value, last of three",
            items: vec![
                "user-one".to_string(),
                "user-two".to_string(),
                out_of_pattern_inside,
            ],
            expected: Expected::Member(pattern_message()),
        },
        Row {
            name: "a code point just outside the documented range, alone",
            items: vec![out_of_pattern_edge],
            expected: Expected::Member(pattern_message()),
        },
        Row {
            name: "the same identity twice, a list of two",
            items: vec!["user-repeat".to_string(), "user-repeat".to_string()],
            expected: Expected::Duplicates,
        },
        Row {
            name: "a repeat at the end of a list of four",
            items: vec![
                "user-one".to_string(),
                "user-two".to_string(),
                "user-three".to_string(),
                "user-two".to_string(),
            ],
            expected: Expected::Duplicates,
        },
        Row {
            name: "one identity named three times among others",
            items: vec![
                "user-repeat".to_string(),
                "user-one".to_string(),
                "user-repeat".to_string(),
                "user-repeat".to_string(),
            ],
            expected: Expected::Duplicates,
        },
        Row {
            name: "an identity the meeting already holds, named twice",
            items: vec![PRESENT.to_string(), PRESENT.to_string()],
            expected: Expected::Duplicates,
        },
        Row {
            // Both rules broken at once: the member rule is read over every item before the
            // list's own, so a caller is told about the value it may not send.
            name: "a reserved value, repeated",
            items: vec![
                "aws:builder-identity".to_string(),
                "aws:builder-identity".to_string(),
            ],
            expected: Expected::Member(reserved_prefix_message()),
        },
        Row {
            name: "one well-formed identity",
            items: vec!["user-alone".to_string()],
            expected: Expected::Served,
        },
        Row {
            name: "three distinct well-formed identities",
            items: vec![
                "user-one".to_string(),
                "user-two".to_string(),
                "user-three".to_string(),
            ],
            expected: Expected::Served,
        },
    ]
}

/// The items of a request as the wire carries them.
fn items_of(row: &Row) -> Value {
    Value::Array(
        row.items
            .iter()
            .map(|user| json!({ "ExternalUserId": user }))
            .collect(),
    )
}

/// Ask `BatchCreateAttendee` to add `items` to a meeting this service already holds.
async fn batch_create(router: &MultiServiceRouter, meeting_id: &str, items: &Value) -> Reply {
    call(
        router,
        "POST",
        &format!("/meetings/{meeting_id}/attendees?operation=batch-create"),
        Some(&json!({ "Attendees": items })),
    )
    .await
}

/// Ask `CreateMeetingWithAttendees` for a meeting holding `items`.
async fn create_meeting_with(
    router: &MultiServiceRouter,
    token: &str,
    items: &Value,
) -> Reply {
    call(
        router,
        "POST",
        "/meetings?operation=create-attendees",
        Some(&json!({
            "ClientRequestToken": token,
            "MediaRegion": "us-east-1",
            "ExternalMeetingId": format!("ext-{token}"),
            "Attendees": items,
        })),
    )
    .await
}

/// The `ExternalUserId`s `ListAttendees` reports for `meeting_id`, in the order it pages
/// them.
async fn listed_identities(router: &MultiServiceRouter, meeting_id: &str) -> Vec<String> {
    let reply = call(
        router,
        "GET",
        &format!("/meetings/{meeting_id}/attendees?MaxResults=100"),
        None,
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "ListAttendees({meeting_id}): expected 200, got {} with {:?}",
        reply.status, reply.body
    );
    reply
        .body
        .get("Attendees")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|attendee| {
            attendee
                .get("ExternalUserId")
                .and_then(Value::as_str)
                .unwrap_or("<no ExternalUserId>")
                .to_string()
        })
        .collect()
}

/// A member rule's refusal, as the modelled structure's own envelope carries it: the status
/// the model declares, the shape a client resolves the class from, and the structure's
/// `Code`, `Message` and `RequestId` members.
fn assert_member_refusal(reply: &Reply, case: &str, operation: &str, message: &str) {
    assert_eq!(
        (reply.status, reply.error_code.as_deref()),
        (400, Some(BAD_REQUEST_SHAPE)),
        "case {case:?} via {operation}: expected the whole call refused with the modelled \
         400, got {} {:?} with {:?}",
        reply.status,
        reply.error_code,
        reply.body
    );
    assert_eq!(
        (
            reply.body.get("Code").and_then(Value::as_str),
            reply.body.get("Message").and_then(Value::as_str),
        ),
        (Some(BAD_REQUEST_CODE), Some(message)),
        "case {case:?} via {operation}: expected the modelled Code and sentence, got {:?}",
        reply.body
    );
    let request_id = reply.body.get("RequestId").and_then(Value::as_str);
    assert!(
        request_id.is_some_and(|id| !id.is_empty()),
        "case {case:?} via {operation}: the refusal must name the refused call, got {:?}",
        reply.body
    );
}

/// The duplicate rule's refusal, as the boundary validator's envelope carries it: the
/// sentence alone, in the member that validator writes it in, with none of the modelled
/// structure's other members beside it.
fn assert_duplicate_refusal(reply: &Reply, case: &str, operation: &str) {
    assert_eq!(
        (reply.status, reply.error_code.as_deref()),
        (400, Some(VALIDATION_SHAPE)),
        "case {case:?} via {operation}: expected the whole call refused with HTTP 400, got \
         {} {:?} with {:?}",
        reply.status,
        reply.error_code,
        reply.body
    );
    assert_eq!(
        reply.body.get("message").and_then(Value::as_str),
        Some(DUPLICATE_ATTENDEE_ITEMS),
        "case {case:?} via {operation}: expected the sentence in the refusal's `message` \
         member, got {:?}",
        reply.body
    );
    assert_eq!(
        (
            reply.body.get("Code"),
            reply.body.get("Message"),
            reply.body.get("RequestId"),
        ),
        (None, None, None),
        "case {case:?} via {operation}: this refusal carries the sentence and nothing else, \
         got {:?}",
        reply.body
    );
}

/// Whatever refused the request, it reports no attendee and no per-item error: `Errors` is
/// for an item the MEETING refused inside a request it served.
fn assert_nothing_reported(reply: &Reply, case: &str, operation: &str) {
    for member in ["Attendees", "Errors"] {
        assert!(
            reply.body.get(member).is_none(),
            "case {case:?} via {operation}: a refused request carries no `{member}` member, \
             got {:?}",
            reply.body
        );
    }
}

/// RULE: `BatchCreateAttendee` judges the whole list before it adds anybody, so a request
/// the rules above refuse adds NOBODY to the meeting it names — the attendee that meeting
/// already held is still the only one it holds, unchanged and in its own place — while a
/// well-formed list is served in full.
#[tokio::test]
async fn batch_create_attendee_judges_the_whole_list_before_it_adds_anybody() {
    let emulator = router();

    for (index, row) in rows().iter().enumerate() {
        let meeting_id = new_meeting(&emulator, &format!("tok-request-{index}"), None).await;
        new_attendee(&emulator, &meeting_id, PRESENT).await;
        let before = listed_identities(&emulator, &meeting_id).await;
        assert_eq!(
            before,
            vec![PRESENT.to_string()],
            "case {:?}: the meeting must start out holding exactly the present identity, \
             got {before:?}",
            row.name
        );

        let reply = batch_create(&emulator, &meeting_id, &items_of(row)).await;
        let case = row.name;
        match &row.expected {
            Expected::Member(message) => {
                assert_member_refusal(&reply, case, "BatchCreateAttendee", message);
                assert_nothing_reported(&reply, case, "BatchCreateAttendee");
            }
            Expected::Duplicates => {
                assert_duplicate_refusal(&reply, case, "BatchCreateAttendee");
                assert_nothing_reported(&reply, case, "BatchCreateAttendee");
            }
            Expected::Served => {
                assert_eq!(
                    (reply.status, reply.error_code.as_deref()),
                    (200, None),
                    "case {case:?}: a well-formed list must be served, got {} {:?} with {:?}",
                    reply.status,
                    reply.error_code,
                    reply.body
                );
            }
        }

        let after = listed_identities(&emulator, &meeting_id).await;
        let expected: Vec<String> = match &row.expected {
            // Nothing was added, so the listing is what it was — same elements, same order.
            Expected::Member(_) | Expected::Duplicates => before.clone(),
            // Every item was added; the listing pages by `AttendeeId`, so compare as sets.
            Expected::Served => {
                let mut expected = before.clone();
                expected.extend(row.items.iter().cloned());
                expected.sort();
                let mut after = after.clone();
                after.sort();
                assert_eq!(
                    after, expected,
                    "case {case:?}: expected the meeting to hold the present identity and \
                     every item asked for, got {after:?}"
                );
                continue;
            }
        };
        assert_eq!(
            after, expected,
            "case {case:?}: a refused request must leave the meeting's attendees exactly as \
             they were, got {after:?}"
        );
    }
}

/// RULE: `CreateMeetingWithAttendees` judges the same list the same way, before it mints
/// anything — so a refused request announces no meeting and records nothing for the
/// `ClientRequestToken` it carried, which still serves the corrected request.
#[tokio::test]
async fn create_meeting_with_attendees_judges_the_whole_list_before_it_mints_anything() {
    let emulator = router();

    for (index, row) in rows().iter().enumerate() {
        let token = format!("tok-request-cwa-{index}");
        let reply = create_meeting_with(&emulator, &token, &items_of(row)).await;
        let case = row.name;
        let refused = match &row.expected {
            Expected::Member(message) => {
                assert_member_refusal(&reply, case, "CreateMeetingWithAttendees", message);
                true
            }
            Expected::Duplicates => {
                assert_duplicate_refusal(&reply, case, "CreateMeetingWithAttendees");
                true
            }
            Expected::Served => {
                assert_eq!(
                    (reply.status, reply.error_code.as_deref()),
                    (200, None),
                    "case {case:?}: a well-formed list must be served, got {} {:?} with {:?}",
                    reply.status,
                    reply.error_code,
                    reply.body
                );
                false
            }
        };

        if !refused {
            let meeting_id = reply.body["Meeting"]["MeetingId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no MeetingId in {:?}", reply.body))
                .to_string();
            let mut held = listed_identities(&emulator, &meeting_id).await;
            held.sort();
            let mut expected = row.items.clone();
            expected.sort();
            assert_eq!(
                held, expected,
                "case {case:?}: expected the minted meeting to hold every item asked for, \
                 got {held:?}"
            );
            continue;
        }

        assert_nothing_reported(&reply, case, "CreateMeetingWithAttendees");
        assert!(
            reply.body.get("Meeting").is_none(),
            "case {case:?}: a refused create announces no meeting, got {:?}",
            reply.body
        );

        // The refused call recorded nothing, so the SAME token mints a meeting for the
        // corrected request — a token recorded by it would have replayed that refusal's
        // meeting instead.
        let corrected = create_meeting_with(
            &emulator,
            &token,
            &json!([{ "ExternalUserId": "user-corrected" }]),
        )
        .await;
        assert_eq!(
            (corrected.status, corrected.error_code.as_deref()),
            (200, None),
            "case {case:?}: expected the corrected create served, got {} {:?} with {:?}",
            corrected.status,
            corrected.error_code,
            corrected.body
        );
        let meeting_id = corrected.body["Meeting"]["MeetingId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no MeetingId in {:?}", corrected.body))
            .to_string();
        let held = listed_identities(&emulator, &meeting_id).await;
        assert_eq!(
            held,
            vec!["user-corrected".to_string()],
            "case {case:?}: the corrected create's meeting holds exactly what it asked for, \
             got {held:?}"
        );
    }
}
