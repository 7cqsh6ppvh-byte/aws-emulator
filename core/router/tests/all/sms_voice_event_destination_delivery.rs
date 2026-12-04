// SPDX-License-Identifier: CC0-1.0

//! What a SENT TEXT MESSAGE leaves in the CloudWatch Logs log group its configuration set's
//! event destination names, across the two services that have to agree for a client to read
//! the message's outcome.
//!
//! RULE: an accepted `SendTextMessage` publishes the message's outcome as ONE JSON record to
//! every enabled event destination of the configuration set it named whose
//! `MatchingEventTypes` cover that event's type — `ALL` covering every event and
//! `<FAMILY>_ALL` every event of one family — and a `CloudWatchLogsDestination` takes that
//! record as a log event in the log group its `LogGroupArn` names. The record carries the
//! `isFinal` marker a consumer waits for, the send's own `MessageId`, the destination number
//! and the `Context` the request carried, and the `eventType` / `messageStatus` /
//! `messageStatusDescription` of the outcome the destination number decides: the published
//! SMS simulator destination numbers end in the outcome AWS publishes for each of them, and
//! every other number in the outcome of a message a carrier took. The record also names the
//! country the destination number belongs to, read from the number's own digits. A `DryRun`
//! send "is checked and validated, but isn't sent to the end recipient", so it mints a
//! `MessageId` of its own and publishes nothing at all.
//!
//! Only a cross-service suite can pin this: the configuration set, its event destinations and
//! the send are AWS End User Messaging SMS's, and whether a log group, a stream or an event
//! exists is CloudWatch Logs' — over ONE engine, exactly as `core/router/src/lib.rs` mounts
//! them. Every assertion reads the outcome back through CloudWatch Logs' own
//! `FilterLogEvents`, narrowed by the `{ $.messageId = "…" }` pattern a client correlating a
//! send with its events uses, so a record that never reached that store cannot pass.
//!
//! The rows span what the rule generalises over: the destination number (each published
//! simulator number and a number of another country), the `MatchingEventTypes` the
//! destination declares (`ALL`, the family's own `TEXT_ALL`, and an exact type that is NOT
//! the event), and whether the send carried a `Context`. A second test takes the DRY RUN
//! axis, with a real send to the same group as its control.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request here is signed for.
const REGION: &str = "us-west-2";

/// The account id every emulated ARN carries.
const ACCOUNT_ID: &str = emulator_server::EMULATOR_ACCOUNT_ID;

/// How long the suite waits for a published event to reach the group it was published to,
/// and how often it looks again. Generous: the suite waits for the CONDITION (the record is
/// there), never for a fixed time, so a loaded machine cannot turn it into a timing
/// assertion.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);
/// See [`DELIVERY_DEADLINE`].
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(25);

// The destination numbers whose outcome AWS publishes rather than a carrier deciding it:
// the SMS simulator destination numbers, one per outcome a client tests a send against.
/// See the comment above.
const SUCCESS_SIMULATOR: &str = "+46790645100";
/// See the comment above [`SUCCESS_SIMULATOR`].
const BLOCKED_SIMULATOR: &str = "+46790645102";

/// A destination number no simulator table names, of another country, so its outcome is that
/// of a message a carrier took.
const ORDINARY_NUMBER: &str = "+447700900123";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_pinpointsmsvoicev2_pinpointsmsvoicev2::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One call of the JSON wire a service declares: `POST /` with the `X-Amz-Target` its
/// protocol names.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    host: &str,
    content_type: &str,
    target: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", content_type)
        .header("x-amz-target", target)
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// One operation of AWS End User Messaging SMS and Voice over the `awsJson1_0` wire its
/// model declares (`POST /` with `X-Amz-Target: PinpointSMSVoiceV2.<Op>`), signed for
/// `sms-voice` — that model's own `sigv4Name`.
async fn sms_voice(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    json_call(
        router,
        "sms-voice",
        &format!("sms-voice.{REGION}.amazonaws.com"),
        "application/x-amz-json-1.0",
        &format!("PinpointSMSVoiceV2.{operation}"),
        body,
    )
    .await
}

/// One CloudWatch Logs operation over the `awsJson1_1` wire its model declares.
async fn logs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    json_call(
        router,
        "logs",
        &format!("logs.{REGION}.amazonaws.com"),
        "application/x-amz-json-1.1",
        &format!("Logs_20140328.{operation}"),
        body,
    )
    .await
}

/// One call that must be served, with its answer.
async fn served(case: &str, operation: &str, answered: (u16, Value)) -> Value {
    let (status, body) = answered;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {operation}, got {status} with {body}"
    );
    body
}

/// A log group ARN of this account, as a `CloudWatchLogsDestination` names one
/// (`arn:aws:logs:<region>:<account>:log-group:<name>`).
fn log_group_arn(name: &str) -> String {
    format!("arn:aws:logs:{REGION}:{ACCOUNT_ID}:log-group:{name}")
}

/// The role a `CloudWatchLogsDestination` names as the identity that writes the events.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT_ID}:role/{name}")
}

/// Create the log group an event destination is pointed at: a `CloudWatchLogsDestination`
/// names a group of the ACCOUNT's, so the account creates it.
async fn create_log_group(router: &MultiServiceRouter, case: &str, name: &str) {
    served(
        case,
        "CreateLogGroup",
        logs(router, "CreateLogGroup", &json!({ "logGroupName": name })).await,
    )
    .await;
}

/// Create one configuration set and, on it, one event destination pointed at `log_group`.
async fn create_destination(
    router: &MultiServiceRouter,
    case: &str,
    set: &str,
    destination: &str,
    matching_event_types: &[&str],
    log_group: &str,
) {
    served(
        case,
        "CreateEventDestination",
        sms_voice(
            router,
            "CreateEventDestination",
            &json!({
                "ConfigurationSetName": set,
                "EventDestinationName": destination,
                "MatchingEventTypes": matching_event_types,
                "CloudWatchLogsDestination": {
                    "IamRoleArn": role_arn("sms-events-writer"),
                    "LogGroupArn": log_group_arn(log_group),
                },
            }),
        )
        .await,
    )
    .await;
}

/// Send one text message and answer the `MessageId` it was accepted under.
async fn send_text(
    router: &MultiServiceRouter,
    case: &str,
    set: &str,
    destination_phone_number: &str,
    context: &Value,
    dry_run: bool,
) -> String {
    let answered = served(
        case,
        "SendTextMessage",
        sms_voice(
            router,
            "SendTextMessage",
            &json!({
                "ConfigurationSetName": set,
                "DestinationPhoneNumber": destination_phone_number,
                "MessageBody": "a message a client wants the outcome of",
                "MessageType": "TRANSACTIONAL",
                "DryRun": dry_run,
                "Context": context,
            }),
        )
        .await,
    )
    .await;
    answered["MessageId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the send answers a MessageId, got {answered}"))
        .to_string()
}

/// The records of `log_group` that name `message_id`, as a client correlating a send with its
/// events reads them: `FilterLogEvents` under the JSON pattern that selects on the record's
/// own `messageId`, each event's `message` parsed as the JSON document it is.
async fn records_for(
    router: &MultiServiceRouter,
    case: &str,
    log_group: &str,
    message_id: &str,
) -> Vec<Value> {
    let answered = served(
        case,
        "FilterLogEvents",
        logs(
            router,
            "FilterLogEvents",
            &json!({
                "logGroupName": log_group,
                "filterPattern": format!("{{ $.messageId = \"{message_id}\" }}"),
            }),
        )
        .await,
    )
    .await;
    answered["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(str::to_string))
        .map(|message| {
            serde_json::from_str(&message).unwrap_or_else(|error| {
                panic!("case {case:?}: every published record is JSON, got {error} in {message}")
            })
        })
        .collect()
}

/// Look for the records of `message_id` until one carries `isFinal`, so a loaded machine
/// cannot turn the publication into a timing assertion. Answers every record of that message.
async fn final_record(
    router: &MultiServiceRouter,
    case: &str,
    log_group: &str,
    message_id: &str,
) -> Value {
    let deadline = std::time::Instant::now() + DELIVERY_DEADLINE;
    loop {
        let records = records_for(router, case, log_group, message_id).await;
        if let Some(reported) = records
            .iter()
            .find(|record| record["isFinal"] == Value::Bool(true))
        {
            return reported.clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: a final event for {message_id} must reach {log_group}, got the \
             records {records:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// One row of the publication table: the number a send names, what the destination watching
/// the group declares as its `MatchingEventTypes`, and the outcome the record must report.
struct Row {
    case: &'static str,
    id: &'static str,
    destination_phone_number: &'static str,
    matching_event_types: &'static [&'static str],
    event_type: &'static str,
    message_status: &'static str,
    message_status_description: &'static str,
    iso_country_code: &'static str,
    context: &'static [(&'static str, &'static str)],
}

/// Every row this suite drives; see [`Row`].
const ROWS: &[Row] = &[
    Row {
        case: "the published success simulator number, to a destination watching every event",
        id: "success-all",
        destination_phone_number: SUCCESS_SIMULATOR,
        matching_event_types: &["ALL"],
        event_type: "TEXT_SUCCESSFUL",
        message_status: "SUCCESSFUL",
        message_status_description: "Message has been accepted by phone carrier",
        iso_country_code: "SE",
        context: &[],
    },
    Row {
        case: "the published blocked simulator number, with a Context to echo",
        id: "blocked-all",
        destination_phone_number: BLOCKED_SIMULATOR,
        matching_event_types: &["ALL"],
        event_type: "TEXT_BLOCKED",
        message_status: "BLOCKED",
        message_status_description: "Phone has blocked SMS",
        iso_country_code: "SE",
        context: &[("campaign", "spring"), ("tenant", "42")],
    },
    Row {
        case: "a number of another country, to a destination watching the text family",
        id: "ordinary-text-all",
        destination_phone_number: ORDINARY_NUMBER,
        matching_event_types: &["TEXT_ALL"],
        event_type: "TEXT_SUCCESSFUL",
        message_status: "SUCCESSFUL",
        message_status_description: "Message has been accepted by phone carrier",
        iso_country_code: "GB",
        context: &[("source", "cross-service-suite")],
    },
];

/// The `Context` map a row's send carries.
fn context_of(row: &Row) -> Value {
    let mut map = serde_json::Map::new();
    for (key, value) in row.context {
        map.insert((*key).to_string(), Value::String((*value).to_string()));
    }
    Value::Object(map)
}

/// Each send publishes its outcome event where it was configured to, and nowhere else: the
/// group a matching destination names takes the record, and a group whose destination watches
/// a DIFFERENT event stays empty.
#[test]
fn each_send_publishes_its_outcome_to_the_destinations_whose_event_types_cover_it() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime");
    runtime.block_on(async {
        let router = build_router();
        for row in ROWS {
            let case = row.case;
            let set = format!("set-{}", row.id);
            let matching_group = format!("/sim2real/sms-events/{}", row.id);
            // A second destination on the SAME set, watching an event this send does not
            // end in: it must report nothing, which is what makes the matching reading
            // observable rather than "every destination takes everything".
            let other_event = if row.event_type == "TEXT_BLOCKED" {
                "TEXT_SUCCESSFUL"
            } else {
                "TEXT_BLOCKED"
            };
            let unmatched_group = format!("/sim2real/sms-events/{}-unmatched", row.id);

            served(
                case,
                "CreateConfigurationSet",
                sms_voice(
                    &router,
                    "CreateConfigurationSet",
                    &json!({ "ConfigurationSetName": set }),
                )
                .await,
            )
            .await;
            create_log_group(&router, case, &matching_group).await;
            create_log_group(&router, case, &unmatched_group).await;
            create_destination(
                &router,
                case,
                &set,
                "all-to-logs",
                row.matching_event_types,
                &matching_group,
            )
            .await;
            create_destination(
                &router,
                case,
                &set,
                "other-event-to-logs",
                &[other_event],
                &unmatched_group,
            )
            .await;

            let context = context_of(row);
            let message_id = send_text(
                &router,
                case,
                &set,
                row.destination_phone_number,
                &context,
                false,
            )
            .await;
            let record = final_record(&router, case, &matching_group, &message_id).await;

            assert_eq!(
                record["eventType"], row.event_type,
                "case {case:?}: expected eventType {:?}, got {record}",
                row.event_type
            );
            assert_eq!(
                record["messageStatus"], row.message_status,
                "case {case:?}: expected messageStatus {:?}, got {record}",
                row.message_status
            );
            assert_eq!(
                record["messageStatusDescription"], row.message_status_description,
                "case {case:?}: expected messageStatusDescription {:?}, got {record}",
                row.message_status_description
            );
            assert_eq!(
                record["messageId"], message_id,
                "case {case:?}: the record names the send it reports, got {record}"
            );
            assert_eq!(
                record["destinationPhoneNumber"], row.destination_phone_number,
                "case {case:?}: the record echoes the destination number, got {record}"
            );
            assert_eq!(
                record["isoCountryCode"], row.iso_country_code,
                "case {case:?}: expected the destination number's country {:?}, got {record}",
                row.iso_country_code
            );
            // These sends name no `OriginationIdentity` and the account holds none, so the
            // message went out from the shared sender id and the record names it as the
            // sender.
            assert_eq!(
                record["originationPhoneNumber"],
                service_com_amazonaws_pinpointsmsvoicev2_pinpointsmsvoicev2::state::SHARED_SENDER_ID,
                "case {case:?}: expected the shared sender id as the sender, got {record}"
            );
            // Every row's body is short and written in the GSM 7-bit default alphabet, so
            // the record measures it as one part of that alphabet.
            assert_eq!(
                (
                    record["messageEncoding"].clone(),
                    record["totalMessageParts"].clone()
                ),
                (json!("GSM"), json!(1)),
                "case {case:?}: expected a one-part GSM body, got {record}"
            );
            if row.context.is_empty() {
                assert!(
                    record.get("context").is_none(),
                    "case {case:?}: a send carrying no Context names no context, got {record}"
                );
            } else {
                assert_eq!(
                    record["context"], context,
                    "case {case:?}: expected the Context echoed as {context}, got {record}"
                );
            }

            // The other destination watches another event, so its group holds nothing for
            // this message — and the record above proves the publication had already run.
            let unmatched = records_for(&router, case, &unmatched_group, &message_id).await;
            assert!(
                unmatched.is_empty(),
                "case {case:?}: a destination watching {other_event:?} must report nothing \
                 for a {:?} event, got {unmatched:?}",
                row.event_type
            );
        }
    });
}

/// A `DryRun` send publishes NO event, while a real send to the same destination does: the
/// real send's record is the control that shows the publication ran at all.
#[test]
fn a_dry_run_publishes_no_event_while_a_real_send_does() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime");
    runtime.block_on(async {
        let router = build_router();
        let case = "a dry run and a real send to one configuration set";
        let set = "set-dry-run";
        let group = "/sim2real/sms-events/dry-run";
        served(
            case,
            "CreateConfigurationSet",
            sms_voice(
                &router,
                "CreateConfigurationSet",
                &json!({ "ConfigurationSetName": set }),
            )
            .await,
        )
        .await;
        create_log_group(&router, case, group).await;
        create_destination(&router, case, set, "all-to-logs", &["ALL"], group).await;

        let context = json!({ "leg": "dry-run" });
        let dry_run_id =
            send_text(&router, case, set, SUCCESS_SIMULATOR, &context, true).await;
        let real_id = send_text(&router, case, set, SUCCESS_SIMULATOR, &context, false).await;
        assert_ne!(
            dry_run_id, real_id,
            "case {case:?}: a dry run mints a MessageId of its own, got {dry_run_id} twice"
        );

        // The real send's final event is what says the destination is working; only then is
        // the absence of the dry run's own record evidence of anything.
        let record = final_record(&router, case, group, &real_id).await;
        assert_eq!(
            record["eventType"], "TEXT_SUCCESSFUL",
            "case {case:?}: expected the real send's outcome event, got {record}"
        );

        let dry_run_records = records_for(&router, case, group, &dry_run_id).await;
        assert!(
            dry_run_records.is_empty(),
            "case {case:?}: a DryRun send publishes nothing, got {dry_run_records:?}"
        );
    });
}
