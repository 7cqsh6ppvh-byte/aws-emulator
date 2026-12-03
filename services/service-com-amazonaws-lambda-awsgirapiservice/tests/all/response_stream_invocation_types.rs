// SPDX-License-Identifier: CC0-1.0

//! The invocation types the RESPONSE-STREAMING entry point admits, and what it answers each
//! of them with: `POST
//! /2021-11-15/functions/{FunctionName}/response-streaming-invocations`.
//!
//! RULE: this route has ONE answer for every invocation type it admits — the function runs
//! and its response is delivered as this operation's event stream: HTTP 200, `Content-Type`
//! `application/vnd.amazon.eventstream`, `X-Amz-Executed-Version` naming the version the
//! call resolved, and a `PayloadChunk` sequence terminated by `InvokeComplete`. The
//! invocation type names a value the route admits and selects nothing beyond that: there is
//! no no-content answer and no JSON body on the success path. The set it admits is the
//! invoking surface's own three values, declared for this member from the overlay model
//! beside the snapshot (`smithy-model/local-additions.json`, see
//! `smithy-model/LOCAL-ADDITIONS.md`, which the snapshot declares two of), and a value
//! outside that set is refused `400 ValidationException` stating the whole set in the order
//! this service reports that enum in.
//!
//! The rows differ along what the rule generalises over: which admitted invocation type the
//! call names (each value of the set, and the absent header that takes the documented
//! default), which version the call resolves (the unpublished one, a published one named in
//! the `Qualifier`, an alias that resolves to it), and the payload the handler is given. For
//! the refused half, the FORM of the inadmissible value (each admitted value miscased, a
//! word that is no invocation type at all, and a value from another of this model's enums).
//!
//! Beside the wire, the overlay itself is held to the snapshot it restates — every member,
//! target, bound and pattern of the operation's input, with only the third invocation type
//! added — so a restatement that drifts fails here rather than on the wire.
//!
//! The classes of fault the entry's refusals name are recorded per refusal
//! (`crate::error_fault_class`): the refusal of an invocation that names no tenant for a
//! tenant-isolated function carries its message ALONE, where the constraint refusal of a
//! value outside the invocation-type set carries the class beside it.

use std::sync::Arc;

use aws_smithy_eventstream::frame::{DecodedFrame, MessageFrameDecoder};
use aws_smithy_types::event_stream::HeaderValue;
use base64::Engine as _;
use serde_json::{json, Value};

use service_com_amazonaws_lambda_awsgirapiservice::ops::invoke_with_response_stream::ADMITTED_RESPONSE_STREAMING_INVOCATION_TYPES;

use crate::event_source_mappings::await_function_active;
use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, router_on, send, Answer, ROLE,
};

/// The published model snapshot this crate is generated from, embedded at compile time so
/// the local declaration is checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-lambda-awsgirapiservice.json"
));

/// The overlay model the local declaration is generated from, embedded for the same reason:
/// what it restates of the snapshot must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The shape the overlay restates with a value of its own, and that value: the
/// invocation-type enum of the response-streaming input, which the snapshot declares
/// without the asynchronous type the service admits.
const RESTATED_WITH_LOCAL_VALUE: (&str, &str) = (
    "com.amazonaws.lambda#ResponseStreamingInvocationType",
    "Event",
);

/// Every shape the response-streaming input is declared from, and the shapes its members
/// target — the whole restatement this suite holds to the snapshot. The OPERATION is part of
/// it because the route its `@http` trait states is where the input's `@httpLabel` is bound
/// from.
const RESTATED_FOR_THE_STREAMING_INPUT: &[&str] = &[
    "com.amazonaws.lambda#InvokeWithResponseStream",
    "com.amazonaws.lambda#InvokeWithResponseStreamRequest",
    "com.amazonaws.lambda#ResponseStreamingInvocationType",
    "com.amazonaws.lambda#NamespacedFunctionName",
    "com.amazonaws.lambda#NumericLatestPublishedOrAliasQualifier",
    "com.amazonaws.lambda#TenantId",
    "com.amazonaws.lambda#LogType",
    "com.amazonaws.lambda#Blob",
    "com.amazonaws.lambda#String",
];

/// The traits a restatement is compared on: the ones codegen reads off a model — the route
/// an operation binds, the bindings the protocol routes a member by, the constraints the
/// validating walk enforces, the enum values, the default and the sensitivity. A trait
/// nothing reads off the overlay (prose documentation, the published feature tags) is not
/// part of what is restated.
const READ_TRAITS: &[&str] = &[
    "smithy.api#http",
    "smithy.api#httpLabel",
    "smithy.api#httpHeader",
    "smithy.api#httpQuery",
    "smithy.api#httpPayload",
    "smithy.api#httpPrefixHeaders",
    "smithy.api#httpQueryParams",
    "smithy.api#httpResponseCode",
    "smithy.api#required",
    "smithy.api#length",
    "smithy.api#range",
    "smithy.api#pattern",
    "smithy.api#uniqueItems",
    "smithy.api#enumValue",
    "smithy.api#default",
    "smithy.api#sensitive",
];

/// The value set as a REFUSAL states it, which is the order this service reports that enum
/// in: recorded from the AWS answer for a value outside the set (corpus
/// `simparity-wire-aws-v1`, fixture `invoke-stream-invocation-type-enum-is-case-sensitive`,
/// step `task#5`).
const REPORTED_VALUE_SET: &str = "DryRun, RequestResponse, Event";

/// The error code the JSON protocols answer a constraint refusal with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The modelled error a refused invocation of a tenant-isolated function carries
/// (`smithy_query(query="shape", shape="InvalidParameterValueException")`: `httpError 400`).
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// Lambda's own sentence for an invocation of a tenant-isolated function that names no
/// tenant (`crate::tenant_isolated_invocation`).
const ABSENT_TENANT_ID_MESSAGE: &str = "The invoked function is enabled with tenancy \
     configuration. Add a valid tenant ID in your request and try again.";

/// The member a refusal of this service names the class of its fault in.
const FAULT_CLASS: &str = "Type";

/// The class a refusal the CALLER can fix names.
const USER_FAULT: &str = "User";

/// The header `InvocationType` is bound to (`@httpHeader X-Amz-Invocation-Type`).
const INVOCATION_TYPE_HEADER: &str = "x-amz-invocation-type";

/// The `Content-Type` an event-stream answer carries.
const EVENT_STREAM_CONTENT_TYPE: &str = "application/vnd.amazon.eventstream";

/// The runtime and handler of the package every function here is created with.
const RUNTIME: &str = "python3.12";
/// See [`RUNTIME`].
const HANDLER: &str = "lambda_function.lambda_handler";

/// A handler that answers a two-member document: a marker, so a served invocation is told
/// apart from one that ran nothing, and the event it was given back, so the stream carries
/// what the RUN produced rather than anything the request shaped.
const SOURCE: &str = "def lambda_handler(event, context):\n    \
                          return {'ran': True, 'echo': event}\n";

/// The only `TenantIsolationMode` the model declares
/// (`smithy_query(query="shape", shape="TenantIsolationMode")`).
const PER_TENANT: &str = "PER_TENANT";

/// The `shapes` object of one model document.
fn model_shapes(document: &str) -> Value {
    serde_json::from_str::<Value>(document)
        .expect("the model is JSON")
        .get("shapes")
        .expect("the model carries a shapes object")
        .clone()
}

/// The traits one declaration states that codegen READS, as a map — empty where it states
/// none of them ([`READ_TRAITS`]).
fn read_traits(declaration: &Value) -> serde_json::Map<String, Value> {
    declaration["traits"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(trait_id, _)| READ_TRAITS.contains(&trait_id.as_str()))
        .map(|(trait_id, value)| (trait_id.clone(), value.clone()))
        .collect()
}

/// The declaration of one member, as codegen reads it: its target and the traits above.
fn as_read(declaration: &Value) -> Value {
    match declaration {
        Value::Null => Value::Null,
        _ => json!({
            "target": declaration["target"].clone(),
            "traits": Value::Object(read_traits(declaration)),
        }),
    }
}

#[test]
fn the_overlay_restates_the_snapshot_exactly_but_for_the_invocation_type_it_adds() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let (local_shape, local_value) = RESTATED_WITH_LOCAL_VALUE;

    for shape_id in RESTATED_FOR_THE_STREAMING_INPUT {
        let case = *shape_id;
        let declared = &overlay[case];
        let modelled = &snapshot[case];
        assert!(
            !declared.is_null(),
            "case {case}: the overlay must restate the shape the local declaration is \
             generated from"
        );
        assert!(
            !modelled.is_null(),
            "case {case}: the overlay restates a shape the snapshot does not declare"
        );
        assert_eq!(
            declared["type"], modelled["type"],
            "case {case}: expected the type the snapshot gives it, got {}",
            declared["type"]
        );
        // The traits of the SHAPE are where a string's bounds and pattern live, and they
        // are what the validating walk enforces for every member that targets it — so they
        // must be the snapshot's own.
        assert_eq!(
            Value::Object(read_traits(declared)),
            Value::Object(read_traits(modelled)),
            "case {case}: expected the traits the snapshot states for it, got {}",
            declared["traits"]
        );

        let modelled_members = modelled["members"].as_object().cloned().unwrap_or_default();
        let declared_members = declared["members"].as_object().cloned().unwrap_or_default();
        // An operation carries its input and output beside its members, and the route its
        // `@http` trait states is what the input's path label is bound from.
        for half in ["input", "output"] {
            assert_eq!(
                declared[half], modelled[half],
                "case {case}: expected the {half} the snapshot gives it, got {}",
                declared[half]
            );
        }
        for (member, restated) in &declared_members {
            if case == local_shape && member == local_value {
                continue;
            }
            assert_eq!(
                as_read(restated),
                as_read(&modelled_members[member]),
                "case {case}: member {member} must be restated as the snapshot declares it, \
                 got {restated}"
            );
        }
        // Nothing the snapshot declares may be dropped: a member left out would be dropped
        // from the wire, and an enum value left out would be refused where the service
        // admits it.
        let dropped: Vec<&String> = modelled_members
            .keys()
            .filter(|member| !declared_members.contains_key(*member))
            .collect();
        assert!(
            dropped.is_empty(),
            "case {case}: every modelled member must be restated, dropped {dropped:?}"
        );
        let added: Vec<&str> = declared_members
            .keys()
            .filter(|member| !modelled_members.contains_key(*member))
            .map(String::as_str)
            .collect();
        let expected: Vec<&str> = if case == local_shape {
            vec![local_value]
        } else {
            Vec::new()
        };
        assert_eq!(
            added, expected,
            "case {case}: expected only the local value the overlay adds, added {added:?}"
        );
    }

    // The snapshot still declares none of the local value: when it does, the local
    // declaration should give way to the modelled one.
    assert!(
        !snapshot[local_shape]["members"]
            .as_object()
            .cloned()
            .unwrap_or_default()
            .contains_key(local_value),
        "case {local_shape}: the snapshot now declares {local_value}, so the local \
         declaration should give way to the modelled one"
    );
}

#[test]
fn the_admitted_invocation_type_catalogue_is_the_overlays_own_set() {
    // The catalogue named beside the type is held to the overlay's own enum values rather
    // than to whatever the service happens to accept.
    let overlay = model_shapes(OVERLAY);
    let (local_shape, _) = RESTATED_WITH_LOCAL_VALUE;
    let mut declared: Vec<String> = overlay[local_shape]["members"]
        .as_object()
        .expect("the overlay declares the invocation type's members")
        .values()
        .map(|member| {
            member["traits"]["smithy.api#enumValue"]
                .as_str()
                .expect("every enum member declares its value")
                .to_string()
        })
        .collect();
    declared.sort_unstable();
    let catalogue: Vec<String> = ADMITTED_RESPONSE_STREAMING_INVOCATION_TYPES
        .iter()
        .map(|value| (*value).to_string())
        .collect();
    assert_eq!(
        catalogue, declared,
        "case \"the admitted invocation types\": expected the overlay's value set \
         {declared:?}, got {catalogue:?}"
    );
}

/// One decoded event-stream frame: the union member it carries and its payload.
#[derive(Debug)]
struct Frame {
    event_type: Option<String>,
    payload: Vec<u8>,
}

impl Frame {
    /// The frame's payload as JSON, when it is JSON at all.
    fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.payload).ok()
    }
}

/// The frames of the event stream `body` is.
fn frames(case: &str, body: &[u8]) -> Vec<Frame> {
    let mut decoder = MessageFrameDecoder::new();
    let mut remaining: &[u8] = body;
    let mut decoded = Vec::new();
    while !remaining.is_empty() {
        match decoder.decode_frame(&mut remaining) {
            Ok(DecodedFrame::Complete(message)) => {
                let event_type = message
                    .headers()
                    .iter()
                    .find(|header| header.name().as_str() == ":event-type")
                    .and_then(|header| match header.value() {
                        HeaderValue::String(value) => Some(value.as_str().to_string()),
                        _ => None,
                    });
                decoded.push(Frame {
                    event_type,
                    payload: message.payload().to_vec(),
                });
            }
            Ok(DecodedFrame::Incomplete) => {
                panic!("case {case:?}: the event stream ends mid-frame")
            }
            Err(error) => panic!(
                "case {case:?}: the event stream is not decodable: {error}: {:?}",
                String::from_utf8_lossy(body)
            ),
        }
    }
    decoded
}

/// Create the function `name` from [`SOURCE`], publishing version 1 and pointing the alias
/// `live` at it, so every qualifier form a row names resolves — and, when `tenancy` is
/// given, carrying that tenant isolation configuration.
async fn given_function(
    router: &smithy_server_runtime::MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    name: &str,
    tenancy: Option<&str>,
) {
    let mut body = json!({
        "FunctionName": name,
        "Role": ROLE,
        "Runtime": RUNTIME,
        "Handler": HANDLER,
        "Timeout": 30,
        "MemorySize": 512,
        "Publish": true,
        "Code": {
            "ZipFile": base64::engine::general_purpose::STANDARD
                .encode(crate::synchronous_invoke_run::package(SOURCE)),
        },
    });
    if let Some(mode) = tenancy {
        body["TenancyConfig"] = json!({ "TenantIsolationMode": mode });
    }
    let created = create_function(router, &body).await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected 201 from CreateFunction, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    let alias = json_call(
        router,
        "POST",
        &format!("/2015-03-31/functions/{name}/aliases"),
        &json!({ "Name": "live", "FunctionVersion": "1" }),
    )
    .await;
    assert_eq!(
        alias.status,
        201,
        "case {case:?}: expected 201 from CreateAlias, got {} {}",
        alias.status,
        String::from_utf8_lossy(&alias.body)
    );
    make_activation_due(engine);
    await_function_active(router, case, name).await;
}

/// `InvokeWithResponseStream` on `name`, with the invocation type, qualifier, tenant and
/// payload a row names.
async fn invoke_with_response_stream(
    router: &smithy_server_runtime::MultiServiceRouter,
    name: &str,
    invocation_type: Option<&str>,
    qualifier: Option<&str>,
    tenant: Option<&str>,
    payload: &[u8],
) -> Answer {
    let query = qualifier.map_or_else(String::new, |value| format!("?Qualifier={value}"));
    let mut headers: Vec<(&str, String)> = Vec::new();
    if let Some(value) = invocation_type {
        headers.push((INVOCATION_TYPE_HEADER, value.to_string()));
    }
    if let Some(value) = tenant {
        headers.push(("x-amz-tenant-id", value.to_string()));
    }
    send(
        router,
        "POST",
        &format!("/2021-11-15/functions/{name}/response-streaming-invocations{query}"),
        "application/json",
        payload.to_vec(),
        &headers,
    )
    .await
}

/// One row of the served table: the invocation type the call names, where it resolves, and
/// the event it hands the handler.
struct ServedCase {
    case: &'static str,
    /// The `X-Amz-Invocation-Type` the call carries, and `None` for the documented default.
    invocation_type: Option<&'static str>,
    /// The `Qualifier` query parameter the call carries, if any.
    qualifier: Option<&'static str>,
    /// The version the call resolves, which the answer reports as its executed version.
    executed_version: &'static str,
    /// The `@httpPayload` the handler is given, which it answers back.
    payload: &'static str,
}

/// The rows: every admitted invocation type, the absent header that takes the default, and
/// each qualifier form a call can resolve through.
fn served_cases() -> Vec<ServedCase> {
    vec![
        ServedCase {
            case: "no invocation type at all, which is the documented default",
            invocation_type: None,
            qualifier: None,
            executed_version: "$LATEST",
            payload: "{}",
        },
        ServedCase {
            case: "the synchronous invocation type, stated explicitly",
            invocation_type: Some("RequestResponse"),
            qualifier: None,
            executed_version: "$LATEST",
            payload: r#"{"order":{"id":7,"items":["a","b"]}}"#,
        },
        ServedCase {
            case: "the dry-run invocation type",
            invocation_type: Some("DryRun"),
            qualifier: None,
            executed_version: "$LATEST",
            payload: "[1,2,3]",
        },
        ServedCase {
            case: "the asynchronous invocation type",
            invocation_type: Some("Event"),
            qualifier: None,
            executed_version: "$LATEST",
            payload: r#""a json string is a json document too""#,
        },
        ServedCase {
            case: "the asynchronous invocation type at a published version",
            invocation_type: Some("Event"),
            qualifier: Some("1"),
            executed_version: "1",
            payload: "{}",
        },
        ServedCase {
            // `ExecutedVersion` is "the version of the function that executed. When you
            // invoke a function with an alias, this indicates which version the alias
            // resolved to", so an alias reports that version and not its own name.
            case: "the dry-run invocation type at an alias",
            invocation_type: Some("DryRun"),
            qualifier: Some("live"),
            executed_version: "1",
            payload: "{}",
        },
    ]
}

#[tokio::test]
async fn every_admitted_invocation_type_is_served_as_one_event_stream() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "stream-invocation-types";
    given_function(&router, &engine, "the function under test", function, None).await;

    for row in served_cases() {
        let case = row.case;
        let answer = invoke_with_response_stream(
            &router,
            function,
            row.invocation_type,
            row.qualifier,
            None,
            row.payload.as_bytes(),
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: expected the event stream's 200, got {} {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            answer.header("content-type").as_deref(),
            Some(EVENT_STREAM_CONTENT_TYPE),
            "case {case:?}: expected the event-stream content type, got {:?}",
            answer.header("content-type")
        );
        assert_eq!(
            answer.header("x-amz-executed-version").as_deref(),
            Some(row.executed_version),
            "case {case:?}: expected the resolved version on X-Amz-Executed-Version, got {:?}",
            answer.header("x-amz-executed-version")
        );
        let decoded = frames(case, &answer.body);
        let chunks: Vec<&Frame> = decoded
            .iter()
            .filter(|frame| frame.event_type.as_deref() == Some("PayloadChunk"))
            .collect();
        assert!(
            !chunks.is_empty(),
            "case {case:?}: expected the handler's response as a PayloadChunk, got {decoded:?}"
        );
        // What the chunks carry is what the RUN produced: the handler's marker and the
        // event it was given, so an answer no function produced would fail here.
        let streamed: Vec<u8> = chunks
            .iter()
            .flat_map(|frame| frame.payload.clone())
            .collect();
        let produced: Value = serde_json::from_slice(&streamed).unwrap_or_else(|error| {
            panic!(
                "case {case:?}: expected the handler's JSON response in the chunks ({error}), \
                 got {:?}",
                String::from_utf8_lossy(&streamed)
            )
        });
        let submitted: Value =
            serde_json::from_str(row.payload).expect("the row's payload is JSON");
        assert_eq!(
            produced,
            json!({ "ran": true, "echo": submitted }),
            "case {case:?}: expected the handler's own answer to the event it was given, \
             got {produced}"
        );
        assert_eq!(
            decoded
                .last()
                .and_then(|frame| frame.event_type.clone())
                .as_deref(),
            Some("InvokeComplete"),
            "case {case:?}: the stream ends with the completion event, got {decoded:?}"
        );
        assert_eq!(
            decoded
                .iter()
                .filter(|frame| frame.event_type.as_deref() == Some("InvokeComplete"))
                .count(),
            1,
            "case {case:?}: exactly one completion event ends the stream, got {decoded:?}"
        );
        let complete = decoded
            .last()
            .and_then(Frame::json)
            .unwrap_or_else(|| panic!("case {case:?}: the completion event is a JSON document"));
        assert_eq!(
            complete.get("ErrorCode"),
            None,
            "case {case:?}: a handler that returned names no error, got {complete}"
        );
    }
}

#[tokio::test]
async fn an_invocation_type_outside_the_set_is_refused_with_the_whole_set() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "stream-invocation-type-refusal";
    given_function(&router, &engine, "the function under test", function, None).await;

    // One row per form a value outside the set takes: each admitted value differing only in
    // case, a word that is no invocation type at all, one that merely contains an admitted
    // value, and a value from ANOTHER of this model's enums.
    for value in [
        "requestresponse",
        "REQUESTRESPONSE",
        "dryrun",
        "event",
        "Sync",
        "RequestResponseStream",
        "Auto",
    ] {
        let refused =
            invoke_with_response_stream(&router, function, Some(value), None, None, b"{}").await;
        assert_eq!(
            refused.status,
            400,
            "case {value:?}: expected 400 for a value outside the set, got {} {}",
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );
        assert_eq!(
            refused.error_code(),
            VALIDATION_EXCEPTION,
            "case {value:?}: expected {VALIDATION_EXCEPTION}, got {}",
            refused.error_code()
        );
        assert_eq!(
            refused.string("message").unwrap_or_default(),
            format!(
                "1 validation error detected: Value '{value}' at 'invocationType' failed to \
                 satisfy constraint: Member must satisfy enum value set: [{REPORTED_VALUE_SET}]"
            ),
            "case {value:?}: expected the constraint sentence naming the value and the whole \
             set, got {}",
            refused.json()
        );
        // This refusal is recorded WITH the class of its fault beside its message.
        assert_eq!(
            refused.json().get(FAULT_CLASS).and_then(Value::as_str),
            Some(USER_FAULT),
            "case {value:?}: expected the class {USER_FAULT}, got {}",
            refused.json()
        );
        // Nothing ran and nothing was streamed: the refusal is a JSON body at the status
        // the error shape declares.
        assert_eq!(
            refused.header("x-amz-executed-version"),
            None,
            "case {value:?}: a refused invocation reports no executed version, got {:?}",
            refused.header("x-amz-executed-version")
        );
    }

    // The admissible side of the same rule: every value the set DOES hold is served, so the
    // refusal is about the set and not about the member being read at all.
    for value in ADMITTED_RESPONSE_STREAMING_INVOCATION_TYPES {
        let served =
            invoke_with_response_stream(&router, function, Some(value), None, None, b"{}").await;
        assert_eq!(
            served.status,
            200,
            "case {value:?}: an admitted invocation type is served, got {} {}",
            served.status,
            String::from_utf8_lossy(&served.body)
        );
    }
}

#[tokio::test]
async fn the_tenant_refusal_of_the_streaming_entry_carries_its_message_alone() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "stream-tenant-isolated";
    given_function(
        &router,
        &engine,
        "the tenant-isolated function",
        function,
        Some(PER_TENANT),
    )
    .await;

    // The rows differ along which admitted invocation type the refused call names: the
    // requirement is the FUNCTION's, so it holds whatever the call asked the invocation to
    // be, and the refusal is shaped the same way for each.
    for invocation_type in [
        None,
        Some("RequestResponse"),
        Some("DryRun"),
        Some("Event"),
    ] {
        let case = invocation_type.unwrap_or("the documented default");
        let refused =
            invoke_with_response_stream(&router, function, invocation_type, None, None, b"{}")
                .await;
        assert_eq!(
            refused.status,
            400,
            "case {case:?}: expected 400 for an invocation that names no tenant, got {} {}",
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );
        assert_eq!(
            refused.error_code(),
            INVALID_PARAMETER,
            "case {case:?}: expected {INVALID_PARAMETER}, got {}",
            refused.error_code()
        );
        assert_eq!(
            refused.string("message").unwrap_or_default(),
            ABSENT_TENANT_ID_MESSAGE,
            "case {case:?}: expected {ABSENT_TENANT_ID_MESSAGE:?}, got {}",
            refused.json()
        );
        // The recorded body of THIS refusal carries its message alone: no class of fault
        // beside it.
        assert_eq!(
            refused.json().get(FAULT_CLASS),
            None,
            "case {case:?}: this refusal is recorded with its message alone, got {}",
            refused.json()
        );
    }

    // And the same call naming a tenant is served as the event stream every admitted
    // invocation is, so the refusal is about the tenant and not about the route.
    let served = invoke_with_response_stream(
        &router,
        function,
        Some("Event"),
        None,
        Some("tenant-a"),
        b"{}",
    )
    .await;
    assert_eq!(
        served.status,
        200,
        "case \"an invocation that names its tenant\": expected 200, got {} {}",
        served.status,
        String::from_utf8_lossy(&served.body)
    );
    assert_eq!(
        served.header("content-type").as_deref(),
        Some(EVENT_STREAM_CONTENT_TYPE),
        "case \"an invocation that names its tenant\": expected the event-stream content \
         type, got {:?}",
        served.header("content-type")
    );
}
