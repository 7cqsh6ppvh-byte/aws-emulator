// SPDX-License-Identifier: CC0-1.0

//! The meeting and attendee events of an Amazon Chime SDK meeting reach the resource targets
//! its `NotificationsConfiguration` named.
//!
//! The RULE under test: **a meeting created with a `NotificationsConfiguration` has every
//! change a call makes to its lifecycle — the meeting STARTING and ENDING, and each attendee
//! being ADDED and DELETED — delivered as one Amazon Chime SDK meeting event to each resource
//! target that configuration names, because the member is "the configuration for resource
//! targets to receive notifications when meeting and attendee events occur"
//! (`smithy_query(query="shape",shape="NotificationsConfiguration",
//! model_path="services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/\
//! smithy-model/com-amazonaws-chimesdkmeetings-chimemeetingssdkservice.json")`), whose
//! members name an SNS topic, an SQS queue and a Lambda function. Each record carries
//! `source` `aws.chime` with `detail-type` `Chime Meeting State Change` and a `detail` naming
//! the event and the resources it is about — the meeting's `MeetingId`,
//! `ExternalMeetingId` and `MediaRegion`, plus the `AttendeeId` and `ExternalUserId` for an
//! attendee event. A meeting created with no configuration is owed nothing, and a call that
//! changed no lifecycle (a replayed create, a repeated delete) delivers nothing.**
//!
//! `DeleteMeeting` "deletes all attendees, disconnects all clients, and prevents new clients
//! from joining the meeting" and "attendees are automatically deleted when a Amazon Chime SDK
//! meeting is deleted" (`smithy_query(query="doc",shape="DeleteMeeting")` and
//! `…shape="DeleteAttendee"`), so a delete of a meeting still holding attendees is owed each
//! attendee's deletion as well as the meeting's end.
//!
//! Three crates have to agree for that to hold — Chime SDK Meetings renders and delivers the
//! records, Amazon SNS fans the published notification out to its subscriptions, and Amazon
//! SQS holds what arrived — so the suite lives here rather than in the Chime crate, and every
//! observation is the one a client makes: a message waiting on a queue it owns.
//!
//! The rows differ along exactly what the rule generalises over: WHICH target the
//! configuration names (the queue directly, the topic the queue subscribes to, a queue beside
//! a function target nothing holds, and no target at all), WHICH create minted the meeting
//! (`CreateMeeting`, and `CreateMeetingWithAttendees`, which starts the meeting and adds
//! attendees in one call) and which media Region it was created in. Every row drives the same
//! lifecycle afterwards — an attendee created one at a time, another created in a batch, one
//! deleted by name and the rest deleted with the meeting — so the records a row expects are
//! that lifecycle's, not one call's.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region every call below is signed for, which is the Region the records report and the
/// one the targets live in. It is NOT the meeting's media Region: the rows vary that
/// separately, because the two members report different things.
const REGION: &str = "us-east-1";

/// The Chime SDK Meetings endpoint host: a request naming it is served by that service.
const MEETINGS_HOST: &str = "meetings-chime.us-east-1.amazonaws.com";

/// The `source` and `detail-type` every record carries, spelled out here rather than imported
/// so a wrong constant in the implementation cannot make this suite pass.
const SOURCE: &str = "aws.chime";
const DETAIL_TYPE: &str = "Chime Meeting State Change";

/// The four event types a control-plane call makes due.
const MEETING_STARTED: &str = "chime:MeetingStarted";
const MEETING_ENDED: &str = "chime:MeetingEnded";
const ATTENDEE_ADDED: &str = "chime:AttendeeAdded";
const ATTENDEE_DELETED: &str = "chime:AttendeeDeleted";

/// The service principal Amazon SNS fans a notification out to a subscribed queue as, which
/// the queue's own policy has to allow that send for.
const SNS_PRINCIPAL: &str = "sns.amazonaws.com";

/// How long a row waits for the records it expects, how long one that must see NOTHING looks
/// before concluding nothing came, and how often either looks again. Every wait is on a
/// CONDITION: the delivery SPEED is not what this suite asserts, so the budget is generous
/// rather than tight.
const DELIVERY_BUDGET: Duration = Duration::from_secs(60);
const QUIET_BUDGET: Duration = Duration::from_secs(2);
const LOOK_INTERVAL: Duration = Duration::from_millis(20);

/// The three services this path runs through, over ONE shared engine, as
/// `core/router/src/lib.rs` mounts them.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_chimesdkmeetings_chimemeetingssdkservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request and which Region the meeting's ARN and the records are reported in. The signature
/// is never checked here.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One `X-Amz-Target` RPC call, as its status and parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// An Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`) that must answer 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(router, "sqs", "AmazonSQS", "1.0", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SQS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One Amazon SNS `awsQuery` call (API version 2010-03-31) that must answer 200, as its XML
/// body.
async fn sns(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-03-31");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sns.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("sns"))
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SNS {action}, got {status} with {text}"
    );
    text
}

/// One Chime SDK Meetings call (`restJson1`), as its status and parsed body.
async fn chime(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Vec::new, |value| value.to_string().into_bytes());
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{MEETINGS_HOST}{path}"))
        .header("host", MEETINGS_HOST)
        .header("authorization", authorization("chime"))
        .header("content-type", "application/json")
        .body(Bytes::from(payload))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Chime SDK Meetings call that must answer `expected`.
async fn chime_ok(
    router: &MultiServiceRouter,
    case: &str,
    expected: u16,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Value {
    let (status, parsed) = chime(router, method, path, body).await;
    assert_eq!(
        status, expected,
        "case {case:?}: expected HTTP {expected} from {method} {path}, got {status} with {parsed}"
    );
    parsed
}

/// A queue of this account, as `(its url, its ARN)`, with a policy admitting the Amazon SNS
/// fan-out of `subscribed_to` where a row has a topic.
async fn given_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    subscribed_to: Option<&str>,
) -> (String, String) {
    let created = sqs(router, case, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl, got {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn, got {attributes}"))
        .to_string();
    if let Some(topic_arn) = subscribed_to {
        let policy = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Sid": "AllowSNSDelivery",
                "Effect": "Allow",
                "Principal": { "Service": SNS_PRINCIPAL },
                "Action": "sqs:SendMessage",
                "Resource": &arn,
                "Condition": { "ArnEquals": { "aws:SourceArn": topic_arn } },
            }],
        })
        .to_string();
        sqs(
            router,
            case,
            "SetQueueAttributes",
            &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy } }),
        )
        .await;
        sns(
            router,
            case,
            "Subscribe",
            &[
                ("TopicArn", topic_arn),
                ("Protocol", "sqs"),
                ("Endpoint", arn.as_str()),
                ("ReturnSubscriptionArn", "true"),
            ],
        )
        .await;
    }
    (url, arn)
}

/// Take every message waiting on the queue at `url`, deleting what it hands over so a later
/// look reads only what arrived since, and answer the RECORDS they carried.
///
/// A record delivered to the queue directly is its body; one delivered through a subscribed
/// topic arrives inside the Amazon SNS notification envelope, whose `Message` is the record —
/// so both forms are read back to the one record the configuration's target was sent.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut drained = Vec::with_capacity(messages.len());
    for message in &messages {
        let body: Value = serde_json::from_str(message["Body"].as_str().unwrap_or_default())
            .unwrap_or(Value::Null);
        let record = match body["Message"].as_str() {
            Some(nested) => serde_json::from_str(nested).unwrap_or(Value::Null),
            None => body,
        };
        drained.push(record);
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                case,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
        }
    }
    drained
}

/// Look at the queue at `url` until `wanted` records have arrived or `budget` has passed, and
/// answer every record that arrived.
///
/// The wait is on the CONDITION — the records being there — so a slow host delays a row
/// instead of breaking it.
async fn records_until(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wanted: usize,
    budget: Duration,
) -> Vec<Value> {
    let giving_up_at = Instant::now() + budget;
    let mut arrived: Vec<Value> = Vec::new();
    loop {
        arrived.extend(drain(router, case, url).await);
        if arrived.len() >= wanted || Instant::now() >= giving_up_at {
            return arrived;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The `(eventType, externalUserId)` pairs `records` report, as a set: an event about the
/// meeting itself names no attendee, so its second half is empty.
fn reported(records: &[Value]) -> BTreeSet<(String, String)> {
    records
        .iter()
        .map(|record| {
            (
                record["detail"]["eventType"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                record["detail"]["externalUserId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// The identities this suite's lifecycle names, one per way an attendee is created.
const USER_WITH_THE_MEETING: &str = "user-with-the-meeting";
const USER_ONE_AT_A_TIME: &str = "user-one-at-a-time";
const USER_IN_A_BATCH: &str = "user-in-a-batch";

/// One row: which target the configuration names, which create mints the meeting, and the
/// media Region it is created in.
struct Row {
    case: &'static str,
    /// Whether the row's queue is subscribed to a topic the configuration names, rather than
    /// being named by the configuration itself.
    through_a_topic: bool,
    /// Whether the configuration also names a Lambda function nothing holds, which must not
    /// stop the queue beside it from receiving every record.
    names_an_absent_function: bool,
    /// Whether the create names a configuration at all.
    configured: bool,
    /// Whether the meeting is minted by `CreateMeetingWithAttendees`, which starts the
    /// meeting and adds an attendee in one call.
    with_attendees: bool,
    /// The meeting's `MediaRegion`, which every record reports in `detail.mediaRegion`.
    media_region: &'static str,
}

/// RULE: every meeting and attendee lifecycle event of a meeting created with a
/// `NotificationsConfiguration` is delivered, as an Amazon Chime SDK meeting event naming the
/// event and the resources it is about, to each target that configuration names — and a
/// meeting created with none, or a call that changed nothing, delivers nothing.
#[tokio::test]
async fn meeting_and_attendee_events_reach_the_targets_the_configuration_named() {
    let rows = [
        Row {
            case: "an SQS queue the configuration names directly",
            through_a_topic: false,
            names_an_absent_function: false,
            configured: true,
            with_attendees: false,
            media_region: "us-west-2",
        },
        Row {
            case: "an SNS topic the configuration names, with the queue subscribed to it",
            through_a_topic: true,
            names_an_absent_function: false,
            configured: true,
            with_attendees: false,
            media_region: "eu-west-1",
        },
        Row {
            case: "a queue beside a Lambda function target nothing holds",
            through_a_topic: false,
            names_an_absent_function: true,
            configured: true,
            with_attendees: false,
            media_region: "ap-northeast-1",
        },
        Row {
            case: "a meeting minted with its attendees, naming the queue",
            through_a_topic: false,
            names_an_absent_function: false,
            configured: true,
            with_attendees: true,
            media_region: "us-east-2",
        },
        Row {
            case: "a meeting created with no NotificationsConfiguration at all",
            through_a_topic: false,
            names_an_absent_function: false,
            configured: false,
            with_attendees: false,
            media_region: "us-east-1",
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let router = router();
        let name = format!("chime-meeting-events-{index}");

        // The target the row's configuration names, and the queue every observation is made
        // on — the same queue whether the records reach it directly or through a topic.
        let topic_arn = if row.through_a_topic {
            Some(element(
                &sns(&router, case, "CreateTopic", &[("Name", &name)]).await,
                "TopicArn",
            ))
        } else {
            None
        };
        let (queue_url, queue_arn) = given_queue(&router, case, &name, topic_arn.as_deref()).await;
        let mut configuration = json!({});
        if row.configured {
            match topic_arn.as_deref() {
                Some(arn) => configuration["SnsTopicArn"] = json!(arn),
                None => configuration["SqsQueueArn"] = json!(&queue_arn),
            }
            if row.names_an_absent_function {
                configuration["LambdaFunctionArn"] = json!(format!(
                    "arn:aws:lambda:{REGION}:{}:function:{name}-absent",
                    engine::EMULATOR_ACCOUNT_ID
                ));
            }
        }

        // The create, and the lifecycle every row drives after it.
        let external_meeting_id = format!("ext-{name}");
        let token = format!("tok-{name}");
        let mut request = json!({
            "ClientRequestToken": &token,
            "MediaRegion": row.media_region,
            "ExternalMeetingId": &external_meeting_id,
        });
        if row.configured {
            request["NotificationsConfiguration"] = configuration;
        }
        let path = if row.with_attendees {
            request["Attendees"] = json!([{ "ExternalUserId": USER_WITH_THE_MEETING }]);
            "/meetings?operation=create-attendees"
        } else {
            "/meetings"
        };
        let created = chime_ok(&router, case, 200, "POST", path, Some(&request)).await;
        let meeting_id = created["Meeting"]["MeetingId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a MeetingId, got {created}"))
            .to_string();
        // The same create again, with the same `ClientRequestToken`: it answers with the
        // meeting the first call minted and starts no second one, so it is owed no event.
        let replayed = chime_ok(&router, case, 200, "POST", path, Some(&request)).await;
        assert_eq!(
            replayed["Meeting"]["MeetingId"].as_str(),
            Some(meeting_id.as_str()),
            "case {case:?}: expected the replayed create to answer with the same meeting, got \
             {replayed}"
        );

        let one_at_a_time = chime_ok(
            &router,
            case,
            200,
            "POST",
            &format!("/meetings/{meeting_id}/attendees"),
            Some(&json!({ "ExternalUserId": USER_ONE_AT_A_TIME })),
        )
        .await;
        let one_at_a_time_id = one_at_a_time["Attendee"]["AttendeeId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected an AttendeeId, got {one_at_a_time}"))
            .to_string();
        chime_ok(
            &router,
            case,
            200,
            "POST",
            &format!("/meetings/{meeting_id}/attendees?operation=batch-create"),
            Some(&json!({ "Attendees": [{ "ExternalUserId": USER_IN_A_BATCH }] })),
        )
        .await;
        // The same create again: an identity that already has an attendee in this meeting is
        // answered with THAT attendee, so nobody was added and nothing is owed for it.
        chime_ok(
            &router,
            case,
            200,
            "POST",
            &format!("/meetings/{meeting_id}/attendees"),
            Some(&json!({ "ExternalUserId": USER_ONE_AT_A_TIME })),
        )
        .await;
        chime_ok(
            &router,
            case,
            204,
            "DELETE",
            &format!("/meetings/{meeting_id}/attendees/{one_at_a_time_id}"),
            None,
        )
        .await;
        chime_ok(
            &router,
            case,
            204,
            "DELETE",
            &format!("/meetings/{meeting_id}"),
            None,
        )
        .await;
        // The same delete again: the meeting it names is already gone, so this call changed
        // no lifecycle either and is owed nothing.
        chime_ok(
            &router,
            case,
            204,
            "DELETE",
            &format!("/meetings/{meeting_id}"),
            None,
        )
        .await;

        // What that lifecycle is owed: the meeting starting, every attendee added, every
        // attendee deleted — by name and with the meeting — and the meeting ending.
        let mut expected: BTreeSet<(String, String)> = BTreeSet::new();
        expected.insert((MEETING_STARTED.to_string(), String::new()));
        expected.insert((MEETING_ENDED.to_string(), String::new()));
        for user in [USER_ONE_AT_A_TIME, USER_IN_A_BATCH] {
            expected.insert((ATTENDEE_ADDED.to_string(), user.to_string()));
            expected.insert((ATTENDEE_DELETED.to_string(), user.to_string()));
        }
        if row.with_attendees {
            expected.insert((
                ATTENDEE_ADDED.to_string(),
                USER_WITH_THE_MEETING.to_string(),
            ));
            expected.insert((
                ATTENDEE_DELETED.to_string(),
                USER_WITH_THE_MEETING.to_string(),
            ));
        }

        if !row.configured {
            // Nothing was configured, so nothing is owed: the queue stays empty however long
            // it is watched.
            let watching = Instant::now();
            while watching.elapsed() < QUIET_BUDGET {
                let withheld = drain(&router, case, &queue_url).await;
                assert!(
                    withheld.is_empty(),
                    "case {case:?}: a meeting created with no NotificationsConfiguration must \
                     deliver nothing, got {withheld:?}"
                );
                tokio::time::sleep(LOOK_INTERVAL).await;
            }
            continue;
        }

        let arrived =
            records_until(&router, case, &queue_url, expected.len(), DELIVERY_BUDGET).await;
        assert_eq!(
            reported(&arrived),
            expected,
            "case {case:?}: expected exactly the lifecycle's events on {queue_url}, got \
             {arrived:?}"
        );
        // ONE record per change, so the calls that changed nothing — the replayed create and
        // the create that resolved to an attendee this meeting already held — added none.
        assert_eq!(
            arrived.len(),
            expected.len(),
            "case {case:?}: expected one record per lifecycle change, got {arrived:?}"
        );

        // Every record is one a consumer of Amazon Chime SDK meeting events can read: the
        // envelope names the service, the class of event, the account and the Region of the
        // call, and the detail names the meeting this lifecycle belongs to.
        let mut ids: BTreeSet<String> = BTreeSet::new();
        for record in &arrived {
            for (pointer, expected_value) in [
                ("/source", json!(SOURCE)),
                ("/detail-type", json!(DETAIL_TYPE)),
                ("/region", json!(REGION)),
                ("/account", json!(engine::EMULATOR_ACCOUNT_ID)),
                ("/detail/meetingId", json!(&meeting_id)),
                ("/detail/externalMeetingId", json!(&external_meeting_id)),
                ("/detail/mediaRegion", json!(row.media_region)),
            ] {
                let actual = record.pointer(pointer).cloned().unwrap_or(Value::Null);
                assert_eq!(
                    actual, expected_value,
                    "case {case:?}: expected {pointer} to be {expected_value}, got {actual} in \
                     {record}"
                );
            }
            // WHEN it happened, in both forms the envelope carries it, and an id of its own
            // so a consumer can tell two deliveries apart.
            let timestamp = record.pointer("/detail/timestamp").cloned().unwrap_or(Value::Null);
            assert!(
                timestamp.as_u64().is_some_and(|millis| millis > 0),
                "case {case:?}: expected detail.timestamp to be the epoch milliseconds of the \
                 event, got {timestamp} in {record}"
            );
            let time = record.pointer("/time").cloned().unwrap_or(Value::Null);
            assert!(
                time.as_str().is_some_and(|text| text.ends_with('Z')),
                "case {case:?}: expected time to be an instant, got {time} in {record}"
            );
            let id = record
                .pointer("/id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            assert!(
                !id.is_empty() && ids.insert(id.clone()),
                "case {case:?}: expected every record to carry an id of its own, got {id:?} \
                 twice in {arrived:?}"
            );
            // An attendee event names the attendee by the id this service minted; an event
            // about the meeting itself names no attendee at all.
            let attendee_id = record
                .pointer("/detail/attendeeId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let event_type = record
                .pointer("/detail/eventType")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let names_an_attendee = event_type == ATTENDEE_ADDED || event_type == ATTENDEE_DELETED;
            assert_eq!(
                !attendee_id.is_empty(),
                names_an_attendee,
                "case {case:?}: expected {event_type:?} to name an attendee only where it is \
                 about one, got {attendee_id:?} in {record}"
            );
        }
        // The attendee this suite deleted by name is reported under the very `AttendeeId`
        // `CreateAttendee` answered with.
        assert!(
            arrived.iter().any(|record| {
                record.pointer("/detail/eventType") == Some(&json!(ATTENDEE_DELETED))
                    && record.pointer("/detail/attendeeId") == Some(&json!(&one_at_a_time_id))
            }),
            "case {case:?}: expected the deletion of {one_at_a_time_id} to be reported, got \
             {arrived:?}"
        );

        // Nothing more is owed: the calls above that changed no lifecycle — the replayed
        // create, the create that resolved to an attendee the meeting already held, and the
        // repeated delete — delivered nothing, so the queue stays empty from here.
        let watching = Instant::now();
        while watching.elapsed() < QUIET_BUDGET {
            let withheld = drain(&router, case, &queue_url).await;
            assert!(
                withheld.is_empty(),
                "case {case:?}: a call that changed no lifecycle must deliver nothing, got \
                 {withheld:?}"
            );
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
    }
}
