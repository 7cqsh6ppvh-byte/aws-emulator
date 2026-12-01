// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the ONE meeting record a create mints, driven through BOTH
//! operations that create a meeting.
//!
//! The rule under test: `CreateMeeting` and `CreateMeetingWithAttendees` mint the SAME
//! resource — a `MeetingId` no meeting holds, a `MeetingArn` derived from that id and the
//! Region of the endpoint the call was signed for, every caller-owned member stored as
//! supplied, the idempotency record that makes a replay of that operation answer with this
//! meeting rather than a second one, and the create-time tags in the directory the tagging
//! routes read. The two differ only in the attendees the call goes on to create, so a
//! request's members have to reach the stored meeting the same way whichever create served
//! it, and a later `GetMeeting` has to read back exactly what the create answered.
//!
//! The table spans the class the rule generalises over: which optional members the request
//! carries (none at all, `MeetingFeatures`, `Tags`, `TenantIds`, and the trio of
//! `MeetingHostId`, `PrimaryMeetingId` and `MediaPlacementNetworkType`), since each is a
//! member a copy of the record could drop on its own.
//!
//! The meetings the two routes mint are compared with the minted `MeetingId` masked out —
//! that id, the ARN built from it and the media addresses carrying it are the only values
//! the two answers may differ in, because they are the server's to derive per meeting.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::capability_refusal_message::{call, router};
use crate::resource_tagging::encode;

/// An operation that creates a meeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Create {
    /// `POST /meetings`.
    Meeting,
    /// `POST /meetings?operation=create-attendees`, which carries its `@required`
    /// `Attendees` list.
    MeetingWithAttendees,
}

/// Both creates the rule has to agree across.
const CREATES: [Create; 2] = [Create::Meeting, Create::MeetingWithAttendees];

impl Create {
    fn name(self) -> &'static str {
        match self {
            Create::Meeting => "CreateMeeting",
            Create::MeetingWithAttendees => "CreateMeetingWithAttendees",
        }
    }

    fn path(self) -> &'static str {
        match self {
            Create::Meeting => "/meetings",
            Create::MeetingWithAttendees => "/meetings?operation=create-attendees",
        }
    }
}

fn string_member(record: &Value, member: &str) -> String {
    record
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("member `{member}` is not a string in {record:?}"))
        .to_string()
}

/// One row: the optional members the request carries beside the three required ones.
struct Case {
    name: &'static str,
    extra: Value,
}

/// The request `create` is sent: `token` is its `ClientRequestToken` — a retry marker is
/// one operation's, so the two routes carry their own — and `external_meeting_id` is the
/// caller-owned identifier both routes are given, so the records they mint are comparable.
fn request(create: Create, token: &str, external_meeting_id: &str, extra: &Value) -> Value {
    let mut request = json!({
        "ClientRequestToken": token,
        "MediaRegion": "us-east-1",
        "ExternalMeetingId": external_meeting_id,
    });
    if let Some(members) = extra.as_object() {
        for (member, value) in members {
            request[member] = value.clone();
        }
    }
    if create == Create::MeetingWithAttendees {
        // The list is `@required` on this operation, so the comparison is between a
        // meeting created with attendees and one created without: the meeting RECORD is
        // what has to agree.
        request["Attendees"] = json!([{ "ExternalUserId": format!("user-{token}") }]);
    }
    request
}

/// The `Tags` a request carries, as the pairs a listing must report.
fn expected_tags(extra: &Value) -> BTreeMap<String, String> {
    extra
        .get("Tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .map(|tag| (string_member(tag, "Key"), string_member(tag, "Value")))
                .collect()
        })
        .unwrap_or_default()
}

/// The pairs a `ListTagsForResource` answer carries.
fn listed_tags(body: &Value) -> BTreeMap<String, String> {
    body.get("Tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .map(|tag| (string_member(tag, "Key"), string_member(tag, "Value")))
                .collect()
        })
        .unwrap_or_default()
}

/// A meeting projection with the minted `MeetingId` masked out, so two meetings minted from
/// the same request compare equal: the id, the ARN derived from it and the media addresses
/// carrying it are the only values the server derives per meeting.
fn masked(meeting: &Value, meeting_id: &str) -> String {
    serde_json::to_string(meeting)
        .expect("a meeting projection serializes")
        .replace(meeting_id, "<minted-meeting-id>")
}

/// Send one create and answer its `Meeting`.
async fn create_meeting(emulator: &MultiServiceRouter, create: Create, body: &Value) -> Value {
    let reply = call(emulator, "POST", create.path(), Some(body)).await;
    assert_eq!(
        reply.status,
        200,
        "{}: expected 200 for {body:?}, got {} with {:?}",
        create.name(),
        reply.status,
        reply.body
    );
    reply
        .body
        .get("Meeting")
        .cloned()
        .unwrap_or_else(|| panic!("{}: no Meeting in {:?}", create.name(), reply.body))
}

/// Both creates mint one and the same meeting record from one and the same request: it
/// reads back through `GetMeeting`, it carries the tags the create was given, and replaying
/// its `ClientRequestToken` answers with it rather than a second meeting.
#[tokio::test]
async fn both_creates_mint_one_meeting_record_from_one_request() {
    let cases: Vec<Case> = vec![
        Case {
            name: "the required members only",
            extra: json!({}),
        },
        Case {
            name: "MeetingFeatures on three axes",
            extra: json!({
                "MeetingFeatures": {
                    "Audio": { "EchoReduction": "AVAILABLE" },
                    "Video": { "MaxResolution": "FHD" },
                    "Attendee": { "MaxCount": 10 },
                },
            }),
        },
        Case {
            name: "Tags, one of them with the empty value a tag may carry",
            extra: json!({
                "Tags": [
                    { "Key": "env", "Value": "dev" },
                    { "Key": "owner", "Value": "" },
                ],
            }),
        },
        Case {
            name: "TenantIds",
            extra: json!({ "TenantIds": ["tenant-a", "tenant-b"] }),
        },
        Case {
            name: "the host, the primary meeting and the network type",
            extra: json!({
                "MeetingHostId": "host-identity",
                "PrimaryMeetingId": "11111111-2222-3333-4444-555555555555",
                "MediaPlacementNetworkType": "Ipv4Only",
            }),
        },
    ];

    let emulator = router();
    for (index, case) in cases.iter().enumerate() {
        let name = case.name;
        let mut records: Vec<(Create, String)> = Vec::new();

        for create in CREATES {
            let token = format!("tok-create-{index}-{}", create.name());
            let body = request(
                create,
                &token,
                &format!("ext-meeting-{index}"),
                &case.extra,
            );
            let meeting = create_meeting(&emulator, create, &body).await;
            let meeting_id = string_member(&meeting, "MeetingId");
            let arn = string_member(&meeting, "MeetingArn");

            // The ARN is DERIVED from the minted id, never taken from the request.
            assert!(
                arn.ends_with(&format!(":meeting/{meeting_id}")),
                "case {name:?} ({}): expected an ARN naming the minted meeting, got {arn:?}",
                create.name()
            );

            // What the create answered is what a later read reports.
            let read_back = call(&emulator, "GET", &format!("/meetings/{meeting_id}"), None).await;
            assert_eq!(
                read_back.status,
                200,
                "case {name:?} ({}): GetMeeting expected 200, got {} with {:?}",
                create.name(),
                read_back.status,
                read_back.body
            );
            assert_eq!(
                read_back.body.get("Meeting"),
                Some(&meeting),
                "case {name:?} ({}): GetMeeting read back another record: {:?}",
                create.name(),
                read_back.body
            );

            // The tags the create was given reached the directory the tagging routes read,
            // under the meeting's own ARN.
            let listed = call(
                &emulator,
                "GET",
                &format!("/tags?arn={}", encode(&arn)),
                None,
            )
            .await;
            assert_eq!(
                listed.status,
                200,
                "case {name:?} ({}): ListTagsForResource expected 200, got {} with {:?}",
                create.name(),
                listed.status,
                listed.body
            );
            assert_eq!(
                listed_tags(&listed.body),
                expected_tags(&case.extra),
                "case {name:?} ({}): expected the tags the create was given under {arn}",
                create.name()
            );

            // The idempotency record the create wrote: the same operation carrying the same
            // token answers with THIS meeting rather than minting a second one.
            let replayed = create_meeting(&emulator, create, &body).await;
            assert_eq!(
                string_member(&replayed, "MeetingId"),
                meeting_id,
                "case {name:?} ({}): a replayed ClientRequestToken minted another meeting",
                create.name()
            );

            records.push((create, masked(&meeting, &meeting_id)));
        }

        let (first_create, first) = &records[0];
        for (create, record) in &records[1..] {
            assert_eq!(
                record,
                first,
                "case {name:?}: {} and {} minted different meeting records",
                first_create.name(),
                create.name()
            );
        }
    }
}
