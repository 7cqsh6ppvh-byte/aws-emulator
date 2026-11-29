// SPDX-License-Identifier: CC0-1.0

//! A Chime SDK meeting's tagging identity spans TWO stores, and every call that changes it
//! publishes both halves as one fact.
//!
//! A meeting itself lives in the Chime SDK Meetings store. The tags of every Chime resource
//! live somewhere else: in the family's shared, ARN-keyed tag directory, which is the only
//! place a SIBLING member serving the family's generic `/tags` routes can read them — and,
//! for the same reason, the only place it can learn that the member owning an ARN has
//! deleted the resource. So `CreateMeeting`, `CreateMeetingWithAttendees` and
//! `DeleteMeeting` each state ONE fact about one resource in two places at once.
//!
//! The RULE under test: those two halves are published together, under one critical
//! section, so no concurrent caller observes one without the other — neither a meeting the
//! Meetings store already holds whose tags the shared directory does not carry yet, nor one
//! that store has already dropped whose ARN the directory still serves as a live, tagged
//! resource. The second is what the directory's withdrawal record exists to rule out: a
//! sibling asked about an ARN of a resource type it does not own takes that ARN at its word,
//! so a withdrawal that trails the removal is a window in which a deleted meeting is served
//! as a live one and its stale tags reported back.
//!
//! How the window is observed. The shared directory sits behind one lock, and a member
//! serving a tagging call holds that lock to read an ARN's tags and its withdrawal record.
//! This suite takes the SAME lock — standing in for the sibling in the middle of such a
//! read, which cannot be an HTTP request here because that request would simply queue
//! behind the one under test — and then drives the mutating call concurrently. A second
//! observer looks at the Meetings store while the directory is held: either the caller under
//! test still holds that store, in which case its two halves cannot have come apart, or the
//! store is readable and must still describe the resource exactly as the held directory
//! does.
//!
//! The rows span what the rule generalises over: the direction of the publication (a create
//! that publishes a meeting with its tags, a delete that withdraws both), which create
//! minted the meeting, how many pairs it carried, and a meeting carrying none at all.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

type Identity = service_com_amazonaws_chimesdkidentity_chimeidentityservice::EmulatedService<
    engine::InMemoryEngine,
>;
type Meetings = service_com_amazonaws_chimesdkmeetings_chimemeetingssdkservice::EmulatedService<
    engine::InMemoryEngine,
>;

/// A SigV4 `Authorization` header whose credential scope names the signing name all six
/// Chime services share, which is what routes a request to the family.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTCHIME/20260101/us-east-1/chime/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// The Chime SDK Meetings endpoint host: a request naming it is served by that service.
const MEETINGS_HOST: &str = "meetings-chime.us-east-1.amazonaws.com";

/// The emulator's own address: a request naming it names no family endpoint, so the
/// family's declared tagging owner — a SIBLING of Chime SDK Meetings — serves its `/tags`
/// calls.
const EMULATOR_HOST: &str = "localhost:9297";

/// The message a tagging call naming a meeting the Chime SDK Meetings store holds no
/// meeting under is refused with.
const INVALID_MEETING_ID: &str = "Invalid meeting id";

/// How long an observer keeps looking at the Meetings store while this suite holds the
/// shared tag directory.
///
/// A bound on LOOKING, not a measurement: nothing here asserts on elapsed time, and an
/// observer that cannot even take that store — because the caller under test is holding it
/// across both halves of its publication — is the rule holding rather than a slow host.
const OBSERVER_WINDOW: Duration = Duration::from_secs(1);

/// How long an observer waits between two looks at the Meetings store, so a window that
/// opens is seen without spinning on the lock.
const POLL_INTERVAL: Duration = Duration::from_millis(5);

/// How long this suite waits for an observer's report. Generously longer than
/// [`OBSERVER_WINDOW`], which is when an observer that CAN read the store reports at the
/// latest, so only an observer blocked on a store the caller under test holds reaches it.
const REPORT_DEADLINE: Duration = Duration::from_secs(3);

/// Chime SDK Identity and Chime SDK Meetings, mounted on ONE engine exactly as
/// `build_router` mounts them, with the engine kept so this suite can read the two stores a
/// publication spans.
struct Emulator {
    router: Arc<MultiServiceRouter>,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(Identity::new(Arc::clone(&engine)));
    router.register_service(Meetings::new(Arc::clone(&engine)));
    Emulator {
        router: Arc::new(router),
        engine,
    }
}

async fn call(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Vec::new, |value| {
        serde_json::to_vec(value).expect("a request body serializes")
    });
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, body)
}

/// Which state of the Meetings store an observer is looking for.
#[derive(Clone, Copy, Debug)]
enum LookingFor {
    /// The meeting the create under test publishes.
    TheMeeting,
    /// The removal the delete under test publishes.
    ItsRemoval,
}

/// Look at the Chime SDK Meetings store, from a thread of its own, until it reports
/// `looking_for` about the meeting carrying `external_meeting_id` or [`OBSERVER_WINDOW`]
/// passes, and report the last thing seen: that meeting's `MeetingArn`, or `None` for a
/// store holding no meeting under that `ExternalMeetingId`.
///
/// A thread and a channel rather than a plain call, because the caller under test may hold
/// that store for as long as this suite holds the shared tag directory. A look that cannot
/// even start must leave the suite free to carry on — that it cannot start is itself the
/// rule holding — instead of blocking it behind the very writer it is observing.
fn look_at_the_meetings_store(
    engine: &Arc<engine::InMemoryEngine>,
    external_meeting_id: &str,
    looking_for: LookingFor,
) -> Receiver<Option<String>> {
    let store = service_com_amazonaws_chimesdkmeetings_chimemeetingssdkservice::state::service_state(
        &**engine,
    )
    .expect("the Chime SDK Meetings store resolves on this engine");
    let external_meeting_id = external_meeting_id.to_string();
    let (report, reports) = mpsc::channel();
    thread::spawn(move || {
        let until = Instant::now() + OBSERVER_WINDOW;
        loop {
            let seen = store
                .lock()
                .meetings
                .values()
                .find(|stored| {
                    stored.meeting.external_meeting_id.as_deref()
                        == Some(external_meeting_id.as_str())
                })
                .and_then(|stored| stored.meeting.meeting_arn.clone());
            let found = match looking_for {
                LookingFor::TheMeeting => seen.is_some(),
                LookingFor::ItsRemoval => seen.is_none(),
            };
            if found || Instant::now() >= until {
                let _ = report.send(seen);
                return;
            }
            thread::sleep(POLL_INTERVAL);
        }
    });
    reports
}

/// One row: the create that mints the meeting, and the tags it carries.
struct Row {
    case: &'static str,
    path: &'static str,
    external_meeting_id: &'static str,
    request: Value,
    tags: &'static [(&'static str, &'static str)],
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "CreateMeeting with one tag",
            path: "/meetings",
            external_meeting_id: "ext-atomic-one",
            request: json!({
                "ClientRequestToken": "tok-atomic-one",
                "MediaRegion": "us-east-1",
                "ExternalMeetingId": "ext-atomic-one",
                "Tags": [{ "Key": "env", "Value": "dev" }],
            }),
            tags: &[("env", "dev")],
        },
        Row {
            case: "CreateMeeting with several tags, one of them empty-valued",
            path: "/meetings",
            external_meeting_id: "ext-atomic-several",
            request: json!({
                "ClientRequestToken": "tok-atomic-several",
                "MediaRegion": "eu-west-1",
                "ExternalMeetingId": "ext-atomic-several",
                "Tags": [
                    { "Key": "team", "Value": "collab" },
                    { "Key": "owner", "Value": "" },
                    { "Key": "tier", "Value": "gold" },
                ],
            }),
            tags: &[("owner", ""), ("team", "collab"), ("tier", "gold")],
        },
        Row {
            case: "CreateMeetingWithAttendees with one tag",
            path: "/meetings?operation=create-attendees",
            external_meeting_id: "ext-atomic-attendees",
            request: json!({
                "ClientRequestToken": "tok-atomic-attendees",
                "MediaRegion": "us-west-2",
                "ExternalMeetingId": "ext-atomic-attendees",
                "Attendees": [{ "ExternalUserId": "user-atomic" }],
                "Tags": [{ "Key": "stage", "Value": "beta" }],
            }),
            tags: &[("stage", "beta")],
        },
        Row {
            case: "CreateMeeting with no tags at all",
            path: "/meetings",
            external_meeting_id: "ext-atomic-none",
            request: json!({
                "ClientRequestToken": "tok-atomic-none",
                "MediaRegion": "us-east-1",
                "ExternalMeetingId": "ext-atomic-none",
            }),
            tags: &[],
        },
    ]
}

fn expected(tags: &[(&str, &str)]) -> BTreeMap<String, String> {
    tags.iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// The `(MeetingId, MeetingArn)` of a created meeting.
fn ids_of(case: &str, meeting: &Value) -> (String, String) {
    let id = meeting["MeetingId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no MeetingId in {meeting:?}"))
        .to_string();
    let arn = meeting["MeetingArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no MeetingArn in {meeting:?}"))
        .to_string();
    (id, arn)
}

/// RULE: a create publishes the meeting and the tags it was given as ONE fact, so a caller
/// reading the shared directory never finds the stored meeting carrying none of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_create_publishes_the_meeting_and_its_tags_together() {
    for row in rows() {
        let emulator = emulator();
        let directory = service_com_amazonaws_chimesdkmeetings_chimemeetingssdkservice::state::chime_tags(
            &*emulator.engine,
        )
        .expect("the family's shared tag directory resolves on this engine");

        // The sibling in the middle of a tagging read: it holds this directory while it
        // reads the ARN's tags and its withdrawal record.
        //
        // The guard lives in a block of its own, which holds no `await`: the create runs on
        // a task and the observation is a blocking receive, so nothing here needs the
        // runtime while a lock of the emulator's state is held.
        let creating = {
            let shared = directory.lock();

            let creating = tokio::spawn({
                let router = Arc::clone(&emulator.router);
                let path = row.path;
                let request = row.request.clone();
                async move { call(&router, "POST", MEETINGS_HOST, path, Some(&request)).await }
            });
            let reports = look_at_the_meetings_store(
                &emulator.engine,
                row.external_meeting_id,
                LookingFor::TheMeeting,
            );

            match reports.recv_timeout(REPORT_DEADLINE) {
                // The create holds the Meetings store across both halves of its publication,
                // so no reader of that store can be between them.
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("case {:?}: the observer ended without reporting", row.case)
                }
                // Nothing published yet: the store holds no such meeting.
                Ok(None) => {}
                // The meeting IS published. The directory this suite holds must already
                // carry the tags the create was given.
                Ok(Some(arn)) => {
                    let carried: BTreeMap<String, String> =
                        shared.tags_of(&arn).into_iter().collect();
                    assert_eq!(
                        carried,
                        expected(row.tags),
                        "case {:?}: the create had published the meeting to the Meetings \
                         store while the shared directory carried {carried:?} for {arn}, so \
                         a sibling serving a tagging call would report a live meeting with \
                         the wrong tags; expected {:?}",
                        row.case,
                        expected(row.tags)
                    );
                }
            }
            creating
        };

        let (status, body) = creating.await.expect("the create answered");
        assert_eq!(
            status, 200,
            "case {:?}: expected the create to answer 200, got {status} with {body:?}",
            row.case
        );
        let (_meeting_id, arn) = ids_of(row.case, &body["Meeting"]);

        // Once the call has returned, both halves stand: the meeting is in the store and the
        // shared directory carries exactly the pairs the create was given.
        let carried: BTreeMap<String, String> = {
            let held = directory.lock();
            held.tags_of(&arn).into_iter().collect()
        };
        assert_eq!(
            carried,
            expected(row.tags),
            "case {:?}: expected the shared directory to carry the created meeting's tags, \
             got {carried:?}",
            row.case
        );

        // And the sibling that serves the family's `/tags` routes reports the same pairs.
        let (status, body) = call(
            &emulator.router,
            "GET",
            EMULATOR_HOST,
            &format!("/tags?arn={}", crate::query_wire::form_encode(&arn)),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the sibling-served listing to answer 200, got {status} with \
             {body:?}",
            row.case
        );
        let listed: BTreeMap<String, String> = body["Tags"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|tag| {
                        Some((
                            tag["Key"].as_str()?.to_string(),
                            tag["Value"].as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            listed,
            expected(row.tags),
            "case {:?}: expected the sibling to list the created meeting's tags, got \
             {listed:?} from {body:?}",
            row.case
        );
    }
}

/// RULE: a delete publishes the meeting's removal and the withdrawal of its ARN as ONE
/// fact, so a caller reading the shared directory never finds a meeting the Meetings store
/// has dropped still served there as a live, tagged resource.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_publishes_the_removal_and_the_withdrawal_together() {
    for row in rows() {
        let emulator = emulator();
        let (status, body) = call(
            &emulator.router,
            "POST",
            MEETINGS_HOST,
            row.path,
            Some(&row.request),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the create to answer 200, got {status} with {body:?}",
            row.case
        );
        let (meeting_id, arn) = ids_of(row.case, &body["Meeting"]);

        let directory = service_com_amazonaws_chimesdkmeetings_chimemeetingssdkservice::state::chime_tags(
            &*emulator.engine,
        )
        .expect("the family's shared tag directory resolves on this engine");

        // The sibling in the middle of a tagging read, as above; in a block of its own for
        // the same reason, so no `await` happens while the lock is held.
        let deleting = {
            let shared = directory.lock();

            let deleting = tokio::spawn({
                let router = Arc::clone(&emulator.router);
                let path = format!("/meetings/{meeting_id}");
                async move { call(&router, "DELETE", MEETINGS_HOST, &path, None).await }
            });
            let reports = look_at_the_meetings_store(
                &emulator.engine,
                row.external_meeting_id,
                LookingFor::ItsRemoval,
            );

            match reports.recv_timeout(REPORT_DEADLINE) {
                // The delete holds the Meetings store across both halves, so no reader of
                // that store can be between them.
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("case {:?}: the observer ended without reporting", row.case)
                }
                // The meeting is still there: nothing of the removal is published yet.
                Ok(Some(_still_stored)) => {}
                // The removal IS published. The directory this suite holds must already
                // report the ARN as withdrawn and carry none of its tags.
                Ok(None) => {
                    let carried: BTreeMap<String, String> =
                        shared.tags_of(&arn).into_iter().collect();
                    let withdrawn = shared.withdrawn_refusal(&arn).is_some();
                    assert!(
                        carried.is_empty() && withdrawn,
                        "case {:?}: the delete had removed the meeting from the Meetings \
                         store while the shared directory still served {arn} as a live \
                         resource, so a sibling serving a tagging call would report a \
                         deleted meeting as a live one; expected no tags and a recorded \
                         withdrawal, got tags {carried:?} and withdrawn={withdrawn}",
                        row.case
                    );
                }
            }
            deleting
        };

        let (status, body) = deleting.await.expect("the delete answered");
        assert_eq!(
            status, 204,
            "case {:?}: expected DeleteMeeting to answer 204, got {status} with {body:?}",
            row.case
        );

        // Once the call has returned, both halves stand.
        let (carried, withdrawn) = {
            let held = directory.lock();
            let carried: BTreeMap<String, String> = held.tags_of(&arn).into_iter().collect();
            let withdrawn = held.withdrawn_refusal(&arn).is_some();
            (carried, withdrawn)
        };
        assert!(
            carried.is_empty() && withdrawn,
            "case {:?}: expected the deleted meeting to leave no tags and a recorded \
             withdrawal, got tags {carried:?} and withdrawn={withdrawn}",
            row.case
        );

        // And the sibling that serves the family's `/tags` routes refuses the ARN with the
        // owner's wording rather than serving it as a live, untagged resource.
        let (status, body) = call(
            &emulator.router,
            "GET",
            EMULATOR_HOST,
            &format!("/tags?arn={}", crate::query_wire::form_encode(&arn)),
            None,
        )
        .await;
        assert_eq!(
            (status, body["Message"].as_str()),
            (400, Some(INVALID_MEETING_ID)),
            "case {:?}: expected the sibling to refuse the deleted meeting's ARN with the \
             modelled 400 reporting the meeting id as invalid, got {status} with {body:?}",
            row.case
        );
    }
}
