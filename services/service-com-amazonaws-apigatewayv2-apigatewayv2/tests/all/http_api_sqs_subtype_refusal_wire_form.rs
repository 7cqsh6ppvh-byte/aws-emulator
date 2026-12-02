// SPDX-License-Identifier: CC0-1.0

//! An HTTP api route whose integration is a FIRST-CLASS Amazon SQS subtype, exercised for the
//! two halves of what the SERVING INTERFACE states: the fault it answers a call it refused,
//! and the structured parameters a call carries.
//!
//! The RULES every table below is one slice of:
//!
//! 1. **a refusal the service serving a first-class action stated reaches the caller in the
//!    form the interface the action was performed over states a FAULT in — for the queue api's
//!    query interface, the `ErrorResponse` document declared in that interface's namespace,
//!    carrying the `Error/Type` naming which side the fault is on, the `Error/Code` naming the
//!    class under the code a client of that interface knows it by and the `Error/Message`
//!    stating it, beside the `RequestId` of the call — at that service's own status and under
//!    that interface's own media type**, so a client parses one wire whether its call was
//!    served or refused;
//! 2. **every member of the action's own input is a parameter the integration may map, and a
//!    member whose modelled type is a MAP or a LIST takes the mapped value as the JSON
//!    document that type is** — so a send carries the attributes the mapping states and a read
//!    asks for the attribute names it states.
//!
//! Nothing asserted here is a value this emulator fills in for itself: every refusal is the one
//! Amazon SQS stated for the call, and every attribute asserted is read back off the queue
//! THAT service holds — which is why this suite runs on the same estate
//! [`crate::http_api_service_action_integration`] mounts.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::http_api_service_action_integration::{
    at_path, grant, names_a_session_of, resolved_elements, subtype_integration, Emulator,
    QUEUE_ACCESS_DENIED_CODE, QUEUE_ACCESS_DENIED_STATUS, QUEUE_QUERY_NAMESPACE, ROLE_NAME,
    SHAPE_MEMBER,
};

/// The media type a query interface states every document it answers under — the fault as much
/// as the answer.
const XML_MEDIA_TYPE: &str = "text/xml";

/// The document element of that interface's fault, and the paths a client reads the refusal at.
const FAULT_ROOT: &str = "ErrorResponse";
const FAULT_TYPE: &str = "ErrorResponse/Error/Type";
const FAULT_CODE: &str = "ErrorResponse/Error/Code";
const FAULT_MESSAGE: &str = "ErrorResponse/Error/Message";
const FAULT_REQUEST_ID: &str = "ErrorResponse/RequestId";

/// The side a query interface's `Type` puts the fault on for a refusal the CALLER caused, which
/// is every one of the client errors below.
const SENDER_FAULT: &str = "Sender";

/// The IAM actions the rows below grant and withhold (`<arnNamespace>:<OperationName>`).
const SEND_MESSAGE_ACTION: &str = "sqs:SendMessage";
const RECEIVE_MESSAGE_ACTION: &str = "sqs:ReceiveMessage";
const PURGE_QUEUE_ACTION: &str = "sqs:PurgeQueue";

/// The one route every row carries, and the path its client posts to.
const ROUTE_KEY: &str = "POST /act";
const ROUTE_PATH: &str = "/act";

/// How long a poll waits for a condition to hold, and how long one turn of it waits before
/// looking again.
///
/// Generous on purpose: what is waited for is the CONDITION — a message answered off the queue
/// — re-read until it holds, so a slow or loaded host only takes more turns of the loop.
const POLL_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// A statement granting `action` on `resource` alone, which is what scopes a role's permission
/// to ONE queue.
fn grant_on(action: &str, resource: &str) -> Value {
    json!([{ "Effect": "Allow", "Action": action, "Resource": resource }])
}

/// The same address with its queue NAME replaced, which is a well-formed queue address of this
/// account whose queue nothing holds.
fn address_of_no_queue(url: &str) -> String {
    let (base, _name) = url
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("a queue url carries its name in its path: {url:?}"));
    format!("{base}/no-queue-of-this-name")
}

/// RULE 1: a refusal the queue api stated for a first-class action reaches the caller as that
/// interface's own fault document — the namespaced `ErrorResponse` carrying the fault side, the
/// class under the code a client of that interface branches on, and the sentence that service
/// stated — at that service's own status, under that interface's media type, with the queue
/// left exactly as it was.
#[tokio::test]
async fn a_refused_queue_action_is_relayed_as_the_serving_interfaces_own_fault() {
    /// Which queue the route's mapping addresses.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Addressed {
        /// The queue the suite created.
        TheQueue,
        /// A well-formed address of this account whose queue nothing holds.
        NoQueue,
    }
    /// One case: the action, what the role may do when the route is invoked, the queue it
    /// addresses, and the refusal the queue api then states.
    struct Row {
        case: &'static str,
        subtype: &'static str,
        /// The statements the integration's role carries, as a function of the OTHER queue's
        /// ARN — the one a scoped grant names instead of the queue the route addresses.
        statements: fn(&str) -> Value,
        addressed: Addressed,
        parameters: fn(&str) -> Value,
        status: u16,
        code: &'static str,
        /// Fragments the sentence that service stated must carry, each a value taken from the
        /// request or from state.
        message_names: &'static [&'static str],
        /// Whether the sentence must name the principal the action was refused for, which is
        /// the assumed-role session of the integration's role.
        names_the_principal: bool,
        /// Whether the sentence must name the queue the mapping addressed.
        names_the_queue: bool,
    }
    // Rows differ along the CLASS of refusal, and so along the status, the code and what the
    // sentence names: a permission the role does not hold, a permission scoped to another
    // queue, a parameter value the queue api will not take, a queue that does not exist, and
    // the same authorization class reached through a third action.
    let rows: &[Row] = &[
        Row {
            case: "a send whose role holds no send permission",
            subtype: "SQS-SendMessage",
            statements: |_other| grant(RECEIVE_MESSAGE_ACTION),
            addressed: Addressed::TheQueue,
            parameters: |url| json!({ "QueueUrl": url, "MessageBody": "$request.body.msg" }),
            status: QUEUE_ACCESS_DENIED_STATUS,
            code: QUEUE_ACCESS_DENIED_CODE,
            message_names: &[],
            names_the_principal: true,
            names_the_queue: true,
        },
        Row {
            case: "a send to a queue outside the role's resource scope",
            subtype: "SQS-SendMessage",
            statements: |other| grant_on(SEND_MESSAGE_ACTION, other),
            addressed: Addressed::TheQueue,
            parameters: |url| json!({ "QueueUrl": url, "MessageBody": "$request.body.msg" }),
            status: QUEUE_ACCESS_DENIED_STATUS,
            code: QUEUE_ACCESS_DENIED_CODE,
            message_names: &[],
            names_the_principal: true,
            names_the_queue: true,
        },
        Row {
            case: "a read asking for more messages than the parameter admits",
            subtype: "SQS-ReceiveMessage",
            statements: |_other| grant(RECEIVE_MESSAGE_ACTION),
            addressed: Addressed::TheQueue,
            // "Valid values: 1 to 10" (`ReceiveMessageRequest$MaxNumberOfMessages`), so 11 is
            // one past the published maximum.
            parameters: |url| json!({ "QueueUrl": url, "MaxNumberOfMessages": "11" }),
            status: 400,
            // No shape of the model declares this class: it is one of the two parameter codes
            // the queue api documents without shaping, and the code is what a client reads.
            code: "InvalidParameterValue",
            message_names: &["MaxNumberOfMessages", "11"],
            names_the_principal: false,
            names_the_queue: false,
        },
        Row {
            case: "a send to a queue that does not exist",
            subtype: "SQS-SendMessage",
            statements: |_other| grant(SEND_MESSAGE_ACTION),
            addressed: Addressed::NoQueue,
            parameters: |url| json!({ "QueueUrl": url, "MessageBody": "$request.body.msg" }),
            status: 400,
            // The LEGACY QUERY code the model binds to `QueueDoesNotExist`
            // (`smithy_query(query="operation", operation="SendMessage")` on the Amazon SQS
            // model: `awsQueryError` code `AWS.SimpleQueueService.NonExistentQueue`), which is
            // what a client of the query interface branches on — not the shape's own name.
            code: "AWS.SimpleQueueService.NonExistentQueue",
            message_names: &[],
            names_the_principal: false,
            names_the_queue: false,
        },
        Row {
            case: "a purge whose role holds no purge permission",
            subtype: "SQS-PurgeQueue",
            statements: |_other| grant(SEND_MESSAGE_ACTION),
            addressed: Addressed::TheQueue,
            parameters: |url| json!({ "QueueUrl": url }),
            status: QUEUE_ACCESS_DENIED_STATUS,
            code: QUEUE_ACCESS_DENIED_CODE,
            message_names: &[PURGE_QUEUE_ACTION],
            names_the_principal: true,
            names_the_queue: true,
        },
    ];
    for row in rows {
        let case = row.case;
        let emulator = Emulator::new();
        let (url, arn) = emulator.queue(case, "subject").await;
        let (_other_url, other_arn) = emulator.queue(case, "another").await;
        let role = emulator
            .role(case, Some((row.statements)(&other_arn)))
            .await;
        emulator.sent(case, &url, "stays on the queue").await;
        let addressed = match row.addressed {
            Addressed::TheQueue => url.clone(),
            Addressed::NoQueue => address_of_no_queue(&url),
        };
        let endpoint = emulator
            .api(
                case,
                subtype_integration(row.subtype, Some(&role), (row.parameters)(&addressed)),
                ROUTE_KEY,
            )
            .await
            .1;
        let (status, media_type, answered) = emulator
            .answered(&endpoint, ROUTE_PATH, &[], r#"{"msg":"never sent"}"#)
            .await;

        assert_eq!(
            status, row.status,
            "case {case:?}: expected the status that service answered, got {status} {answered}"
        );
        assert_eq!(
            media_type, XML_MEDIA_TYPE,
            "case {case:?}: expected {XML_MEDIA_TYPE:?}, got {media_type:?} for {answered}"
        );
        // The document is that interface's fault envelope: its root element, in the namespace
        // the interface declares, with every element under it resolving into that namespace —
        // read with a namespace-aware reader, the way a client of a query interface reads one.
        let elements = resolved_elements(case, &answered);
        let (root, namespace, _text) = elements.first().cloned().unwrap_or_default();
        assert_eq!(
            (root.as_str(), namespace.as_str()),
            (FAULT_ROOT, QUEUE_QUERY_NAMESPACE),
            "case {case:?}: expected the interface's own fault element in its namespace, got \
             {answered}"
        );
        for (path, namespace, _text) in &elements {
            assert_eq!(
                namespace, QUEUE_QUERY_NAMESPACE,
                "case {case:?}: expected {path:?} to resolve into the interface's namespace, \
                 got {namespace:?} in {answered}"
            );
        }
        assert_eq!(
            at_path(&elements, FAULT_TYPE),
            vec![SENDER_FAULT],
            "case {case:?}: expected the fault side that service put it on, got {answered}"
        );
        assert_eq!(
            at_path(&elements, FAULT_CODE),
            vec![row.code],
            "case {case:?}: expected the class that service named, got {answered}"
        );
        let stated = at_path(&elements, FAULT_MESSAGE);
        let message = stated.first().copied().unwrap_or_default().to_string();
        assert!(
            stated.len() == 1 && !message.is_empty(),
            "case {case:?}: expected the one sentence that service stated, got {stated:?} in \
             {answered}"
        );
        for fragment in row.message_names {
            assert!(
                message.to_lowercase().contains(&fragment.to_lowercase()),
                "case {case:?}: expected the sentence to name {fragment:?}, got {message:?}"
            );
        }
        if row.names_the_principal {
            // The call was made as a session of the integration's role, so the principal the
            // refusal names is that session.
            assert!(
                names_a_session_of(&message, ROLE_NAME),
                "case {case:?}: expected the sentence to name a session of {ROLE_NAME:?}, got \
                 {message:?}"
            );
        }
        if row.names_the_queue {
            assert!(
                message.contains(&arn),
                "case {case:?}: expected the sentence to name {arn:?}, got {message:?}"
            );
        }
        // The envelope names the request the fault answers, the way its successful documents
        // name one.
        let named = at_path(&elements, FAULT_REQUEST_ID);
        assert!(
            named.len() == 1
                && service_common::query_error_envelope::is_request_id(named[0]),
            "case {case:?}: expected the fault to name its request, got {named:?} in {answered}"
        );
        // And nothing of the JSON form the in-process call is itself answered in reaches the
        // caller: that wire names the error SHAPE, which this one has nowhere for.
        let body = answered.as_str().unwrap_or_default();
        assert!(
            !body.contains(SHAPE_MEMBER),
            "case {case:?}: expected no JSON error document, got {body:?}"
        );

        if row.addressed == Addressed::TheQueue {
            assert_eq!(
                emulator.waiting(case, &url).await,
                1,
                "case {case:?}: expected the queue to be untouched"
            );
        }
    }
}

/// RULE 2 for the SEND: the two attribute MAPS of `SendMessage` are parameters the integration
/// may map, each taking the mapped value as the JSON object that map is — so the attributes
/// travel with the message, the digest the action answers for them is the service's own, and a
/// consumer of the queue reads exactly what the mapping stated.
#[tokio::test]
async fn a_send_subtype_route_carries_the_attribute_maps_it_maps() {
    /// One case: the mapping, the request, and what the queue must then hold for the message.
    struct Row {
        case: &'static str,
        parameters: fn(&str) -> Value,
        body: &'static str,
        /// The message attributes the consumer must read, as `(name, DataType, the value under
        /// the member that type travels in)`.
        attributes: &'static [(&'static str, &'static str, &'static str)],
        /// The system attribute the message must carry, when the mapping stated one.
        traced: Option<&'static str>,
    }
    // Rows differ along WHERE the map comes from and WHAT it carries: a static map of one
    // attribute, a map selected whole out of the request body, a map of two attributes of
    // different declared types, a binary attribute, a mapped system attribute, and no map at
    // all — the control the other rows are read against.
    let rows: &[Row] = &[
        Row {
            case: "a static map of one string attribute",
            parameters: |url| {
                json!({
                    "QueueUrl": url,
                    "MessageBody": "$request.body.msg",
                    "MessageAttributes": r#"{"kind":{"DataType":"String","StringValue":"order"}}"#,
                })
            },
            body: r#"{"msg":"placed"}"#,
            attributes: &[("kind", "String", "order")],
            traced: None,
        },
        Row {
            case: "a map selected whole out of the request body",
            parameters: |url| {
                json!({
                    "QueueUrl": url,
                    "MessageBody": "$request.body.msg",
                    "MessageAttributes": "$request.body.attributes",
                })
            },
            body: r#"{"msg":"placed","attributes":{"kind":{"DataType":"String","StringValue":"from the body"}}}"#,
            attributes: &[("kind", "String", "from the body")],
            traced: None,
        },
        Row {
            case: "two attributes of different declared types",
            parameters: |url| {
                json!({
                    "QueueUrl": url,
                    "MessageBody": "$request.body.msg",
                    "MessageAttributes": "$request.body.attributes",
                })
            },
            // "Amazon SQS supports the following logical data types: String, Number, and
            // Binary. For the Number data type, you must use StringValue"
            // (`MessageAttributeValue$DataType`).
            body: r#"{"msg":"placed","attributes":{"kind":{"DataType":"String","StringValue":"order"},"count":{"DataType":"Number","StringValue":"7"}}}"#,
            attributes: &[("count", "Number", "7"), ("kind", "String", "order")],
            traced: None,
        },
        Row {
            case: "a binary attribute, whose value this wire states as base64",
            parameters: |url| {
                json!({
                    "QueueUrl": url,
                    "MessageBody": "$request.body.msg",
                    // `YmluYXJ5` is the base64 of `binary`.
                    "MessageAttributes": r#"{"blob":{"DataType":"Binary","BinaryValue":"YmluYXJ5"}}"#,
                })
            },
            body: r#"{"msg":"placed"}"#,
            attributes: &[("blob", "Binary", "YmluYXJ5")],
            traced: None,
        },
        Row {
            case: "a mapped system attribute beside a message attribute",
            parameters: |url| {
                json!({
                    "QueueUrl": url,
                    "MessageBody": "$request.body.msg",
                    "MessageAttributes": r#"{"kind":{"DataType":"String","StringValue":"order"}}"#,
                    // "Currently, the only supported message system attribute is
                    // AWSTraceHeader" (`SendMessage$MessageSystemAttributes`).
                    "MessageSystemAttributes": r#"{"AWSTraceHeader":{"DataType":"String","StringValue":"Root=1-00000000-000000000000000000000000"}}"#,
                })
            },
            body: r#"{"msg":"placed"}"#,
            attributes: &[("kind", "String", "order")],
            traced: Some("Root=1-00000000-000000000000000000000000"),
        },
        Row {
            case: "no attribute map at all",
            parameters: |url| json!({ "QueueUrl": url, "MessageBody": "$request.body.msg" }),
            body: r#"{"msg":"placed"}"#,
            attributes: &[],
            traced: None,
        },
    ];
    for row in rows {
        let case = row.case;
        let emulator = Emulator::new();
        let role = emulator.role(case, Some(grant(SEND_MESSAGE_ACTION))).await;
        let url = emulator
            .queue_without_a_visibility_window(case, "subject")
            .await;
        let endpoint = emulator
            .api(
                case,
                subtype_integration("SQS-SendMessage", Some(&role), (row.parameters)(&url)),
                ROUTE_KEY,
            )
            .await
            .1;
        let (status, media_type, answered) = emulator
            .answered(&endpoint, ROUTE_PATH, &[], row.body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the action's own answer, got {status} {answered}"
        );
        assert_eq!(
            media_type, XML_MEDIA_TYPE,
            "case {case:?}: expected {XML_MEDIA_TYPE:?}, got {media_type:?} for {answered}"
        );
        // The digest of the attributes is a member the action answers only for a send that
        // carried some ("MD5OfMessageAttributes — an MD5 digest of the non-URL-encoded message
        // attribute string", `SendMessageResult`), so it is present exactly when the mapping
        // stated a map.
        let elements = resolved_elements(case, &answered);
        let digest = at_path(
            &elements,
            "SendMessageResponse/SendMessageResult/MD5OfMessageAttributes",
        );
        assert_eq!(
            !digest.is_empty(),
            !row.attributes.is_empty(),
            "case {case:?}: expected a digest of the attributes={}, got {digest:?} in \
             {answered}",
            !row.attributes.is_empty()
        );

        // And what the QUEUE holds for the message is what the mapping stated: the consumer's
        // own read of it, not anything this gateway reported.
        let message = one_message(&emulator, case, &url).await;
        let carried = message["MessageAttributes"].clone();
        let mut read: Vec<(String, String, String)> = carried
            .as_object()
            .map(|attributes| {
                attributes
                    .iter()
                    .map(|(name, value)| {
                        let data_type = value["DataType"].as_str().unwrap_or_default();
                        let stated = value["StringValue"]
                            .as_str()
                            .or_else(|| value["BinaryValue"].as_str())
                            .unwrap_or_default();
                        (name.clone(), data_type.to_string(), stated.to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        read.sort();
        let expected: Vec<(String, String, String)> = row
            .attributes
            .iter()
            .map(|(name, data_type, value)| {
                ((*name).to_string(), (*data_type).to_string(), (*value).to_string())
            })
            .collect();
        assert_eq!(
            read, expected,
            "case {case:?}: expected the mapped attributes on the queue, got {carried}"
        );
        let traced = message["Attributes"]["AWSTraceHeader"]
            .as_str()
            .map(str::to_string);
        assert_eq!(
            traced.as_deref(),
            row.traced,
            "case {case:?}: expected the mapped system attribute on the queue, got {message}"
        );
    }
}

/// RULE 2 for the READ: the three name LISTS of `ReceiveMessage` are parameters the integration
/// may map, each taking the mapped value as the JSON list that member is — and a value that is
/// no list names one name — so the answer the caller is relayed carries the attributes the
/// mapping asked for and no others.
#[tokio::test]
async fn a_read_subtype_route_asks_for_the_attribute_names_it_maps() {
    /// One case: the mapping, and which attributes the relayed answer must then carry.
    struct Row {
        case: &'static str,
        parameters: fn(&str) -> Value,
        /// The message-attribute names the answer must carry, in document order.
        message_attributes: &'static [&'static str],
        /// Whether the answer must carry the queue's own system attributes for the message.
        system_attributes: bool,
    }
    // Rows differ along the FORM of the mapped list and along which list is mapped: the
    // wildcard every attribute is asked for by, a list of one name, a bare name that is no
    // list at all, the system-attribute list, and nothing mapped.
    let rows: &[Row] = &[
        Row {
            case: "every message attribute, asked for by the wildcard the member publishes",
            parameters: |url| {
                json!({
                    "QueueUrl": url,
                    "MaxNumberOfMessages": "10",
                    "MessageAttributeNames": r#"["All"]"#,
                })
            },
            message_attributes: &["count", "kind"],
            system_attributes: false,
        },
        Row {
            case: "a list naming one of the two attributes",
            parameters: |url| {
                json!({
                    "QueueUrl": url,
                    "MaxNumberOfMessages": "10",
                    "MessageAttributeNames": r#"["kind"]"#,
                })
            },
            message_attributes: &["kind"],
            system_attributes: false,
        },
        Row {
            case: "a bare name, which is the single-entry case of the same list",
            parameters: |url| {
                json!({
                    "QueueUrl": url,
                    "MaxNumberOfMessages": "10",
                    "MessageAttributeNames": "count",
                })
            },
            message_attributes: &["count"],
            system_attributes: false,
        },
        Row {
            case: "the system attributes of the message",
            parameters: |url| {
                json!({
                    "QueueUrl": url,
                    "MaxNumberOfMessages": "10",
                    "MessageSystemAttributeNames": r#"["All"]"#,
                })
            },
            message_attributes: &[],
            system_attributes: true,
        },
        Row {
            case: "no name list at all",
            parameters: |url| json!({ "QueueUrl": url, "MaxNumberOfMessages": "10" }),
            message_attributes: &[],
            system_attributes: false,
        },
    ];
    for row in rows {
        let case = row.case;
        let emulator = Emulator::new();
        let role = emulator.role(case, Some(grant(RECEIVE_MESSAGE_ACTION))).await;
        let url = emulator
            .queue_without_a_visibility_window(case, "subject")
            .await;
        // One message carrying two attributes, put on the queue with that service's own api, so
        // what the read asks for is read against what the queue holds.
        emulator
            .sqs(
                case,
                "SendMessage",
                &json!({
                    "QueueUrl": url,
                    "MessageBody": "a marker",
                    "MessageAttributes": {
                        "kind": { "DataType": "String", "StringValue": "order" },
                        "count": { "DataType": "Number", "StringValue": "7" },
                    },
                }),
            )
            .await;
        let endpoint = emulator
            .api(
                case,
                subtype_integration("SQS-ReceiveMessage", Some(&role), (row.parameters)(&url)),
                ROUTE_KEY,
            )
            .await
            .1;

        // A receive takes what is waiting at the instant it is served, so the CONDITION — an
        // answer carrying the message — is polled rather than a time waited.
        let deadline = Instant::now() + POLL_DEADLINE;
        let (status, answered, elements) = loop {
            let (status, _media_type, answered) =
                emulator.answered(&endpoint, ROUTE_PATH, &[], "").await;
            let elements = resolved_elements(case, &answered);
            let carried = at_path(
                &elements,
                "ReceiveMessageResponse/ReceiveMessageResult/Message/Body",
            );
            if status != 200 || !carried.is_empty() {
                break (status, answered, elements);
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the route to answer the message, got {answered}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        };
        assert_eq!(
            status, 200,
            "case {case:?}: expected the action's own answer, got {status} {answered}"
        );
        // The attributes the answer carries are the ones the mapped list asked for: one
        // `MessageAttribute` entry per attribute, under the name the map's own key states.
        let names = at_path(
            &elements,
            "ReceiveMessageResponse/ReceiveMessageResult/Message/MessageAttribute/Name",
        );
        let mut names: Vec<&str> = names;
        names.sort_unstable();
        assert_eq!(
            names, row.message_attributes,
            "case {case:?}: expected the attributes the mapping asked for, got {answered}"
        );
        // A system attribute is reported under the entry name that member's own `@xmlName`
        // states, which is the other map of the message.
        let system = at_path(
            &elements,
            "ReceiveMessageResponse/ReceiveMessageResult/Message/Attribute/Name",
        );
        assert_eq!(
            !system.is_empty(),
            row.system_attributes,
            "case {case:?}: expected system attributes={}, got {system:?} in {answered}",
            row.system_attributes
        );
    }
}

/// The one message waiting on the queue at `url`, WHOLE and with both attribute maps, taken off
/// it with that service's own api — the record a consumer reads.
///
/// The CONDITION is polled: a receive takes what is waiting at the instant it is served, so the
/// read is repeated until the queue answers the message or a deadline far beyond any span this
/// emulator owes has passed.
async fn one_message(emulator: &Emulator, case: &str, url: &str) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let received = emulator
            .sqs(
                case,
                "ReceiveMessage",
                &json!({
                    "QueueUrl": url,
                    "MaxNumberOfMessages": 10,
                    "MessageAttributeNames": ["All"],
                    "MessageSystemAttributeNames": ["All"],
                }),
            )
            .await;
        if let Some(message) = received["Messages"].as_array().and_then(|held| held.first()) {
            return message.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the queue to hold the message the send enqueued, got \
             {received}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
