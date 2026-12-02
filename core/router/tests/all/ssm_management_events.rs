// SPDX-License-Identifier: CC0-1.0

//! Amazon Systems Manager control-plane calls in CloudTrail event history, across two
//! services on one engine.
//!
//! RULE: a service that serves a control-plane API call records it as a management event of
//! that service whether it SERVED the call or REFUSED it, so `cloudtrail:LookupEvents`
//! reports every one of them under its own `eventName` with that service's `eventSource` —
//! a served call with the parameters the request carried and `readOnly` taken from the
//! operation's own semantics, a failed one with the FAULT SHAPE's name as `errorCode` and
//! the message the caller was answered with, and every member the serving model declares
//! `@sensitive` replaced by CloudTrail's fixed redaction literal.
//!
//! Only a cross-service suite can pin this: the record is written by the service that SERVES
//! the call (Amazon SSM, awsJson1_1) and read back through CloudTrail (awsJson1_1) — two
//! services over ONE engine, as `core/router/src/lib.rs` mounts them.
//!
//! The rows span what the rule generalises over: the OUTCOME (a call served, one the handler
//! refused, one refused at the request boundary before any handler ran), the KIND of
//! operation (a write, a read), and whether the call carried a member of the name the
//! serving service withholds — the parameter value the model declares `@sensitive`, and a
//! tag's value, which carries that same member name.
//!
//! Every call goes over the wire, on a router with request authentication off as every suite
//! in this crate runs it. Assembling the whole router costs stack (see `boot_serve.rs`), so
//! it is built — and the requests driven — on a sized thread.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every call below is signed for, and so the Region the records live in.
const REGION: &str = "us-west-2";

/// The access key id every call carries.
const ACCESS_KEY_ID: &str = "AKIDTEST";

/// The `eventSource` CloudTrail stamps on an Amazon SSM management event.
const SSM_EVENT_SOURCE: &str = "ssm.amazonaws.com";

/// The literal CloudTrail stores in place of a sensitive request member's value.
const REDACTED: &str = "HIDDEN_DUE_TO_SECURITY_REASONS";

/// The parameter value the write below carries. A value that appears nowhere else, so
/// finding it in a record would be unambiguous.
const PARAMETER_VALUE: &str = "n0t-in-the-trail";

/// The name of the window the served create mints.
const WINDOW_NAME: &str = "audited-window";

/// A `WindowId` of the form the modelled `MaintenanceWindowId` pattern requires
/// (`^mw-[0-9a-f]{17}$`) that no create has minted.
const UNKNOWN_WINDOW_ID: &str = "mw-00000000000000000";

/// The tag the tagging call below puts on the created window.
const TAG_KEY: &str = "Owner";

/// The value of that tag. Withheld from the record for the reason the serving service's
/// `SENSITIVE_MEMBERS` gives: the set is matched at member-name grain, and `Value` is the
/// name the parameter value carries.
const TAG_VALUE: &str = "an-operations-team";

/// What one call answered.
struct Answer {
    status: u16,
    body: bytes::Bytes,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&self.body).unwrap_or(Value::Null)
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// Dispatch one `awsJson1_1` request signed for `signing_name`, targeting `target`.
fn dispatch(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing_name: &str,
    target: &str,
    body: &Value,
) -> Answer {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host.clone())
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", target)
        .header(
            // The signature is never checked: this router runs with authentication off.
            // What the scope carries is the key id and the Region a handler reads.
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential={ACCESS_KEY_ID}/20260101/{REGION}/{signing_name}/aws4_request, \
                 SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// One call to Amazon SSM.
fn ssm(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    operation: &str,
    body: &Value,
) -> Answer {
    dispatch(
        router,
        runtime,
        "ssm",
        &format!("AmazonSSM.{operation}"),
        body,
    )
}

/// `cloudtrail:LookupEvents` filtered on one attribute, answering each event's
/// `CloudTrailEvent` document.
fn lookup(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    attribute_key: &str,
    attribute_value: &str,
) -> Vec<Value> {
    let answered = dispatch(
        router,
        runtime,
        "cloudtrail",
        "CloudTrail_20131101.LookupEvents",
        &json!({
            "LookupAttributes": [{
                "AttributeKey": attribute_key,
                "AttributeValue": attribute_value,
            }],
        }),
    );
    assert_eq!(
        answered.status,
        200,
        "LookupEvents({attribute_key}={attribute_value}) must succeed, got {} with {:?}",
        answered.status,
        answered.text()
    );
    answered.json()["Events"]
        .as_array()
        .unwrap_or_else(|| panic!("LookupEvents reports an Events list, got {}", answered.text()))
        .iter()
        .map(|event| {
            let document = event["CloudTrailEvent"]
                .as_str()
                .unwrap_or_else(|| panic!("an event carries its CloudTrailEvent: {event}"));
            serde_json::from_str(document)
                .unwrap_or_else(|error| panic!("CloudTrailEvent is JSON ({error}): {document}"))
        })
        .collect()
}

/// The error code an `awsJson1_1` failure names in its body's `__type`, without the shape id
/// a protocol may qualify it with.
fn error_code(answered: &Answer) -> String {
    answered.json()["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The ONE record among `events` that is of `event_name`, failed with `error_code` (or
/// succeeded, for `None`) and carries request parameters when `with_parameters`.
///
/// Those three facts tell every row below apart: three calls of one operation are recorded,
/// and a call refused at the request boundary carries no parameters at all, because the
/// parameters report what a call that was DISPATCHED carried.
fn one_record<'a>(
    case: &str,
    events: &'a [Value],
    event_name: &str,
    error_code: Option<&str>,
    with_parameters: bool,
) -> &'a Value {
    let found: Vec<&Value> = events
        .iter()
        .filter(|event| event.get("eventName") == Some(&json!(event_name)))
        .filter(|event| {
            event.get("errorCode").and_then(Value::as_str) == error_code
                && (event.get("requestParameters") != Some(&Value::Null)) == with_parameters
        })
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one {event_name} record with errorCode \
         {error_code:?} and parameters={with_parameters}, got {events:?}"
    );
    found[0]
}

#[test]
fn ssm_management_calls_are_in_cloudtrail_event_history() {
    std::thread::Builder::new()
        .name("ssm-management-events".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread runtime");

            // A create the service serves.
            let created = ssm(
                &router,
                &runtime,
                "CreateMaintenanceWindow",
                &json!({
                    "Name": WINDOW_NAME,
                    "Schedule": "cron(0 8 ? * MON *)",
                    "Duration": 2,
                    "Cutoff": 1,
                    "AllowUnassociatedTargets": false,
                }),
            );
            assert_eq!(
                created.status,
                200,
                "the create must be served, got {} with {:?}",
                created.status,
                created.text()
            );
            let window_id = created.json()["WindowId"]
                .as_str()
                .unwrap_or_else(|| panic!("a create reports a WindowId, got {}", created.text()))
                .to_string();

            // A create the HANDLER refuses: a cutoff counted back from the end of a window
            // that lasts fewer hours leaves no span in which a task could start.
            let handler_refused = ssm(
                &router,
                &runtime,
                "CreateMaintenanceWindow",
                &json!({
                    "Name": "refused-by-the-handler",
                    "Schedule": "cron(0 8 ? * MON *)",
                    "Duration": 2,
                    "Cutoff": 2,
                    "AllowUnassociatedTargets": false,
                }),
            );
            assert_eq!(
                handler_refused.status,
                400,
                "a cutoff that is not under the duration is refused, got {} with {:?}",
                handler_refused.status,
                handler_refused.text()
            );
            let handler_refusal_message = handler_refused.json()["message"]
                .as_str()
                .unwrap_or_default()
                .to_string();

            // A create refused at the request BOUNDARY: `Duration` is modelled
            // `range 1..24`, so the constraint walk refuses it before any handler runs.
            let boundary_refused = ssm(
                &router,
                &runtime,
                "CreateMaintenanceWindow",
                &json!({
                    "Name": "refused-at-the-boundary",
                    "Schedule": "cron(0 8 ? * MON *)",
                    "Duration": 0,
                    "Cutoff": 0,
                    "AllowUnassociatedTargets": false,
                }),
            );
            assert_eq!(
                boundary_refused.status,
                400,
                "a duration outside its modelled range is refused, got {} with {:?}",
                boundary_refused.status,
                boundary_refused.text()
            );

            // A read the service serves, and one it refuses.
            let read = ssm(
                &router,
                &runtime,
                "GetMaintenanceWindow",
                &json!({ "WindowId": window_id }),
            );
            assert_eq!(
                read.status,
                200,
                "the read of the created window must be served, got {} with {:?}",
                read.status,
                read.text()
            );
            let read_refused = ssm(
                &router,
                &runtime,
                "GetMaintenanceWindow",
                &json!({ "WindowId": UNKNOWN_WINDOW_ID }),
            );
            assert_eq!(
                read_refused.status,
                400,
                "an id nothing created names no window, got {} with {:?}",
                read_refused.status,
                read_refused.text()
            );

            // And a write carrying a value the model declares sensitive.
            let written = ssm(
                &router,
                &runtime,
                "PutParameter",
                &json!({
                    "Name": "/audited/parameter",
                    "Type": "String",
                    "Value": PARAMETER_VALUE,
                }),
            );
            assert_eq!(
                written.status,
                200,
                "the parameter write must be served, got {} with {:?}",
                written.status,
                written.text()
            );

            // And a write carrying a tag, whose `Value` shares its name with the parameter
            // value the model declares sensitive.
            let tagged = ssm(
                &router,
                &runtime,
                "AddTagsToResource",
                &json!({
                    "ResourceType": "MaintenanceWindow",
                    "ResourceId": window_id,
                    "Tags": [{ "Key": TAG_KEY, "Value": TAG_VALUE }],
                }),
            );
            assert_eq!(
                tagged.status,
                200,
                "the tagging call must be served, got {} with {:?}",
                tagged.status,
                tagged.text()
            );

            // Every one of those calls is in event history, found the way the check that
            // filed this issue finds them.
            let by_source = lookup(&router, &runtime, "EventSource", SSM_EVENT_SOURCE);
            assert_eq!(
                by_source.len(),
                7,
                "all seven SSM calls are recorded under {SSM_EVENT_SOURCE}, got {by_source:?}"
            );

            // (case, eventName, the errorCode the record carries, whether it carries the
            // parameters the call was dispatched with, the operation's own readOnly)
            let rows: [(&str, &str, Option<&str>, bool, bool); 7] = [
                ("the served create", "CreateMaintenanceWindow", None, true, false),
                (
                    "the create the handler refused",
                    "CreateMaintenanceWindow",
                    Some("ValidationException"),
                    true,
                    false,
                ),
                (
                    "the create refused at the boundary",
                    "CreateMaintenanceWindow",
                    Some("ValidationException"),
                    false,
                    false,
                ),
                ("the served read", "GetMaintenanceWindow", None, true, true),
                (
                    "the read that found nothing",
                    "GetMaintenanceWindow",
                    Some("DoesNotExistException"),
                    true,
                    true,
                ),
                ("the parameter write", "PutParameter", None, true, false),
                ("the tagging call", "AddTagsToResource", None, true, false),
            ];

            for (case, event_name, code, with_parameters, read_only) in rows {
                let record = one_record(case, &by_source, event_name, code, with_parameters);
                assert_eq!(
                    record.get("eventSource"),
                    Some(&json!(SSM_EVENT_SOURCE)),
                    "case {case:?}: the record names the serving service, got {record}"
                );
                assert_eq!(
                    record.get("awsRegion"),
                    Some(&json!(REGION)),
                    "case {case:?}: the record is in the Region the call was served in, got \
                     {record}"
                );
                assert_eq!(
                    record.get("readOnly"),
                    Some(&json!(read_only)),
                    "case {case:?}: readOnly is the operation's own property, got {record}"
                );
                match code {
                    None => assert_eq!(
                        record.get("errorMessage"),
                        None,
                        "case {case:?}: a served call carries no error message, got {record}"
                    ),
                    Some(_) => assert!(
                        record
                            .get("errorMessage")
                            .and_then(Value::as_str)
                            .is_some_and(|message| !message.is_empty()),
                        "case {case:?}: a failed call records the message its caller was \
                         answered with, got {record}"
                    ),
                }
            }

            // The served create's record carries the parameters the request carried, and the
            // window it minted in its response elements.
            let create = one_record("the served create", &by_source, "CreateMaintenanceWindow", None, true);
            assert_eq!(
                create.pointer("/requestParameters/name"),
                Some(&json!(WINDOW_NAME)),
                "the record names the window the call created, got {create}"
            );
            assert_eq!(
                create.pointer("/responseElements/windowId"),
                Some(&json!(window_id)),
                "a call that changed the account records what it answered, got {create}"
            );

            // The refused create's record carries the fault the CALLER saw, code and
            // message both.
            let refused = one_record(
                "the create the handler refused",
                &by_source,
                "CreateMaintenanceWindow",
                Some("ValidationException"),
                true,
            );
            assert_eq!(
                error_code(&handler_refused),
                "ValidationException",
                "the caller sees the validation refusal, got {:?}",
                handler_refused.text()
            );
            assert_eq!(
                refused.get("errorMessage"),
                Some(&json!(handler_refusal_message)),
                "the record carries the message the caller was answered with, got {refused}"
            );
            assert_eq!(
                refused.get("responseElements"),
                Some(&Value::Null),
                "a failed call answered with nothing, got {refused}"
            );

            // A read records no response elements, served or not: CloudTrail records a read
            // without them.
            for (case, code) in [
                ("the served read", None),
                ("the read that found nothing", Some("DoesNotExistException")),
            ] {
                let record = one_record(case, &by_source, "GetMaintenanceWindow", code, true);
                assert_eq!(
                    record.get("responseElements"),
                    Some(&Value::Null),
                    "case {case:?}: a reporting call records no response elements, got {record}"
                );
            }

            // The sensitive member is the redaction literal, and the plaintext is in no
            // record at all.
            let write = one_record("the parameter write", &by_source, "PutParameter", None, true);
            assert_eq!(
                write.pointer("/requestParameters/value"),
                Some(&json!(REDACTED)),
                "the parameter value must be withheld, got {write}"
            );
            assert_eq!(
                write.pointer("/requestParameters/name"),
                Some(&json!("/audited/parameter")),
                "the record names the parameter the call wrote, got {write}"
            );
            let whole_trail = by_source
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<String>>()
                .join("\n");
            assert!(
                !whole_trail.contains(PARAMETER_VALUE),
                "no record may carry the plaintext parameter value, got {whole_trail}"
            );

            // The same grain withholds a TAG's value, which carries that same member name:
            // the key the call sent is recorded, its value is not.
            let tags = one_record("the tagging call", &by_source, "AddTagsToResource", None, true);
            assert_eq!(
                tags.pointer("/requestParameters/resourceId"),
                Some(&json!(window_id)),
                "the record names the resource the call tagged, got {tags}"
            );
            assert_eq!(
                tags.pointer("/requestParameters/tags/0/key"),
                Some(&json!(TAG_KEY)),
                "the record names the tag the call put on it, got {tags}"
            );
            assert_eq!(
                tags.pointer("/requestParameters/tags/0/value"),
                Some(&json!(REDACTED)),
                "a member of the withheld name is withheld wherever it is carried, got {tags}"
            );

            // And the same records are reachable by the attribute the issue's reproduction
            // looks up with: the operation's own name.
            for (case, event_name, expected) in [
                ("every create of the window", "CreateMaintenanceWindow", 3),
                ("both reads", "GetMaintenanceWindow", 2),
                ("the parameter write", "PutParameter", 1),
                ("the tagging call", "AddTagsToResource", 1),
            ] {
                let found = lookup(&router, &runtime, "EventName", event_name);
                assert_eq!(
                    found.len(),
                    expected,
                    "case {case:?}: a lookup for EventName={event_name} reports every call of \
                     it, got {found:?}"
                );
            }
        })
        .expect("spawn the SSM management-event thread")
        .join()
        .expect("Amazon SSM control-plane calls must be in CloudTrail event history");
}
