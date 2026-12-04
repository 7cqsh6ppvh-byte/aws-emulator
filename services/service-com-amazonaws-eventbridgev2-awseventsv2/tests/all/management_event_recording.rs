// SPDX-License-Identifier: CC0-1.0

//! What this service RECORDS of the calls it serves: the management events CloudTrail's
//! `LookupEvents` reports for the EventBridge v2 endpoint.
//!
//! RULE: a service that serves a control-plane API call records it as a management event of
//! its own event source, whatever that call answered — a call it served and a call its
//! handler REFUSED are both events of the account — each carrying the operation's own
//! `readOnly`, the Region the call was signed for, the account it was served for, the
//! `requestParameters` it was dispatched with, the `responseElements` a mutating call
//! answered, and the error code and message the caller was answered with on a refusal (with
//! no `responseElements` at all). A call on the CONTENTS of a resource is no control-plane
//! call, so event history holds none.
//!
//! This endpoint's event source is its OWN (`eventsv2.amazonaws.com`, from its
//! `awsService.endpointPrefix`), not the EventBridge endpoint's: the two APIs share one
//! SigV4 signing name and are two sources in event history.
//!
//! The rows span what the rule generalises over: which operation was called (a create, a read
//! of what it created, a tag write, a tag read), both outcomes a served call can have
//! (answered, refused by the handler), the two `readOnly` values, and — on the other side of
//! the rule — the publication that is recorded nowhere in event history.
//!
//! Every call goes over the wire as a client's would (`rpcv2Cbor`, `POST
//! /service/AWSEventsV2/operation/<Operation>`) and the records are read back out of the
//! SHARED log in the engine: the one store CloudTrail's `LookupEvents` reports.

use std::collections::HashMap;
use std::sync::Arc;

use aws_smithy_schema::codec::{Codec, FinishSerializer};
use aws_smithy_schema::serde::{SerializableStruct, ShapeSerializer};
use aws_smithy_schema_server::CborCodec;
use engine::InMemoryEngine;
use serde_json::{json, Value};
use service_common::management_events::{ManagementEvent, ManagementEventLog};
use smithy_server_runtime::{DeserializableStruct, MultiServiceRouter, Operation};

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_event_bus::CreateEventBus;
use eventsv2::ops::describe_event_bus::DescribeEventBus;
use eventsv2::ops::list_tags_for_resource::ListTagsForResource;
use eventsv2::ops::put_events::PutEvents;
use eventsv2::ops::tag_resource::TagResource;
use eventsv2::ops::types::{
    CreateEventBusInput, DescribeEventBusInput, ListTagsForResourceInput, PutEventsInput,
    PutEventsRequestEntry, TagResourceInput,
};

use crate::modelled_input_refusal::{refusal, rendered, POLL_DEADLINE, POLL_INTERVAL, REGION};

/// The `eventSource` CloudTrail stamps on a management event of this endpoint, spelled here
/// independently of the crate under test.
///
/// SOURCE: `smithy_query(query="service_info")` — this service declares no
/// `cloudTrailEventSource` and its `awsService.endpointPrefix` is `eventsv2`, which
/// CloudTrail stamps in its `<endpointPrefix>.amazonaws.com` form.
const EVENT_SOURCE: &str = "eventsv2.amazonaws.com";

/// The bus the audited calls create, read and tag.
const BUS: &str = "audited-event-bus";

/// The tag pair the create carries, so a record can be read for it.
const TAG_KEY: &str = "sim2real";
const TAG_VALUE: &str = "dup";

/// The error shape a create of a name already taken answers with, and the status the model
/// declares for it (`smithy_query(query="operation",operation="CreateEventBus")`:
/// `ResourceAlreadyExistsException`, `@httpError 409`).
const RESOURCE_ALREADY_EXISTS_EXCEPTION: &str = "ResourceAlreadyExistsException";
const RESOURCE_ALREADY_EXISTS_STATUS: u16 = 409;

/// One emulator carrying only this service, with the shared engine kept in hand: the log
/// read back below is the one the service wrote to.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(eventsv2::EmulatedService::new(Arc::clone(&engine)));
    Emulator { router, engine }
}

impl Emulator {
    /// Dispatch the typed `input` of operation `O` on this service's own wire.
    async fn call<O: Operation>(&self, input: &O::Input) -> (u16, bytes::Bytes) {
        let codec = CborCodec::default();
        let mut serializer = codec.create_serializer();
        serializer
            .write_struct(O::INPUT_SCHEMA, input as &dyn SerializableStruct)
            .unwrap_or_else(|e| panic!("{}: encoding the input must succeed, got {e:?}", O::NAME));
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("/service/AWSEventsV2/operation/{}", O::NAME))
            .header("host", format!("eventsv2.{REGION}.amazonaws.com"))
            .header("content-type", "application/cbor")
            .header("smithy-protocol", "rpc-v2-cbor")
            .header(
                // Nothing is verified: the router runs with request authentication off.
                // What the scope carries is the Region and the key id a handler reads.
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/events/\
                     aws4_request, SignedHeaders=host;x-amz-date, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(serializer.finish()))
            .expect("the harness request is well formed");
        let response = self.router.dispatch(request).await;
        (response.status().as_u16(), response.into_body())
    }

    /// Every record the shared log holds, oldest first, as the documents CloudTrail reports.
    fn recorded(&self) -> Vec<Value> {
        let log = self.engine.state::<ManagementEventLog>();
        let guard = log.lock();
        guard
            .iter()
            .map(ManagementEvent::to_cloudtrail_event_json)
            .collect()
    }

    /// Look again until the bus at `arn` REPORTS `ACTIVE`.
    ///
    /// Provisioning is asynchronous, so this polls the CONDITION under a generous deadline
    /// rather than waiting a fixed time, and stops as soon as it holds.
    async fn await_active(&self, arn: &str) {
        let deadline = std::time::Instant::now() + POLL_DEADLINE;
        loop {
            let (status, body) = self
                .call::<DescribeEventBus<InMemoryEngine>>(&DescribeEventBusInput {
                    event_bus_arn: arn.to_string(),
                })
                .await;
            assert_eq!(
                status,
                200,
                "DescribeEventBus must be served, got {status} with {:?}",
                rendered(&body)
            );
            let codec = CborCodec::default();
            let mut deserializer = codec.create_deserializer(&body);
            let reported =
                <DescribeEventBus<InMemoryEngine> as Operation>::Output::deserialize(
                    &mut deserializer,
                )
                .expect("the read's body decodes as its modelled output")
                .state;
            if reported.as_deref() == Some("ACTIVE") {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the bus {arn} never reported ACTIVE, last reported {reported:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// The ONE record of `records` that names `event_name` and reports `error_code`.
fn record_of<'a>(
    case: &str,
    records: &'a [Value],
    event_name: &str,
    error_code: Option<&str>,
) -> &'a Value {
    let found: Vec<&'a Value> = records
        .iter()
        .filter(|document| document.get("eventName") == Some(&json!(event_name)))
        .filter(|document| document.get("errorCode").and_then(Value::as_str) == error_code)
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one record of {event_name} with errorCode \
         {error_code:?}, got {found:?}"
    );
    found[0]
}

/// What every record of a served call must carry beside its own parameters: the identity of
/// the call, the Region and the account, and `readOnly` as the operation's own semantics
/// decide it.
fn assert_envelope(case: &str, document: &Value, event_name: &str, read_only: bool) {
    assert_eq!(
        (
            document.get("eventName"),
            document.get("eventSource"),
            document.get("eventType"),
            document.get("eventCategory"),
            document.get("managementEvent"),
            document.get("readOnly"),
            document.get("awsRegion"),
            document.get("recipientAccountId"),
        ),
        (
            Some(&json!(event_name)),
            Some(&json!(EVENT_SOURCE)),
            Some(&json!("AwsApiCall")),
            Some(&json!("Management")),
            Some(&json!(true)),
            Some(&json!(read_only)),
            Some(&json!(REGION)),
            Some(&json!(engine::emulator_account_id())),
        ),
        "case {case:?}: expected the served call's own record, got {document}"
    );
}

/// A tag set as a request's `Tags` member.
fn tags(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

#[tokio::test]
async fn every_control_plane_call_is_recorded_as_a_management_event_of_this_endpoint() {
    let aws = emulator();

    // The create, with the tag pair a record must report.
    let (status, body) = aws
        .call::<CreateEventBus<InMemoryEngine>>(&CreateEventBusInput {
            name: BUS.to_string(),
            client_token: Some("token-for-the-audited-create".to_string()),
            tags: Some(tags(&[(TAG_KEY, TAG_VALUE)])),
            ..Default::default()
        })
        .await;
    assert_eq!(
        status,
        200,
        "CreateEventBus must be served, got {status} with {:?}",
        rendered(&body)
    );
    let arn = {
        let codec = CborCodec::default();
        let mut deserializer = codec.create_deserializer(&body);
        <CreateEventBus<InMemoryEngine> as Operation>::Output::deserialize(&mut deserializer)
            .expect("the create's body decodes as its modelled output")
            .event_bus_arn
            .expect("CreateEventBus reports an EventBusArn")
    };

    // The same name again, under a token of its own so idempotency does not answer it: the
    // call this account's API REFUSED, which is event history all the same.
    let (status, body) = aws
        .call::<CreateEventBus<InMemoryEngine>>(&CreateEventBusInput {
            name: BUS.to_string(),
            client_token: Some("token-for-the-refused-create".to_string()),
            ..Default::default()
        })
        .await;
    let (code, message) = refusal("the create of a name already taken", &body);
    assert_eq!(
        (status, code.as_str()),
        (
            RESOURCE_ALREADY_EXISTS_STATUS,
            RESOURCE_ALREADY_EXISTS_EXCEPTION
        ),
        "a create of a name already taken must be refused {RESOURCE_ALREADY_EXISTS_EXCEPTION} \
         ({RESOURCE_ALREADY_EXISTS_STATUS}), got {status} with {code:?}"
    );

    // A read of what the create made, a tag write and a tag read: the other rows of the
    // table, differing in `readOnly` and in which members their parameters carry.
    let (status, body) = aws
        .call::<DescribeEventBus<InMemoryEngine>>(&DescribeEventBusInput {
            event_bus_arn: arn.clone(),
        })
        .await;
    assert_eq!(
        status,
        200,
        "DescribeEventBus must be served, got {status} with {:?}",
        rendered(&body)
    );
    let (status, body) = aws
        .call::<TagResource<InMemoryEngine>>(&TagResourceInput {
            resource_arn: arn.clone(),
            tags: tags(&[("owner", "audit")]),
        })
        .await;
    assert_eq!(
        status,
        200,
        "TagResource must be served, got {status} with {:?}",
        rendered(&body)
    );
    let (status, body) = aws
        .call::<ListTagsForResource<InMemoryEngine>>(&ListTagsForResourceInput {
            resource_arn: arn.clone(),
        })
        .await;
    assert_eq!(
        status,
        200,
        "ListTagsForResource must be served, got {status} with {:?}",
        rendered(&body)
    );

    let records = aws.recorded();
    let reported: Vec<&str> = records
        .iter()
        .filter_map(|document| document["eventName"].as_str())
        .collect();
    assert_eq!(
        reported,
        vec![
            "CreateEventBus",
            "CreateEventBus",
            "DescribeEventBus",
            "TagResource",
            "ListTagsForResource",
        ],
        "expected one record per served call, in call order, got {reported:?}"
    );

    // The served create: its parameters, and the ARN it answered.
    let created = record_of("the create", &records, "CreateEventBus", None);
    assert_envelope("the create", created, "CreateEventBus", false);
    assert_eq!(
        (
            created.pointer("/requestParameters/name"),
            created.pointer(&format!("/requestParameters/tags/{TAG_KEY}")),
            created.pointer("/responseElements/eventBusArn"),
            created.get("errorCode"),
            created.get("errorMessage"),
        ),
        (
            Some(&json!(BUS)),
            Some(&json!(TAG_VALUE)),
            Some(&json!(arn)),
            None,
            None,
        ),
        "case \"the create\": expected the create's own record, got {created}"
    );

    // The refused create: the same operation, recorded under the code and the sentence the
    // caller was answered with, with nothing for a response it never got.
    let refused = record_of(
        "the create of a name already taken",
        &records,
        "CreateEventBus",
        Some(RESOURCE_ALREADY_EXISTS_EXCEPTION),
    );
    assert_envelope(
        "the create of a name already taken",
        refused,
        "CreateEventBus",
        false,
    );
    assert_eq!(
        (
            refused.pointer("/requestParameters/name"),
            refused.get("errorCode"),
            refused.get("errorMessage"),
            refused.get("responseElements"),
        ),
        (
            Some(&json!(BUS)),
            Some(&json!(RESOURCE_ALREADY_EXISTS_EXCEPTION)),
            Some(&json!(message)),
            Some(&Value::Null),
        ),
        "case \"the create of a name already taken\": expected the refusal's own record, got \
         {refused}"
    );

    // The read: `readOnly`, and no response elements at all — CloudTrail records a read with
    // a null `responseElements`.
    let read = record_of("the read", &records, "DescribeEventBus", None);
    assert_envelope("the read", read, "DescribeEventBus", true);
    assert_eq!(
        (
            read.pointer("/requestParameters/eventBusArn"),
            read.get("responseElements"),
        ),
        (Some(&json!(arn)), Some(&Value::Null)),
        "case \"the read\": expected the read's own record, got {read}"
    );

    // The tag write: the pair it wrote and the resource it wrote to, which is what a client
    // reconciling "who tagged this" reads out of event history.
    let tagged = record_of("the tag write", &records, "TagResource", None);
    assert_envelope("the tag write", tagged, "TagResource", false);
    assert_eq!(
        (
            tagged.pointer("/requestParameters/resourceArn"),
            tagged.pointer("/requestParameters/tags/owner"),
        ),
        (Some(&json!(arn)), Some(&json!("audit"))),
        "case \"the tag write\": expected the tag write's own record, got {tagged}"
    );

    // The tag read, which changes nothing and is recorded as a read.
    let tag_read = record_of("the tag read", &records, "ListTagsForResource", None);
    assert_envelope("the tag read", tag_read, "ListTagsForResource", true);
    assert_eq!(
        (
            tag_read.pointer("/requestParameters/resourceArn"),
            tag_read.get("responseElements"),
        ),
        (Some(&json!(arn)), Some(&Value::Null)),
        "case \"the tag read\": expected the tag read's own record, got {tag_read}"
    );
}

#[tokio::test]
async fn a_publication_is_not_event_history() {
    let aws = emulator();
    let (status, body) = aws
        .call::<CreateEventBus<InMemoryEngine>>(&CreateEventBusInput {
            name: BUS.to_string(),
            client_token: Some("token-for-the-publication-bus".to_string()),
            ..Default::default()
        })
        .await;
    assert_eq!(
        status,
        200,
        "CreateEventBus must be served, got {status} with {:?}",
        rendered(&body)
    );
    let arn = {
        let codec = CborCodec::default();
        let mut deserializer = codec.create_deserializer(&body);
        <CreateEventBus<InMemoryEngine> as Operation>::Output::deserialize(&mut deserializer)
            .expect("the create's body decodes as its modelled output")
            .event_bus_arn
            .expect("CreateEventBus reports an EventBusArn")
    };

    // A publication is refused while the bus is still provisioning, so the condition the
    // emulator owes is polled for rather than waited out.
    aws.await_active(&arn).await;

    let before = aws.recorded().len();
    let (status, body) = aws
        .call::<PutEvents<InMemoryEngine>>(&PutEventsInput {
            event_bus_arn: arn,
            entries: vec![PutEventsRequestEntry {
                source: "sim2real.audit".to_string(),
                detail_type: "audited".to_string(),
                detail: Some("{}".to_string()),
                ..Default::default()
            }],
            ..Default::default()
        })
        .await;
    assert_eq!(
        status,
        200,
        "PutEvents must be served, got {status} with {:?}",
        rendered(&body)
    );

    // A call on the CONTENTS of a bus is a CloudTrail DATA event, which is never event
    // history: the log a lookup reports gained no record of it.
    let records = aws.recorded();
    assert_eq!(
        records.len(),
        before,
        "expected event history to gain no record of a publication, got {records:?}"
    );
    assert!(
        !records
            .iter()
            .any(|document| document.get("eventName") == Some(&json!("PutEvents"))),
        "expected event history to hold no PutEvents record, got {records:?}"
    );
}
